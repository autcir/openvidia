//! The reqwest side of the rotation engine: one send to one key, and the chat SSE
//! stream that commits only complete events (`_chat_stream_bytes` of `proxy_app.py`).

use std::time::Duration;

use bytes::Bytes;
use ov_http::upstream_utils::UpstreamGate;
use ov_protocol::sse::{FrameSplitter, MAX_FRAME_BYTES};
use ov_rotation::engine::{SendResult, Sender};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

/// Client headers forwarded upstream (`CLIENT_FWD_HEADERS`).
pub const FORWARDED_HEADERS: [&str; 4] = ["content-type", "accept", "x-request-id", "x-trace-id"];
/// Response headers never copied to the client.
pub const STRIPPED_RESPONSE_HEADERS: [&str; 4] = [
    "content-encoding",
    "transfer-encoding",
    "content-length",
    "connection",
];
const ERROR_BODY_LIMIT: usize = 64 * 1024;
const ERROR_BODY_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum StreamError {
    /// The upstream ended or broke before `[DONE]`.
    Interrupted,
    TooLarge,
}

/// Chat SSE that yields committed frames only; comments alone never commit.
pub struct ChatStream {
    resp: reqwest::Response,
    splitter: FrameSplitter,
    pending: Vec<u8>,
    finished: bool,
    idle: Duration,
}

impl ChatStream {
    pub fn new(resp: reqwest::Response, idle: Duration) -> Self {
        Self {
            resp,
            splitter: FrameSplitter::new(),
            pending: Vec::new(),
            finished: false,
            idle,
        }
    }

    /// Next batch of whole frames, `Ok(None)` after `[DONE]`.
    pub async fn next(&mut self) -> Result<Option<Bytes>, StreamError> {
        if self.finished {
            return Ok(None);
        }
        loop {
            let chunk = match tokio::time::timeout(self.idle, self.resp.chunk()).await {
                Ok(Ok(Some(c))) => c,
                _ => return Err(StreamError::Interrupted),
            };
            let frames = self
                .splitter
                .push(&chunk)
                .map_err(|_| StreamError::TooLarge)?;
            let mut out: Vec<u8> = Vec::new();
            for f in frames {
                self.pending.extend_from_slice(&f.raw);
                if self.pending.len() > MAX_FRAME_BYTES * 4 {
                    return Err(StreamError::TooLarge);
                }
                if self.splitter.committed() {
                    out.append(&mut self.pending);
                }
                if f.is_done() {
                    self.finished = true;
                    break;
                }
            }
            if !out.is_empty() {
                return Ok(Some(Bytes::from(out)));
            }
            if self.finished {
                return Ok(None);
            }
        }
    }
}

/// An accepted (HTTP 200) upstream response.
pub struct Opened {
    pub headers: HeaderMap,
    pub body: OpenedBody,
}

pub enum OpenedBody {
    /// Chat stream with its first committed batch already read.
    Chat {
        first: Option<Bytes>,
        rest: ChatStream,
    },
    Raw(reqwest::Response),
}

/// Everything needed to send one request to one endpoint with a given key.
pub struct ChatSender<'a> {
    pub client: &'a reqwest::Client,
    pub gate: &'a UpstreamGate,
    pub method: reqwest::Method,
    pub url: String,
    pub body: Option<Bytes>,
    pub forward: HeaderMap,
    /// Wait for the first SSE event before accepting a 200 (chat completions with `stream`).
    pub prepare_chat_stream: bool,
    pub idle: Duration,
}

impl Sender for ChatSender<'_> {
    type Resp = Opened;

    async fn send(&self, key: &str, _idx: usize, timeout: Duration) -> SendResult<Opened> {
        let _permit = self.gate.acquire().await;
        let Ok(auth) = HeaderValue::from_str(&format!("Bearer {key}")) else {
            return SendResult::Other("key is not a valid header value".into());
        };
        let mut req = self
            .client
            .request(self.method.clone(), &self.url)
            .headers(self.forward.clone())
            .header("Authorization", auth)
            .header("User-Agent", "openvidia/2.0");
        if !self.forward.contains_key("content-type") {
            req = req.header("Content-Type", "application/json");
        }
        if let Some(b) = &self.body {
            req = req.body(b.clone());
        }
        let asked = std::time::Instant::now();
        let resp = match tokio::time::timeout(timeout, req.send()).await {
            Err(_) => return SendResult::ReadTimeout,
            // A connection that never opens or dies also counts as a timeout for the client.
            // Only a model that used up its own time is slow; the rest is the network, below.
            Ok(Err(e)) if e.is_timeout() && asked.elapsed() + Duration::from_secs(1) >= timeout => {
                return SendResult::ReadTimeout;
            }
            // Every transport failure (connect, reset, broken body) is a network
            // fault: `Other` stays for a malformed local key header, never for
            // cooling a healthy key.
            Ok(Err(e)) => return SendResult::Connect(describe(&e)),
            Ok(Ok(r)) => r,
        };
        let status = resp.status().as_u16();
        if status != 200 {
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let body = tokio::time::timeout(ERROR_BODY_WAIT, resp.bytes())
                .await
                .ok()
                .and_then(Result::ok)
                .map(|b| b.slice(..b.len().min(ERROR_BODY_LIMIT)).to_vec())
                .unwrap_or_default();
            return SendResult::Failure {
                status,
                body,
                retry_after,
            };
        }
        let headers = resp.headers().clone();
        if self.prepare_chat_stream {
            let mut rest = ChatStream::new(resp, self.idle);
            return match rest.next().await {
                Ok(Some(first)) => SendResult::Success(Opened {
                    headers,
                    body: OpenedBody::Chat {
                        first: Some(first),
                        rest,
                    },
                }),
                _ => SendResult::Interrupted("upstream stream interrupted before output".into()),
            };
        }
        SendResult::Success(Opened {
            headers,
            body: OpenedBody::Raw(resp),
        })
    }
}

/// Transport error text without the URL (which could carry a query token).
fn describe(e: &reqwest::Error) -> String {
    let kind = if e.is_connect() {
        "connect error"
    } else if e.is_timeout() {
        "timeout"
    } else if e.is_body() {
        "body error"
    } else if e.is_decode() {
        "decode error"
    } else {
        "request error"
    };
    kind.to_string()
}

pub fn forwarded_from(headers: &axum::http::HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for name in FORWARDED_HEADERS {
        if let Some(v) = headers.get(name)
            && let (Ok(n), Ok(v)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_bytes(v.as_bytes()),
            )
        {
            out.insert(n, v);
        }
    }
    out
}

/// SSE error event that also terminates a half-received upstream event.
pub fn stream_error(message: &str) -> Bytes {
    let err = serde_json::json!({"error": {"message": message, "type": "upstream_error"}});
    Bytes::from(format!("\n\ndata: {err}\n\ndata: [DONE]\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_error_closes_the_open_event_and_the_stream() {
        let b = stream_error("x");
        let s = String::from_utf8_lossy(&b);
        assert!(s.starts_with("\n\ndata: {"));
        assert!(s.ends_with("data: [DONE]\n\n"));
        assert!(s.contains("upstream_error"));
    }

    /// A dead connection was reported as "model too slow": no second try, and a mark on the model.
    #[tokio::test]
    async fn a_connection_that_dies_early_is_not_a_slow_model() {
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", silent.local_addr().unwrap());
        let client = reqwest::Client::builder()
            .no_proxy()
            .read_timeout(Duration::from_millis(150))
            .build()
            .unwrap();
        let gate = UpstreamGate::default();
        let sender = ChatSender {
            client: &client,
            gate: &gate,
            method: reqwest::Method::GET,
            url,
            body: None,
            forward: HeaderMap::new(),
            prepare_chat_stream: false,
            idle: Duration::from_secs(1),
        };
        let early = sender.send("k", 0, Duration::from_secs(30)).await;
        assert!(matches!(early, SendResult::Connect(ref why) if why == "timeout"));
        let late = sender.send("k", 0, Duration::from_millis(50)).await;
        assert!(matches!(late, SendResult::ReadTimeout));
    }

    #[test]
    fn only_allowed_headers_are_forwarded() {
        let mut h = axum::http::HeaderMap::new();
        h.insert("authorization", "Bearer client-secret".parse().unwrap());
        h.insert("content-type", "application/json".parse().unwrap());
        h.insert("x-request-id", "abc".parse().unwrap());
        let f = forwarded_from(&h);
        assert!(f.contains_key("content-type") && f.contains_key("x-request-id"));
        assert!(!f.contains_key("authorization"));
    }
}

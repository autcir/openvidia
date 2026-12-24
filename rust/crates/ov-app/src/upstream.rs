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
/// The events of one whole answer; far above what a model can write.
const MAX_WHOLE_BYTES: usize = 64 * 1024 * 1024;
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
    /// The body asks for a stream and the client for a whole answer: read it all, give the JSON.
    pub whole: bool,
    /// Another model can still answer: this one has so long for the first word of its answer.
    pub words: Option<Duration>,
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
        let mut headers = resp.headers().clone();
        let streamed = headers
            .get("content-type")
            .and_then(|kind| kind.to_str().ok())
            .is_some_and(|kind| kind.starts_with("text/event-stream"));
        // An upstream that does not stream answers whole anyway.
        if self.whole && streamed {
            let left = timeout.saturating_sub(asked.elapsed());
            let mut rest = ChatStream::new(resp, self.idle);
            let first = match tokio::time::timeout(left, rest.next()).await {
                Err(_) => return SendResult::ReadTimeout,
                Ok(first) => first,
            };
            let words = self.words.map(|words| asked + words);
            let answer = match read_whole(first, rest, words).await {
                Ok(answer) => answer,
                Err(NoAnswer::Wordless) => return SendResult::Wordless,
                Err(NoAnswer::Broken) => {
                    let why = "upstream stream broke before its end";
                    return SendResult::Interrupted(why.into());
                }
            };
            let Some(body) = crate::whole::response(&answer).map(OpenedBody::Raw) else {
                return SendResult::Interrupted("the answer could not be put together".into());
            };
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            return SendResult::Success(Opened { headers, body });
        }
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

/// Why a stream did not become an answer.
enum NoAnswer {
    Broken,
    Wordless,
}

/// Everything until `[DONE]`, as one JSON answer. With `words`, a model that is still only
/// thinking at that moment, or that ends without a word, gives way to the next one.
async fn read_whole(
    first: Result<Option<Bytes>, StreamError>,
    mut rest: ChatStream,
    words: Option<std::time::Instant>,
) -> Result<serde_json::Value, NoAnswer> {
    let mut events = first.ok().flatten().ok_or(NoAnswer::Broken)?.to_vec();
    let mut look = words;
    while let Some(more) = rest.next().await.map_err(|_| NoAnswer::Broken)? {
        events.extend_from_slice(&more);
        if events.len() > MAX_WHOLE_BYTES {
            return Err(NoAnswer::Broken);
        }
        if look.is_some_and(|at| std::time::Instant::now() >= at) {
            look = None;
            if crate::whole::completion(&events)
                .is_some_and(|so_far| crate::whole::no_words(&so_far))
            {
                return Err(NoAnswer::Wordless);
            }
        }
    }
    let answer = crate::whole::completion(&events).ok_or(NoAnswer::Broken)?;
    if words.is_some() && crate::whole::only_thought(&answer) {
        return Err(NoAnswer::Wordless);
    }
    Ok(answer)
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
            whole: false,
            words: None,
            idle: Duration::from_secs(1),
        };
        let early = sender.send("k", 0, Duration::from_secs(30)).await;
        assert!(matches!(early, SendResult::Connect(ref why) if why == "timeout"));
        let late = sender.send("k", 0, Duration::from_millis(50)).await;
        assert!(matches!(late, SendResult::ReadTimeout));
    }

    /// Answers one request with the head of a stream, then each piece after its wait.
    async fn dripping(pieces: Vec<(u64, &'static str)>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0u8; 4096]).await;
            let head =
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
            let _ = socket.write_all(head.as_bytes()).await;
            for (wait, piece) in pieces {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let _ = socket.write_all(piece.as_bytes()).await;
            }
        });
        url
    }

    async fn whole(url: String, timeout_ms: u64) -> SendResult<Opened> {
        whole_with(url, timeout_ms, None).await
    }

    async fn whole_with(url: String, timeout_ms: u64, words: Option<u64>) -> SendResult<Opened> {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let gate = UpstreamGate::default();
        let sender = ChatSender {
            client: &client,
            gate: &gate,
            method: reqwest::Method::POST,
            url,
            body: Some(Bytes::from_static(b"{}")),
            forward: HeaderMap::new(),
            prepare_chat_stream: false,
            whole: true,
            words: words.map(Duration::from_millis),
            idle: Duration::from_secs(5),
        };
        sender.send("k", 0, Duration::from_millis(timeout_ms)).await
    }

    /// 24 Dec: a model was cut while it was writing, because its answer was longer than the wait.
    #[tokio::test]
    async fn a_model_that_started_may_finish_and_a_silent_one_may_not() {
        let word = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n";
        let writing = dripping(vec![(0, word), (900, word), (0, "data: [DONE]\n\n")]).await;
        let SendResult::Success(opened) = whole(writing, 500).await else {
            panic!("cut while writing");
        };
        let OpenedBody::Raw(answer) = opened.body else {
            panic!("not whole");
        };
        let answer: serde_json::Value =
            serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap();
        assert_eq!(answer["choices"][0]["message"]["content"], "aa");

        let silent = dripping(vec![(0, ": wait\n\n"), (3000, word)]).await;
        assert!(matches!(whole(silent, 300).await, SendResult::ReadTimeout));
        let broken = dripping(vec![(0, word)]).await;
        assert!(matches!(
            whole(broken, 500).await,
            SendResult::Interrupted(_)
        ));
    }

    /// 24 Dec: a model thought for 92 seconds, wrote nothing, and left no time to the next one.
    #[tokio::test]
    async fn a_model_that_only_thinks_gives_way_and_one_that_writes_goes_on() {
        let hm = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hm\"}}]}\n\n";
        let word = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n";
        let done = "data: [DONE]\n\n";
        let thinking = || vec![(0, hm), (600, hm), (2500, word), (0, done)];
        let started = std::time::Instant::now();
        let url = dripping(thinking()).await;
        let cut = whole_with(url, 500, Some(300)).await;
        assert!(matches!(cut, SendResult::Wordless));
        assert!(started.elapsed() < Duration::from_secs(2));
        let writing = dripping(vec![(0, hm), (0, word), (600, word), (0, done)]).await;
        let kept = whole_with(writing, 500, Some(300)).await;
        assert!(matches!(kept, SendResult::Success(_)));
        // Nobody else can answer: it may think as long as it likes.
        let alone = whole(dripping(thinking()).await, 500).await;
        assert!(matches!(alone, SendResult::Success(_)));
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

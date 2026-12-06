//! The one SSE relay: a byte-level frame splitter, the commit predicate, one
//! keepalive policy and a bounded buffer. Used by chat, responses and messages.

use std::future::Future;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;

/// SSE comment that proves liveness; clients drop it before dispatching events.
pub const KEEPALIVE_BYTES: &[u8] = b": keepalive\n\n";
/// Default heartbeat (`responses_shim._KEEPALIVE_INTERVAL`); a model profile may override it.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
/// A frame larger than this is a protocol error, not something to buffer without end.
pub const MAX_FRAME_BYTES: usize = 1 << 20;

#[derive(Debug, PartialEq, Eq)]
pub enum SseError {
    FrameTooLarge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The exact bytes, terminator included, so a pass-through relay is byte-identical.
    pub raw: Vec<u8>,
    pub event: Option<String>,
    /// `data:` lines joined by `\n`; `None` for a comment-only frame.
    pub data: Option<String>,
}

impl Frame {
    pub fn is_comment_only(&self) -> bool {
        self.data.is_none() && self.event.is_none()
    }

    pub fn is_done(&self) -> bool {
        self.data.as_deref() == Some("[DONE]")
    }

    /// Commit predicate: only a frame that carries data counts as output.
    /// A comment or keepalive never commits the response.
    pub fn is_output(&self) -> bool {
        self.data.is_some()
    }
}

/// Index just past the first complete frame in `buf` (blank-line terminated), if any.
/// Line endings may be `\n`, `\r\n` or `\r`.
fn frame_end(buf: &[u8]) -> Option<usize> {
    let mut i = 0;
    let mut prev_was_break = false;
    while i < buf.len() {
        let (is_break, width) = match buf[i] {
            b'\n' => (true, 1),
            b'\r' => {
                if i + 1 >= buf.len() {
                    return None; // may be the first half of \r\n
                }
                (true, if buf[i + 1] == b'\n' { 2 } else { 1 })
            }
            _ => (false, 1),
        };
        i += width;
        if is_break {
            if prev_was_break {
                return Some(i);
            }
            prev_was_break = true;
        } else {
            prev_was_break = false;
        }
    }
    None
}

fn parse(raw: &[u8]) -> Frame {
    let text = String::from_utf8_lossy(raw);
    let mut data: Vec<&str> = Vec::new();
    let mut event = None;
    for line in text.split(['\n', '\r']) {
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => data.push(value),
            "event" => event = Some(value.to_string()),
            _ => {}
        }
    }
    Frame {
        raw: raw.to_vec(),
        event,
        data: (!data.is_empty()).then(|| data.join("\n")),
    }
}

#[derive(Debug, Default)]
pub struct FrameSplitter {
    buf: Vec<u8>,
    committed: bool,
}

impl FrameSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed bytes; returns the frames completed by them. Bytes split anywhere,
    /// including inside a multi-byte character or a line terminator.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Frame>, SseError> {
        self.buf.extend_from_slice(chunk);
        let mut frames = Vec::new();
        while let Some(end) = frame_end(&self.buf) {
            let raw: Vec<u8> = self.buf.drain(..end).collect();
            let frame = parse(&raw);
            if frame.is_output() {
                self.committed = true;
            }
            frames.push(frame);
        }
        if self.buf.len() > MAX_FRAME_BYTES {
            return Err(SseError::FrameTooLarge);
        }
        Ok(frames)
    }

    /// True once a frame with data has been produced: from then on, never replay.
    pub fn committed(&self) -> bool {
        self.committed
    }

    pub fn pending_bytes(&self) -> usize {
        self.buf.len()
    }
}

/// Send keepalive comments to `tx` every `interval` until `work` finishes.
/// Returns `None` if the client went away first.
pub async fn keepalive_until<F: Future>(
    work: F,
    interval: Duration,
    tx: &mpsc::Sender<Bytes>,
) -> Option<F::Output> {
    let mut work = std::pin::pin!(work);
    loop {
        match tokio::time::timeout(interval, &mut work).await {
            Ok(out) => return Some(out),
            Err(_) => {
                if tx.send(Bytes::from_static(KEEPALIVE_BYTES)).await.is_err() {
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_frames_across_arbitrary_chunk_boundaries() {
        let stream = "data: {\"a\":1}\n\ndata: héllo\n\ndata: [DONE]\n\n".as_bytes();
        for cut in 1..stream.len() {
            let mut s = FrameSplitter::new();
            let mut frames = s.push(&stream[..cut]).unwrap_or_default();
            frames.extend(s.push(&stream[cut..]).unwrap_or_default());
            assert_eq!(frames.len(), 3, "cut at {cut}");
            assert_eq!(frames[1].data.as_deref(), Some("héllo"));
            assert!(frames[2].is_done());
            let joined: Vec<u8> = frames.iter().flat_map(|f| f.raw.clone()).collect();
            assert_eq!(joined, stream, "byte-identical, cut at {cut}");
        }
    }

    #[test]
    fn handles_crlf_and_multiline_data() {
        let mut s = FrameSplitter::new();
        let f = s
            .push(b"event: x\r\ndata: a\r\ndata: b\r\n\r\n")
            .unwrap_or_default();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].event.as_deref(), Some("x"));
        assert_eq!(f[0].data.as_deref(), Some("a\nb"));
    }

    #[test]
    fn keepalive_does_not_commit_but_data_does() {
        let mut s = FrameSplitter::new();
        let f = s.push(KEEPALIVE_BYTES).unwrap_or_default();
        assert!(f[0].is_comment_only() && !f[0].is_output());
        assert!(!s.committed());
        let _ = s.push(b"data: 1\n\n");
        assert!(s.committed());
    }

    #[test]
    fn buffer_is_bounded() {
        let mut s = FrameSplitter::new();
        let big = vec![b'x'; MAX_FRAME_BYTES + 1];
        assert_eq!(s.push(&big), Err(SseError::FrameTooLarge));
    }

    #[tokio::test(start_paused = true)]
    async fn keepalive_is_sent_while_work_runs_then_result_returns() {
        let (tx, mut rx) = mpsc::channel(16);
        let work = async {
            tokio::time::sleep(Duration::from_secs(25)).await;
            42
        };
        let out = keepalive_until(work, KEEPALIVE_INTERVAL, &tx).await;
        assert_eq!(out, Some(42));
        let mut n = 0;
        while let Ok(b) = rx.try_recv() {
            assert_eq!(&b[..], KEEPALIVE_BYTES);
            n += 1;
        }
        assert_eq!(n, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn keepalive_stops_when_the_client_is_gone() {
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let out = keepalive_until(std::future::pending::<()>(), Duration::from_secs(1), &tx).await;
        assert_eq!(out, None);
    }
}

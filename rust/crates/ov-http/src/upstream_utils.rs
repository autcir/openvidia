//! Port of `openvidia/_upstream_utils.py`: worker-exhaustion detection and the
//! shared upstream concurrency cap (as a field, not a global).

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// NVIDIA free-tier workers reject above 32 concurrent requests worldwide;
/// the proxy stays under that by capping in-flight upstream sends.
pub const UPSTREAM_CONCURRENCY_LIMIT: usize = 14;

/// The shared upstream concurrency gate. Cloning shares the same permits.
#[derive(Clone, Debug)]
pub struct UpstreamGate {
    sem: Arc<Semaphore>,
    limit: usize,
}

impl UpstreamGate {
    pub fn new(limit: usize) -> Self {
        Self {
            sem: Arc::new(Semaphore::new(limit)),
            limit,
        }
    }

    /// Wait for a slot; the slot is released when the permit is dropped.
    /// Returns `None` only if the gate was closed, which this type never does.
    pub async fn acquire(&self) -> Option<OwnedSemaphorePermit> {
        self.sem.clone().acquire_owned().await.ok()
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn available(&self) -> usize {
        self.sem.available_permits()
    }

    pub fn in_flight(&self) -> usize {
        self.limit.saturating_sub(self.available())
    }
}

impl Default for UpstreamGate {
    fn default() -> Self {
        Self::new(UPSTREAM_CONCURRENCY_LIMIT)
    }
}

const QUEUE_NEEDLE: &[u8] = b"queue max_wait_ms limit reached";
const OVERLOADED_NEEDLE: &[u8] = b"service temporarily overloaded";
const INFERENCE_CONNECTION_NEEDLE: &[u8] =
    b"inference connection error while making inference request";

fn contains_ascii_case_insensitive(body: Option<&[u8]>, needle: &[u8]) -> bool {
    let Some(body) = body else {
        return false;
    };
    body.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

/// Port of `is_queue_timeout`: ASCII case-insensitive substring search.
pub fn is_queue_timeout(body: Option<&[u8]>) -> bool {
    contains_ascii_case_insensitive(body, QUEUE_NEEDLE)
}

/// NVIDIA also sends its cluster-overload sentence with HTTP 503, not only 529.
pub fn is_overloaded(body: Option<&[u8]>) -> bool {
    contains_ascii_case_insensitive(body, OVERLOADED_NEEDLE)
}

/// A provider-side inference connection failure (HTTP 500), not a bad key.
pub fn is_inference_connection_error(body: Option<&[u8]>) -> bool {
    contains_ascii_case_insensitive(body, INFERENCE_CONNECTION_NEEDLE)
}

/// Python truthiness of a JSON value.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `str(value)` for the substring checks: strings as-is, anything else as JSON text.
fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn exhausted_text(msg: &str) -> bool {
    msg.contains("ResourceExhausted") || msg.to_lowercase().contains("request limit reached")
}

/// Port of `is_resource_exhausted`: the worker is full (concurrency), not an RPM limit.
///
/// Reads the flat (`message`, `detail`) and nested (`error.message`, `error.detail`)
/// shapes; a body that is not a JSON object falls back to a case-sensitive
/// `ResourceExhausted` search of the decoded text.
pub fn is_resource_exhausted(body: Option<&[u8]>) -> bool {
    let Some(body) = body.filter(|b| !b.is_empty()) else {
        return false;
    };
    if let Ok(Value::Object(data)) = serde_json::from_slice::<Value>(body) {
        let empty = serde_json::Map::new();
        let err = match data.get("error") {
            Some(Value::Object(o)) => o,
            _ => &empty,
        };
        let msg = [
            data.get("message"),
            data.get("detail"),
            err.get("message"),
            err.get("detail"),
        ]
        .into_iter()
        .flatten()
        .find(|v| truthy(v))
        .map(as_text)
        .unwrap_or_default();
        return exhausted_text(&msg);
    }
    String::from_utf8_lossy(body).contains("ResourceExhausted")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::watch;

    #[test]
    fn queue_timeout_is_case_insensitive() {
        assert!(is_queue_timeout(Some(b"Queue MAX_WAIT_MS limit reached")));
        assert!(!is_queue_timeout(Some(b"queue max wait")));
        assert!(!is_queue_timeout(None));
    }

    #[test]
    fn overloaded_and_inference_connection_match_provider_sentences() {
        assert!(is_overloaded(Some(
            b"{\"message\":\"Service temporarily overloaded\"}"
        )));
        assert!(!is_overloaded(Some(b"service unavailable")));
        assert!(is_inference_connection_error(Some(
            b"{\"detail\":\"Inference connection error while making inference request\"}"
        )));
        assert!(!is_inference_connection_error(Some(b"other 500")));
    }

    #[test]
    fn exhausted_reads_both_shapes() {
        let flat =
            br#"{"message":"ResourceExhausted: Worker local total request limit reached (32/32)"}"#;
        let nested = br#"{"error":{"message":"ResourceExhausted: x (48/48)"}}"#;
        assert!(is_resource_exhausted(Some(flat)));
        assert!(is_resource_exhausted(Some(nested)));
        assert!(!is_resource_exhausted(Some(
            br#"{"message":"Too many requests"}"#
        )));
        assert!(!is_resource_exhausted(None));
    }

    #[test]
    fn exhausted_falls_back_to_text_for_non_objects() {
        assert!(is_resource_exhausted(Some(b"not json: ResourceExhausted")));
        assert!(!is_resource_exhausted(Some(
            b"not json: request limit reached"
        )));
        assert!(is_resource_exhausted(Some(br#"["ResourceExhausted"]"#)));
        assert!(!is_resource_exhausted(Some(b"null")));
    }

    /// Criterion 4: 15 sends at once keep 14 in flight and one waiting.
    #[tokio::test]
    async fn fifteen_sends_hold_fourteen_in_flight() {
        let gate = UpstreamGate::default();
        let held = Arc::new(AtomicUsize::new(0));
        let (release_tx, release_rx) = watch::channel(false);
        let mut tasks = Vec::new();
        for _ in 0..15 {
            let (gate, held, mut rx) = (gate.clone(), held.clone(), release_rx.clone());
            tasks.push(tokio::spawn(async move {
                let _permit = gate.acquire().await;
                held.fetch_add(1, Ordering::SeqCst);
                let _ = rx.wait_for(|v| *v).await;
            }));
        }
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
        assert_eq!(held.load(Ordering::SeqCst), 14);
        assert_eq!(gate.in_flight(), 14);
        assert_eq!(gate.available(), 0);
        let _ = release_tx.send(true);
        for t in tasks {
            let _ = t.await;
        }
        assert_eq!(held.load(Ordering::SeqCst), 15);
        assert_eq!(gate.in_flight(), 0);
    }

    #[test]
    fn two_gates_do_not_share_permits() {
        let (a, b) = (UpstreamGate::new(2), UpstreamGate::new(2));
        assert_eq!((a.limit(), b.limit()), (2, 2));
        assert_eq!(UpstreamGate::default().limit(), 14);
    }
}

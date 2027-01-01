//! Failure taxonomy of one upstream attempt.
//!
//! Wave 3 change from the Python (`proxy_state.py:269`, analysis C.2): a 404
//! ("model not served") and a request rejection (400/422/...) are facts about the
//! catalog or the request, not signs that the model is down, so they never count
//! toward the model circuit. 5xx, timeouts and network faults still do.

use ov_http::upstream_utils::{
    is_inference_connection_error, is_overloaded, is_queue_timeout, is_resource_exhausted,
};

pub const GATEWAY_TIMEOUTS: [u16; 3] = [502, 503, 504];
pub const DETERMINISTIC_STATUSES: [u16; 6] = [400, 404, 405, 413, 415, 422];
pub const MAX_EXHAUSTED_WAITS: u32 = 6;
pub const MAX_NETWORK_ERRORS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureClass {
    /// 404: the model or path is not served. Leaves the live catalog after N probes.
    NotServed,
    /// 400/405/413/415/422: the request was refused. Never rotates, never scores.
    RequestRejected,
    /// 503 with the queue deadline text: the model was only queued.
    QueueTimeout,
    /// 429/503 with `ResourceExhausted`: the shared worker pool is full.
    WorkerExhausted,
    /// 529 overload.
    Overloaded,
    /// 429 without the exhaustion text: a real rate limit on the key.
    RateLimited,
    /// 502/503/504: the provider gave up. Opens the circuit.
    ProviderFault,
    /// Anything else (401, 403, 500, ...): the key is at fault.
    KeyFault,
}

impl FailureClass {
    /// Whether the attempt is scored against the model circuit.
    pub fn counts_against_model(self) -> bool {
        matches!(
            self,
            Self::RateLimited | Self::ProviderFault | Self::KeyFault
        )
    }

    pub fn is_deterministic(self) -> bool {
        matches!(self, Self::NotServed | Self::RequestRejected)
    }
}

/// A 403 that names the model, not the key. Seen on 1 Jan: one model refused under the
/// account's data policy took every key of that provider out of the pool, although the
/// same keys answered 200 on the other models.
fn is_model_refusal(body: Option<&[u8]>) -> bool {
    const PHRASES: [&str; 3] = [
        "is not available with no-training routing",
        "model alias is not granted",
        "is offered to a selected audience",
    ];
    let Some(body) = body else { return false };
    let text = String::from_utf8_lossy(body).to_lowercase();
    PHRASES.iter().any(|p| text.contains(p))
}

pub fn classify(status: u16, body: Option<&[u8]>) -> FailureClass {
    if status == 503 && is_queue_timeout(body) {
        return FailureClass::QueueTimeout;
    }
    if matches!(status, 429 | 503) && is_resource_exhausted(body) {
        return FailureClass::WorkerExhausted;
    }
    if status == 529 || (status == 503 && is_overloaded(body)) {
        return FailureClass::Overloaded;
    }
    if status == 500 && is_inference_connection_error(body) {
        return FailureClass::ProviderFault;
    }
    if status == 403 && is_model_refusal(body) {
        return FailureClass::NotServed;
    }
    match status {
        // 410 Gone ("end of life"): the model is retired, for every key.
        404 | 410 => FailureClass::NotServed,
        s if DETERMINISTIC_STATUSES.contains(&s) => FailureClass::RequestRejected,
        429 => FailureClass::RateLimited,
        s if GATEWAY_TIMEOUTS.contains(&s) => FailureClass::ProviderFault,
        _ => FailureClass::KeyFault,
    }
}

/// Port of `_detail_from_body`: the human sentence out of an error body, max 400 chars.
pub fn detail_from_body(body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        return String::new();
    }
    let cut = |s: &str| s.chars().take(400).collect::<String>();
    let Ok(serde_json::Value::Object(parsed)) = serde_json::from_str::<serde_json::Value>(body)
    else {
        return cut(body);
    };
    let text = |k: &str| {
        parsed
            .get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
    };
    let mut detail = text("detail").or(text("message")).or(text("title"));
    if let Some(serde_json::Value::Object(e)) = parsed.get("error")
        && let Some(m) = e
            .get("message")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
    {
        detail = Some(m);
    }
    match detail {
        Some(d) if !d.trim().is_empty() => cut(d.trim()),
        _ => cut(body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_classes_do_not_count_against_the_circuit() {
        // The 6 Dec bench: gemma 404, mistral-large 400, kimi 503.
        assert_eq!(classify(404, None), FailureClass::NotServed);
        assert_eq!(classify(400, None), FailureClass::RequestRejected);
        assert_eq!(classify(422, None), FailureClass::RequestRejected);
        assert_eq!(
            classify(503, Some(b"upstream down")),
            FailureClass::ProviderFault
        );
        assert!(!classify(404, None).counts_against_model());
        // One key is enough to know: 24 Dec, a retired model was asked again on seven of them.
        assert_eq!(classify(410, None), FailureClass::NotServed);
        assert!(!classify(400, None).counts_against_model());
        assert!(classify(503, None).counts_against_model());
        assert!(classify(429, Some(b"slow down")).counts_against_model());
        assert!(classify(401, None).counts_against_model());
    }

    #[test]
    fn exhaustion_and_queue_are_not_model_faults() {
        let full = br#"{"error":{"message":"ResourceExhausted: Worker local total request limit reached (48/48)"}}"#;
        assert_eq!(classify(503, Some(full)), FailureClass::WorkerExhausted);
        assert_eq!(classify(429, Some(full)), FailureClass::WorkerExhausted);
        assert_eq!(
            classify(503, Some(b"queue max_wait_ms limit reached")),
            FailureClass::QueueTimeout
        );
        assert!(!FailureClass::WorkerExhausted.counts_against_model());
        assert_eq!(classify(529, None), FailureClass::Overloaded);
        assert_eq!(
            classify(
                503,
                Some(b"{\"message\":\"Service temporarily overloaded\"}")
            ),
            FailureClass::Overloaded
        );
    }

    #[test]
    fn provider_inference_connection_error_is_not_a_key_fault() {
        let body = br#"{"detail":"Inference connection error while making inference request"}"#;
        assert_eq!(classify(500, Some(body)), FailureClass::ProviderFault);
        assert_eq!(classify(500, Some(b"boom")), FailureClass::KeyFault);
    }

    #[test]
    fn a_403_about_one_model_is_not_a_key_fault() {
        let model = br#"{"error":{"type":"permission_error","message":"m-latest is not available with no-training routing. To use it, turn it off in Settings"}}"#;
        assert_eq!(classify(403, Some(model)), FailureClass::NotServed);
        assert!(!classify(403, Some(model)).counts_against_model());
        assert_eq!(
            classify(403, Some(br#"{"detail":"Authorization failed"}"#)),
            FailureClass::KeyFault
        );
        assert_eq!(classify(403, None), FailureClass::KeyFault);
        assert_eq!(classify(401, Some(model)), FailureClass::KeyFault);
    }

    #[test]
    fn detail_prefers_nested_error_message() {
        assert_eq!(
            detail_from_body(r#"{"detail":"a","error":{"message":"b"}}"#),
            "b"
        );
        assert_eq!(detail_from_body(r#"{"title":" t "}"#), "t");
        assert_eq!(detail_from_body("plain"), "plain");
        assert_eq!(detail_from_body("  "), "");
        assert_eq!(detail_from_body(r#"{"x":1}"#), r#"{"x":1}"#);
    }
}

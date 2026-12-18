//! Rotation phase against a fake pool and a scripted sender, on paused time.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use ov_rotation::engine::*;
use ov_rotation::taxonomy::{FailureClass, classify};

#[derive(Default)]
struct Pool {
    keys: Vec<String>,
    throttled: bool,
    model_results: Mutex<Vec<ModelResult>>,
    failed: Mutex<Vec<(String, Option<u16>)>>,
    in_flight: Mutex<i64>,
    exhausted: Mutex<u32>,
    logs: Mutex<Vec<String>>,
    rotations: Mutex<u32>,
    last_key: Mutex<Option<String>>,
}

impl KeyPool for Pool {
    fn candidates(&self, _m: &str) -> Vec<(usize, String)> {
        self.keys.iter().cloned().enumerate().collect()
    }
    fn is_pool_throttled(&self) -> bool {
        self.throttled
    }
    fn key_can_send_rpm(&self, _k: &str) -> bool {
        true
    }
    fn is_key_on_cooldown(&self, k: &str) -> bool {
        self.failed.lock().unwrap().iter().any(|(f, _)| f == k)
    }
    fn record_request(&self, k: &str) {
        *self.last_key.lock().unwrap() = Some(k.to_string());
    }
    fn record_rotation(&self) {
        *self.rotations.lock().unwrap() += 1;
        *self.last_key.lock().unwrap() = None;
    }
    fn begin_in_flight(&self, _k: &str) {
        *self.in_flight.lock().unwrap() += 1;
    }
    fn end_in_flight(&self, _k: &str) {
        *self.in_flight.lock().unwrap() -= 1;
    }
    fn record_model_result(&self, _m: &str, r: ModelResult) {
        self.model_results.lock().unwrap().push(r);
    }
    fn record_key_model_result(&self, _k: &str, _m: &str, _ok: bool, _t: Option<f64>) {}
    fn mark_key_failed(&self, k: &str, s: Option<u16>, _b: Option<&str>, _r: Option<&str>) {
        self.failed.lock().unwrap().push((k.to_string(), s));
    }
    fn record_key_exhausted(&self, _k: &str) {
        *self.exhausted.lock().unwrap() += 1;
    }
    fn note_deterministic(&self, _m: &str, _b: &str) -> Option<u64> {
        None
    }
    fn log(&self, l: &str) {
        self.logs.lock().unwrap().push(l.to_string());
    }
}

struct Script(Mutex<VecDeque<SendResult<&'static str>>>);

impl Sender for Script {
    type Resp = &'static str;
    async fn send(&self, _k: &str, _i: usize, _t: Duration) -> SendResult<&'static str> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(SendResult::Other("script empty".into()))
    }
}

fn fail(status: u16, body: &str) -> SendResult<&'static str> {
    SendResult::Failure {
        status,
        body: body.as_bytes().to_vec(),
        retry_after: None,
    }
}

fn cfg() -> PhaseConfig {
    PhaseConfig {
        max_attempts: 7,
        read_timeout: Duration::from_secs(180),
        probe_timeout: None,
        max_529_retries: 2,
        backoff_529: Duration::from_secs(2),
    }
}

fn pool(n: usize) -> Pool {
    Pool {
        keys: (0..n).map(|i| format!("k{i}")).collect(),
        ..Pool::default()
    }
}

fn eligible(p: &Pool) -> HashSet<String> {
    p.keys.iter().cloned().collect()
}

async fn run(p: &Pool, steps: Vec<SendResult<&'static str>>) -> PhaseResult<&'static str> {
    let s = Script(Mutex::new(steps.into()));
    rotation_phase(
        p,
        &s,
        "vendor/m",
        &eligible(p),
        &cfg(),
        "t",
        "opencode/2.5.1",
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn first_key_success_keeps_the_claim_and_scores_ok() {
    let p = pool(3);
    let r = run(&p, vec![SendResult::Success("hi")]).await;
    assert_eq!(r.resp, Some(("hi", "k0".to_string(), 0)));
    assert_eq!(*p.in_flight.lock().unwrap(), 1);
    assert!(p.model_results.lock().unwrap()[0].ok);
}

#[tokio::test(start_paused = true)]
async fn auth_failure_marks_the_key_and_rotates() {
    let p = pool(3);
    let r = run(&p, vec![fail(401, "bad key"), SendResult::Success("hi")]).await;
    assert_eq!(r.resp.map(|x| x.1), Some("k1".to_string()));
    assert_eq!(p.failed.lock().unwrap()[0], ("k0".to_string(), Some(401)));
    assert_eq!(*p.in_flight.lock().unwrap(), 1);
    assert_eq!(*p.rotations.lock().unwrap(), 1);
}

/// A 529 retry on the same key is not a rotation from one key to another.
#[tokio::test(start_paused = true)]
async fn overload_retry_on_the_same_key_is_not_a_rotation() {
    let p = pool(2);
    let r = run(&p, vec![fail(529, "busy"), SendResult::Success("ok")]).await;
    assert_eq!(r.resp.map(|x| x.1), Some("k0".to_string()));
    assert_eq!(*p.rotations.lock().unwrap(), 0);
}

/// Until 13 December 2026 the lines of the rotation named the model and the key and
/// never the client: 34 thousand rejections in an hour could not be attributed to a
/// program. Every line of an attempt now carries who asked, and a label that is
/// missing stays out of the text instead of printing an empty marker.
#[tokio::test(start_paused = true)]
async fn every_line_of_an_attempt_names_the_client() {
    let p = pool(3);
    let r = run(&p, vec![fail(429, "slow down"), SendResult::Success("hi")]).await;
    assert_eq!(r.resp.map(|x| x.1), Some("k1".to_string()));
    let logs = p.logs.lock().unwrap().clone();
    let with_caller = logs
        .iter()
        .filter(|l| l.contains("← opencode/2.5.1"))
        .count();
    assert!(
        logs.len() >= 3,
        "expected the tag and the rejection, got {logs:?}"
    );
    assert_eq!(
        with_caller,
        logs.len(),
        "every line carries the caller: {logs:?}"
    );

    let anonymous = pool(1);
    let s = Script(Mutex::new(vec![fail(429, "slow down")].into()));
    rotation_phase(
        &anonymous,
        &s,
        "vendor/m",
        &eligible(&anonymous),
        &cfg(),
        "t",
        "",
    )
    .await;
    let logs = anonymous.logs.lock().unwrap();
    assert!(!logs.is_empty());
    assert!(
        logs.iter().all(|l| !l.contains("←")),
        "no marker when the caller is unknown: {logs:?}"
    );
}

/// Bench classes: 404 and 400 stop the phase and never score the model circuit.
/// A 404 is marked apart: the request is valid, only the model is unrouted, so the
/// caller may still reach a configured fallback.
#[tokio::test(start_paused = true)]
async fn not_served_and_rejected_do_not_open_the_circuit() {
    for (status, expected) in [
        (404u16, FailureClassTag::NotServed),
        (400, FailureClassTag::Deterministic),
        (422, FailureClassTag::Deterministic),
    ] {
        let p = pool(3);
        let r = run(&p, vec![fail(status, r#"{"detail":"nope"}"#)]).await;
        assert!(r.resp.is_none());
        assert_eq!(r.outcome.status, Some(status));
        assert_eq!(r.outcome.class, Some(expected), "status {status}");
        assert!(
            p.model_results.lock().unwrap().is_empty(),
            "status {status}"
        );
        assert!(p.failed.lock().unwrap().is_empty());
        assert_eq!(*p.in_flight.lock().unwrap(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn gateway_failure_scores_the_model_but_not_the_key() {
    let p = pool(2);
    let r = run(&p, vec![fail(503, "down"), SendResult::Success("ok")]).await;
    assert!(r.resp.is_some());
    let results = p.model_results.lock().unwrap();
    assert_eq!(results[0].status, 503);
    assert!(p.failed.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn worker_exhaustion_waits_without_burning_budget_or_key() {
    let p = pool(1);
    let full = r#"{"error":{"message":"ResourceExhausted: Worker local total request limit reached (48/48)"}}"#;
    let started = tokio::time::Instant::now();
    let r = run(
        &p,
        vec![fail(503, full), fail(429, full), SendResult::Success("ok")],
    )
    .await;
    assert!(r.resp.is_some());
    assert!(p.model_results.lock().unwrap().iter().all(|m| m.ok));
    assert!(p.failed.lock().unwrap().is_empty());
    assert_eq!(*p.exhausted.lock().unwrap(), 2);
    assert!(started.elapsed() >= Duration::from_millis(1600));
}

#[tokio::test(start_paused = true)]
async fn exhaustion_has_its_own_bound() {
    let p = pool(3);
    let full = r#"{"message":"ResourceExhausted"}"#;
    let steps = (0..20).map(|_| fail(429, full)).collect();
    let r = run(&p, steps).await;
    assert!(r.resp.is_none());
    assert_eq!(*p.exhausted.lock().unwrap(), 6);
}

#[tokio::test(start_paused = true)]
async fn read_timeout_stops_the_phase_without_cooling_keys() {
    let p = pool(3);
    let r = run(
        &p,
        vec![SendResult::ReadTimeout, SendResult::Success("never")],
    )
    .await;
    assert!(r.resp.is_none());
    assert_eq!(r.outcome.status, Some(504));
    assert!(
        p.model_results.lock().unwrap().is_empty(),
        "forward records the timeout once, at the end of the phase"
    );
    assert!(p.failed.lock().unwrap().is_empty());
    assert_eq!(*p.in_flight.lock().unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_stream_is_a_provider_fault_not_a_key_fault() {
    let p = pool(2);
    let r = run(
        &p,
        vec![
            SendResult::Interrupted("stream broke".into()),
            SendResult::Success("ok"),
        ],
    )
    .await;
    assert_eq!(r.resp.map(|x| x.1), Some("k1".to_string()));
    assert!(p.failed.lock().unwrap().is_empty());
    let results = p.model_results.lock().unwrap();
    assert_eq!(results.len(), 2, "one failure, then the retry succeeds");
    assert!(!results[0].ok);
    assert_eq!(results[0].status, 502);
    assert!(results[1].ok);
}

#[tokio::test(start_paused = true)]
async fn probe_timeout_applies_only_to_the_first_attempt() {
    struct Timeouts {
        steps: Mutex<VecDeque<SendResult<&'static str>>>,
        seen: Mutex<Vec<Duration>>,
    }

    impl Sender for Timeouts {
        type Resp = &'static str;

        async fn send(&self, _k: &str, _i: usize, t: Duration) -> SendResult<&'static str> {
            self.seen.lock().unwrap().push(t);
            self.steps.lock().unwrap().pop_front().unwrap()
        }
    }

    for (probe_timeout, expected) in [
        (Some(Duration::from_secs(90)), vec![90, 60]),
        (None, vec![60, 60]),
    ] {
        let p = pool(2);
        let s = Timeouts {
            steps: Mutex::new(VecDeque::from([
                fail(401, "rotate"),
                SendResult::Success("ok"),
            ])),
            seen: Mutex::new(Vec::new()),
        };
        let r = rotation_phase(
            &p,
            &s,
            "vendor/m",
            &eligible(&p),
            &PhaseConfig {
                read_timeout: Duration::from_secs(60),
                probe_timeout,
                ..cfg()
            },
            "timeouts",
            "opencode/2.5.1",
        )
        .await;
        assert!(r.resp.is_some());
        let seen = s.seen.lock().unwrap();
        let seconds: Vec<u64> = seen.iter().map(Duration::as_secs).collect();
        assert_eq!(seconds, expected);
    }
}

#[tokio::test(start_paused = true)]
async fn three_network_errors_report_503_and_spare_the_keys() {
    let p = pool(5);
    let steps = (0..5)
        .map(|_| SendResult::Connect("refused".into()))
        .collect();
    let r = run(&p, steps).await;
    assert!(r.resp.is_none());
    assert_eq!(r.outcome.status, Some(503));
    assert!(p.failed.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn pool_throttle_stops_before_sending() {
    let p = Pool {
        throttled: true,
        ..pool(3)
    };
    let r = run(&p, vec![SendResult::Success("never")]).await;
    assert!(r.resp.is_none());
    assert_eq!(r.outcome.status, Some(429));
}

#[tokio::test(start_paused = true)]
async fn attempt_budget_is_bounded() {
    let p = pool(30);
    let steps = (0..40).map(|_| fail(401, "x")).collect();
    let r = run(&p, steps).await;
    assert!(r.resp.is_none());
    assert_eq!(p.failed.lock().unwrap().len(), 7);
}

#[tokio::test(start_paused = true)]
async fn overload_529_retries_the_same_key_then_succeeds() {
    let p = pool(2);
    let r = run(
        &p,
        vec![
            fail(529, "busy"),
            fail(529, "busy"),
            SendResult::Success("ok"),
        ],
    )
    .await;
    assert_eq!(r.resp.map(|x| x.1), Some("k0".to_string()));
    assert_eq!(*p.in_flight.lock().unwrap(), 1);
    let m = p.model_results.lock().unwrap();
    assert!(
        m.iter().all(|x| x.ok),
        "529 is not scored against the model"
    );
}

/// NVIDIA sends its overload sentence with HTTP 503 as well as 529: it must get
/// the same same-key retry, never a key cooldown or a model-circuit strike.
#[tokio::test(start_paused = true)]
async fn overload_503_retries_the_same_key_then_succeeds() {
    let p = pool(2);
    let overloaded = r#"{"message":"Service temporarily overloaded"}"#;
    let r = run(&p, vec![fail(503, overloaded), SendResult::Success("ok")]).await;
    assert_eq!(r.resp.map(|x| x.1), Some("k0".to_string()));
    assert_eq!(*p.rotations.lock().unwrap(), 0);
    assert!(p.failed.lock().unwrap().is_empty());
    let m = p.model_results.lock().unwrap();
    assert!(
        m.iter().all(|x| x.ok),
        "503 overload is not scored against the model"
    );
}

/// A provider-side inference connection error (HTTP 500) must not cool a key.
#[tokio::test(start_paused = true)]
async fn provider_inference_connection_error_spares_the_key() {
    let p = pool(2);
    let body = r#"{"detail":"Inference connection error while making inference request"}"#;
    let r = run(&p, vec![fail(500, body), SendResult::Success("ok")]).await;
    assert!(r.resp.is_some());
    assert!(p.failed.lock().unwrap().is_empty());
    let results = p.model_results.lock().unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].status, 500);
    assert!(results[1].ok);
}

/// A metadata call without a model names the route, not an empty subject.
#[tokio::test(start_paused = true)]
async fn a_metadata_route_without_a_model_logs_the_route_name() {
    let p = pool(1);
    let s = Script(Mutex::new(vec![SendResult::Success("ok")].into()));
    rotation_phase(
        &p,
        &s,
        "",
        &eligible(&p),
        &cfg(),
        "models",
        "opencode/2.5.1",
    )
    .await;
    let logs = p.logs.lock().unwrap();
    assert_eq!(logs.as_slice(), ["  models ← opencode/2.5.1"]);
}

/// A cancelled phase must not leave the key's in-flight claim behind: the client
/// left, so no inference is running for it any more.
#[tokio::test(start_paused = true)]
async fn cancellation_releases_the_in_flight_claim() {
    struct Pending;
    impl Sender for Pending {
        type Resp = &'static str;
        async fn send(&self, _k: &str, _i: usize, _t: Duration) -> SendResult<&'static str> {
            std::future::pending().await
        }
    }

    let p = std::sync::Arc::new(pool(1));
    let s = Pending;
    let p2 = p.clone();
    let task = tokio::spawn(async move {
        let eligible = HashSet::from(["k0".to_string()]);
        rotation_phase(
            &*p2,
            &s,
            "vendor/m",
            &eligible,
            &PhaseConfig {
                max_attempts: 1,
                read_timeout: Duration::from_secs(60),
                probe_timeout: None,
                max_529_retries: 1,
                backoff_529: Duration::from_secs(1),
            },
            "cancel",
            "opencode/2.5.1",
        )
        .await
    });
    tokio::task::yield_now().await;
    assert_eq!(*p.in_flight.lock().unwrap(), 1);
    task.abort();
    let _ = task.await;
    assert_eq!(*p.in_flight.lock().unwrap(), 0);
}

#[test]
fn taxonomy_agrees_with_the_engine() {
    assert_eq!(classify(529, None), FailureClass::Overloaded);
}

/// The provider's own sentence has to reach the log: on 13 Dec 34k rejections were
/// logged as "HTTP 400" with no reason, and the cause could not be found afterwards.
#[tokio::test(start_paused = true)]
async fn a_rejection_is_logged_with_the_provider_detail() {
    let p = pool(1);
    let body = r#"{"error":{"message":"Validation: tools array cannot be empty; omit the field entirely"}}"#;
    run(&p, vec![fail(400, body)]).await;
    let logs = p.logs.lock().unwrap().clone();
    assert!(
        logs.iter()
            .any(|l| l.contains("HTTP 400") && l.contains("tools array cannot be empty")),
        "logs were {logs:?}"
    );
    // One line, cut short: a multi-line body must not split the log entry.
    assert!(logs.iter().all(|l| !l.contains('\n')), "logs were {logs:?}");
}

#[tokio::test(start_paused = true)]
async fn an_empty_error_body_keeps_the_plain_status_line() {
    let p = pool(1);
    run(&p, vec![fail(400, "")]).await;
    let logs = p.logs.lock().unwrap().clone();
    assert!(
        logs.iter()
            .any(|l| l.trim_end().ends_with("vendor/m key[0] HTTP 400")
                || l.trim_end().ends_with("← opencode/2.5.1 key[0] HTTP 400")),
        "logs were {logs:?}"
    );
}

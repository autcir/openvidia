//! The bounded rotation phase of `responses_shim._rotation_phase`, over two traits
//! (`KeyPool`, `Sender`) so it runs with no network and no Python state.
//!
//! Intended differences from the Python, each to be pinned by a recorded case:
//! - a read timeout stops the whole phase (the Python comment says so, but its
//!   `break` only left the candidate loop and the next pass resent the request);
//! - 404 and request rejections do not score the model circuit (see `taxonomy`);
//! - a successful 529 retry re-takes the in-flight claim the failed attempt released.

use std::collections::HashSet;
use std::time::Duration;

use ov_http::upstream_utils::{is_queue_timeout, is_resource_exhausted};
use tokio::time::{Instant, sleep};

use crate::taxonomy::{FailureClass, MAX_EXHAUSTED_WAITS, MAX_NETWORK_ERRORS, classify};

pub const PASSES: usize = 3;
pub const PASS_PAUSE: Duration = Duration::from_secs(1);
pub const NETWORK_PAUSE: Duration = Duration::from_millis(500);
pub const EXHAUSTED_PAUSE: Duration = Duration::from_millis(800);

/// What one send produced.
#[derive(Debug)]
pub enum SendResult<R> {
    /// HTTP 200; the caller keeps the in-flight claim until the body ends.
    Success(R),
    Failure {
        status: u16,
        body: Vec<u8>,
        retry_after: Option<String>,
    },
    /// No first byte before the read timeout.
    ReadTimeout,
    /// Connect timeout or connect error.
    Connect(String),
    /// The provider opened the stream and then broke it before any output.
    Interrupted(String),
    /// A whole answer that is only reasoning: the model used up every token it was allowed.
    Wordless,
    Other(String),
}

pub trait Sender {
    type Resp;
    fn send(
        &self,
        key: &str,
        idx: usize,
        timeout: Duration,
    ) -> impl std::future::Future<Output = SendResult<Self::Resp>> + Send;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ModelResult {
    pub ok: bool,
    pub status: u16,
    pub ttft: Option<f64>,
    pub too_slow: bool,
}

/// The slice of `ProxyState` the phase needs. Implementations use interior mutability.
pub trait KeyPool {
    fn candidates(&self, model: &str) -> Vec<(usize, String)>;
    fn is_pool_throttled(&self) -> bool;
    fn key_can_send_rpm(&self, key: &str) -> bool;
    fn is_key_on_cooldown(&self, key: &str) -> bool;
    fn record_request(&self, key: &str);
    /// Called when a request moves from one key to another, not on a 529 retry.
    fn record_rotation(&self) {}
    fn begin_in_flight(&self, key: &str);
    fn end_in_flight(&self, key: &str);
    fn record_model_result(&self, model: &str, r: ModelResult);
    fn record_key_model_result(&self, key: &str, model: &str, ok: bool, ttft: Option<f64>);
    fn mark_key_failed(
        &self,
        key: &str,
        status: Option<u16>,
        body: Option<&str>,
        retry_after: Option<&str>,
    );
    fn record_key_exhausted(&self, key: &str);
    /// A deterministic rejection that may state the model's real context window.
    fn note_deterministic(&self, model: &str, body: &str) -> Option<u64>;
    fn log(&self, line: &str);
}

#[derive(Clone, Debug)]
pub struct PhaseConfig {
    pub max_attempts: usize,
    pub read_timeout: Duration,
    /// First attempt only: detect dead models quickly.
    pub probe_timeout: Option<Duration>,
    pub max_529_retries: u32,
    pub backoff_529: Duration,
}

/// Last upstream outcome, for answering with what the provider said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub status: Option<u16>,
    pub body: String,
    pub class: Option<FailureClassTag>,
}

/// Mirror of the Python outcome flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureClassTag {
    Deterministic,
    /// 404: the provider does not serve this model right now. The request is fine, so
    /// the caller may still reach a configured fallback instead of returning an error.
    NotServed,
    /// The model thought until its tokens ended and wrote nothing. The key and the model work.
    Wordless,
    Exhausted,
    QueueTimeout,
}

#[derive(Debug)]
pub struct PhaseResult<R> {
    /// `(response, key, index)` on success.
    pub resp: Option<(R, String, usize)>,
    pub outcome: Outcome,
}

fn lossy(body: &[u8]) -> String {
    String::from_utf8_lossy(body).chars().take(500).collect()
}

/// One log line per attempt: the provider's sentence on a single line, cut short.
/// The dashboard ring redacts credentials; this only keeps the line readable.
fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max).collect();
    format!("{cut}…")
}

/// Releases a send's in-flight claim on every exit, including cancellation of the
/// whole phase when the client leaves mid-request. The successful path disarms it
/// and transfers the claim to the caller (`forward::Claim`).
struct InFlight<'a, P: KeyPool> {
    pool: &'a P,
    key: String,
    armed: bool,
}

impl<'a, P: KeyPool> InFlight<'a, P> {
    fn new(pool: &'a P, key: &str) -> Self {
        Self {
            pool,
            key: key.to_string(),
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<P: KeyPool> Drop for InFlight<'_, P> {
    fn drop(&mut self) {
        if self.armed {
            self.pool.end_in_flight(&self.key);
        }
    }
}

pub async fn rotation_phase<P: KeyPool, S: Sender>(
    pool: &P,
    sender: &S,
    model: &str,
    eligible: &HashSet<String>,
    cfg: &PhaseConfig,
    log_tag: &str,
    // `caller` names who asked: until 13 December 2026 these lines named the model
    // and the key but never the client, so a storm was unattributable.
    caller: &str,
) -> PhaseResult<S::Resp> {
    // Every line of this phase carries it: a rejection without the client is not
    // evidence of anything days later.
    let who = if caller.is_empty() {
        String::new()
    } else {
        format!(" ← {caller}")
    };
    // Metadata calls (`GET /v1/models`) have no model: name the route instead of
    // printing an empty subject before the caller.
    let head = if model.is_empty() {
        format!("  {log_tag}{who}")
    } else {
        format!("  {log_tag}: {model}{who}")
    };
    let mut attempts = 0usize;
    let mut exhausted_waits = 0u32;
    let mut network_errors = 0u32;
    let mut last_key: Option<String> = None;
    let mut outcome = Outcome::default();
    macro_rules! stop {
        () => {
            return PhaseResult {
                resp: None,
                outcome,
            }
        };
    }
    'passes: for pass in 0..PASSES {
        if pass > 0 {
            sleep(PASS_PAUSE).await;
        }
        for (idx, key) in pool.candidates(model) {
            if !eligible.contains(&key) {
                continue;
            }
            if attempts >= cfg.max_attempts {
                stop!();
            }
            if pool.is_pool_throttled() {
                outcome = Outcome {
                    status: Some(429),
                    body: "account-wide rate limit".into(),
                    class: None,
                };
                stop!();
            }
            if !pool.key_can_send_rpm(&key) || pool.is_key_on_cooldown(&key) {
                continue;
            }
            attempts += 1;
            if last_key.as_deref() != Some(key.as_str()) {
                if last_key.is_some() {
                    pool.record_rotation();
                }
                last_key = Some(key.clone());
            }
            pool.record_request(&key);
            pool.begin_in_flight(&key);
            let mut claim = InFlight::new(pool, &key);
            let t0 = Instant::now();
            let timeout = match cfg.probe_timeout {
                Some(p) if attempts == 1 => p,
                _ => cfg.read_timeout,
            };
            let res = sender.send(&key, idx, timeout).await;
            // Every line about this attempt says who asked: a rejection without the
            // client is not evidence of anything days later. `pool.log` keeps one
            // line per call, so the tag and the reason stay two lines, same second.
            pool.log(&head);
            let (mut status, mut body_bytes, mut retry_after) = match res {
                SendResult::Success(resp) => {
                    let ttft = t0.elapsed().as_secs_f64();
                    pool.record_model_result(
                        model,
                        ModelResult {
                            ok: true,
                            ttft: Some(ttft),
                            ..ModelResult::default()
                        },
                    );
                    pool.record_key_model_result(&key, model, true, Some(ttft));
                    claim.disarm();
                    return PhaseResult {
                        resp: Some((resp, key, idx)),
                        outcome,
                    };
                }
                SendResult::ReadTimeout => {
                    pool.log(&format!(
                        "{head} key[{idx}] no first byte in {:.0}s — model too slow, not a key fault",
                        timeout.as_secs_f64()
                    ));
                    pool.record_key_model_result(&key, model, false, None);
                    outcome = Outcome {
                        status: Some(504),
                        body: "model produced no first byte".into(),
                        class: None,
                    };
                    break 'passes;
                }
                SendResult::Wordless => {
                    pool.log(&format!(
                        "{head} key[{idx}] every token went into reasoning, no answer was written"
                    ));
                    outcome = Outcome {
                        status: Some(504),
                        body: "the model used every token to think and wrote no answer; allow more tokens".into(),
                        class: Some(FailureClassTag::Wordless),
                    };
                    break 'passes;
                }
                SendResult::Connect(msg) => {
                    network_errors += 1;
                    pool.log(&format!(
                        "{head} key[{idx}] {msg} (network — not a key fault)"
                    ));
                    if network_errors >= MAX_NETWORK_ERRORS {
                        pool.log(&format!(
                            "{head} {network_errors} consecutive network errors — network appears down, stopping rotation"
                        ));
                        outcome = Outcome {
                            status: Some(503),
                            body: "network unreachable".into(),
                            class: None,
                        };
                        stop!();
                    }
                    sleep(NETWORK_PAUSE).await;
                    outcome = Outcome {
                        status: None,
                        body: msg,
                        class: None,
                    };
                    continue;
                }
                SendResult::Interrupted(msg) => {
                    pool.log(&format!(
                        "{head} key[{idx}] {msg} (provider stream fault — not a key fault)"
                    ));
                    pool.record_model_result(
                        model,
                        ModelResult {
                            status: 502,
                            ..ModelResult::default()
                        },
                    );
                    pool.record_key_model_result(&key, model, false, None);
                    outcome = Outcome {
                        status: None,
                        body: msg,
                        class: None,
                    };
                    continue;
                }
                SendResult::Other(msg) => {
                    pool.log(&format!("{head} key[{idx}] {msg} (rotating)"));
                    pool.mark_key_failed(&key, None, None, None);
                    outcome = Outcome {
                        status: None,
                        body: msg,
                        class: None,
                    };
                    continue;
                }
                SendResult::Failure {
                    status,
                    body,
                    retry_after,
                } => (status, body, retry_after),
            };
            let detail = crate::taxonomy::detail_from_body(&lossy(&body_bytes));
            if detail.is_empty() {
                pool.log(&format!("{head} key[{idx}] HTTP {status}"));
            } else {
                pool.log(&format!(
                    "{head} key[{idx}] HTTP {status}: {}",
                    one_line(&detail, 160)
                ));
            }
            let mut class = classify(status, Some(&body_bytes));
            if class == FailureClass::QueueTimeout {
                pool.record_model_result(
                    model,
                    ModelResult {
                        status,
                        ..ModelResult::default()
                    },
                );
                outcome = Outcome {
                    status: Some(503),
                    body: lossy(&body_bytes),
                    class: Some(FailureClassTag::QueueTimeout),
                };
                stop!();
            }
            if class.counts_against_model() {
                pool.record_model_result(
                    model,
                    ModelResult {
                        status,
                        ..ModelResult::default()
                    },
                );
                pool.record_key_model_result(&key, model, false, None);
            }
            outcome = Outcome {
                status: Some(status),
                body: lossy(&body_bytes),
                class: (class == FailureClass::WorkerExhausted)
                    .then_some(FailureClassTag::Exhausted),
            };

            if class == FailureClass::Overloaded {
                let mut still_overloaded = true;
                for retry in 1..=cfg.max_529_retries {
                    pool.log(&format!(
                        "{head} key[{idx}] HTTP {status} overload — pausing {:.1}s (retry {retry}/{})",
                        cfg.backoff_529.as_secs_f64(),
                        cfg.max_529_retries
                    ));
                    sleep(cfg.backoff_529).await;
                    match sender.send(&key, idx, timeout).await {
                        SendResult::Success(resp) => {
                            let ttft = t0.elapsed().as_secs_f64();
                            pool.record_model_result(
                                model,
                                ModelResult {
                                    ok: true,
                                    ttft: Some(ttft),
                                    ..ModelResult::default()
                                },
                            );
                            pool.record_key_model_result(&key, model, true, Some(ttft));
                            claim.disarm();
                            return PhaseResult {
                                resp: Some((resp, key, idx)),
                                outcome,
                            };
                        }
                        SendResult::Failure {
                            status: s,
                            body: b,
                            retry_after: r,
                        } => {
                            status = s;
                            body_bytes = b;
                            retry_after = r;
                            if classify(status, Some(&body_bytes)) != FailureClass::Overloaded {
                                still_overloaded = false;
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                if still_overloaded
                    && classify(status, Some(&body_bytes)) == FailureClass::Overloaded
                {
                    pool.log(&format!(
                        "{head} key[{idx}] HTTP {status} overload retries exhausted"
                    ));
                    continue;
                }
                class = classify(status, Some(&body_bytes));
                outcome.status = Some(status);
                outcome.body = lossy(&body_bytes);
            }

            if class.is_deterministic() {
                // A 404 says the provider does not serve the model now: the request itself
                // is fine, so `forward` may still reach the configured fallback. Any other
                // rejection is about the request and ends here.
                let not_served = class == FailureClass::NotServed;
                let line = if not_served {
                    format!("{head} HTTP {status} not served — no key to rotate to")
                } else {
                    format!("{head} HTTP {status} is a request error — not rotating")
                };
                pool.log(&line);
                outcome = Outcome {
                    status: Some(status),
                    body: lossy(&body_bytes),
                    class: Some(if not_served {
                        FailureClassTag::NotServed
                    } else {
                        FailureClassTag::Deterministic
                    }),
                };
                if !outcome.body.is_empty()
                    && let Some(n) = pool.note_deterministic(model, &outcome.body)
                {
                    pool.log(&format!("⧉ learned {model} context window = {n} tokens"));
                }
                stop!();
            }

            let exhausted = matches!(status, 429 | 503)
                && is_resource_exhausted(Some(&body_bytes))
                && !is_queue_timeout(Some(&body_bytes));
            if exhausted {
                exhausted_waits += 1;
                if exhausted_waits > MAX_EXHAUSTED_WAITS {
                    pool.log(&format!("{head} upstream workers full — giving up"));
                    stop!();
                }
                attempts -= 1;
                pool.log(&format!(
                    "{head} key[{idx}] ResourceExhausted (worker full) — pausing 0.8s"
                ));
                pool.record_key_exhausted(&key);
                sleep(EXHAUSTED_PAUSE).await;
                continue;
            }
            if class == FailureClass::ProviderFault {
                pool.log(&format!("{head} HTTP {status} gateway failure"));
                continue;
            }
            let text = lossy(&body_bytes);
            pool.mark_key_failed(
                &key,
                Some(status),
                (!text.is_empty()).then_some(text.as_str()),
                retry_after.as_deref(),
            );
        }
    }
    stop!()
}

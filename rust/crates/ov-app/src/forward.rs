//! The path of one upstream request through the whole stack: endpoint choice
//! (`EndpointBreaker`), key rotation (`rotation_phase`), the gate, and the opt-in
//! provider fallback. Port of the body of `proxy_handler` in `proxy_app.py`.
//!
//! Simplifications against the Python, all deliberate and listed in the wave 5 outcome note:
//! no automatic model swap (`get_fallback_model` lives in the PyO3-only `ov-failover`
//! crate): an open circuit answers 503 with `Retry-After`, which is the honest
//! behaviour of `fallback=off`; no compaction call; no `model_options.json` toggle.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::HeaderMap as AxumHeaders;
use bytes::Bytes;
use ov_http::breaker::EndpointBreaker;
use ov_http::client::Upstream;
use ov_http::provider::{load_provider_configs_from_env, try_fallback};
use ov_rotation::engine::{FailureClassTag, KeyPool, Outcome, PhaseConfig, rotation_phase};
use ov_rotation::taxonomy::detail_from_body;
use serde_json::{Value, json};

use crate::embeddings::EmbeddingCache;
use crate::pool::NativePool;
use crate::routing::Routing;
use crate::upstream::{ChatSender, Opened, OpenedBody, forwarded_from};

pub const MAX_ROTATE_ATTEMPTS: usize = 5;
pub const MODEL_PROBE_TIMEOUT: Duration = Duration::from_secs(90);
pub const MIN_LIVE_FRACTION: f64 = 0.05;
pub const QUEUE_RETRY_AFTER_S: u64 = 15;
pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

pub struct AppState {
    pub pool: Arc<NativePool>,
    pub up: Upstream,
    pub breaker: EndpointBreaker,
    pub emb: Mutex<EmbeddingCache>,
    pub config_dir: PathBuf,
    pub port: u16,
    pub active_model: Mutex<String>,
    pub routing: Mutex<Routing>,
    pub running: AtomicBool,
    pub requests: AtomicU64,
    pub success: AtomicU64,
    pub logs: Arc<crate::logbuf::LogBuffer>,
    pub vision: Mutex<HashSet<String>>,
    pub restart_requested: AtomicBool,
    /// True when a foreground process owns this proxy and can restart it.
    pub owner_present: AtomicBool,
}

impl AppState {
    pub fn log(&self, line: &str) {
        self.logs.push(line);
    }

    pub fn default_model(&self) -> String {
        let active = self
            .active_model
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if !active.is_empty() {
            return active;
        }
        crate::config::first_preset(&self.config_dir).unwrap_or_default()
    }
}

/// Releases the key's in-flight claim when the response body is done or dropped.
pub struct Claim {
    pool: Arc<NativePool>,
    key: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.key.is_empty() {
            self.pool.end_in_flight(&self.key);
        }
    }
}

pub struct Forwarded {
    pub opened: Opened,
    pub claim: Claim,
    pub model: String,
    /// Set when an alternative provider answered.
    pub provider: Option<String>,
}

pub struct Failure {
    pub status: u16,
    pub body: Value,
    pub retry_after: Option<u64>,
}

impl Failure {
    fn new(status: u16, msg: impl Into<String>) -> Self {
        Self {
            status,
            body: json!({"error": msg.into()}),
            retry_after: None,
        }
    }
}

pub struct Request<'a> {
    pub method: reqwest::Method,
    /// Path below the upstream base, e.g. `chat/completions`.
    pub path: &'a str,
    pub payload: Option<Value>,
    pub raw_body: Option<Bytes>,
    pub headers: &'a AxumHeaders,
    pub strict_model: bool,
}

/// Port of `_upstream_error_message` / `_failure_message`.
pub fn error_message(outcome: &Outcome, fallback: &str) -> String {
    let detail = detail_from_body(&outcome.body);
    let status = outcome.status;
    if outcome.class == Some(FailureClassTag::Deterministic) {
        return match (status, detail.is_empty()) {
            (Some(s), false) => format!("upstream rejected the request ({s}): {detail}"),
            (Some(s), true) => format!("upstream rejected the request with {s}"),
            (None, false) => format!("upstream rejected the request: {detail}"),
            (None, true) => "upstream rejected the request".to_string(),
        };
    }
    if detail.is_empty() {
        return match status {
            Some(s) if s != 0 => format!("{fallback} (last upstream status {s})"),
            _ => fallback.to_string(),
        };
    }
    match status {
        Some(s) if s != 0 => format!("upstream {s}: {detail}"),
        _ => detail,
    }
}

pub fn queue_message(model: &str) -> String {
    format!(
        "{model} is queued on NVIDIA (queue deadline reached); retry in {QUEUE_RETRY_AFTER_S} seconds"
    )
}

pub fn circuit_message(model: &str, retry_after: u64, reason: &str) -> String {
    format!("{model} is down (circuit open), {reason}; retry in {retry_after} seconds")
}

fn phase_config(st: &AppState, probe: bool) -> PhaseConfig {
    PhaseConfig {
        max_attempts: MAX_ROTATE_ATTEMPTS,
        read_timeout: st.up.first_byte,
        probe_timeout: probe.then_some(MODEL_PROBE_TIMEOUT),
        max_529_retries: 2,
        backoff_529: Duration::from_secs(2),
    }
}

/// Run one request through endpoints, rotation and (for chat) provider fallback.
pub async fn forward(st: &Arc<AppState>, req: Request<'_>) -> Result<Forwarded, Failure> {
    let model = req
        .payload
        .as_ref()
        .and_then(|p| p.get("model"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let is_chat = req.path.ends_with("chat/completions");
    let streaming_chat = is_chat
        && req
            .payload
            .as_ref()
            .and_then(|p| p.get("stream"))
            .and_then(Value::as_bool)
            == Some(true);
    let body = match (&req.raw_body, &req.payload) {
        (Some(b), _) => Some(b.clone()),
        (None, Some(p)) => Some(Bytes::from(
            serde_json::to_vec(p).map_err(|_| Failure::new(400, "invalid payload"))?,
        )),
        _ => None,
    };

    let candidates = st.pool.candidates(&model);
    if candidates.is_empty() {
        st.log("✗ No valid keys available");
        if is_chat {
            if let Some(f) = provider_fallback(st, &req, &model).await {
                return Ok(f);
            }
        }
        return Err(Failure::new(503, "no valid keys available"));
    }

    if !model.is_empty() && st.pool.is_model_circuit_open(&model) {
        let retry = st.pool.circuit_retry_after_s(&model);
        st.log(&format!("🔴 {model} circuit OPEN → 503"));
        if is_chat {
            if let Some(f) = provider_fallback(st, &req, &model).await {
                return Ok(f);
            }
        }
        return Err(Failure {
            status: 503,
            body: json!({"error": circuit_message(&model, retry, "no model swap is configured")}),
            retry_after: Some(retry),
        });
    }

    let total = st.pool.key_count();
    let (live, _) = st.pool.count_live();
    let saturated =
        total > 0 && (live as f64) < (1.0f64).max((total as f64 * MIN_LIVE_FRACTION).floor());
    let mut last_status: u16 = if saturated { 429 } else { 503 };
    if saturated {
        st.log(&format!(
            "⚠ pool saturated ({live}/{total} live) → skip rotation"
        ));
    }

    let eligible: HashSet<String> = candidates.iter().map(|(_, k)| k.clone()).collect();
    let forward_headers = forwarded_from(req.headers);
    let mut outcome = Outcome::default();
    let mut found: Option<(Opened, String, String)> = None; // opened, key, endpoint url

    let endpoints = st.breaker.candidates_or_all();
    for endpoint in endpoints {
        let url = format!("{endpoint}{}", req.path);
        let sender = ChatSender {
            client: &st.up.client,
            gate: &st.up.gate,
            method: req.method.clone(),
            url: url.clone(),
            body: body.clone(),
            forward: forward_headers.clone(),
            prepare_chat_stream: streaming_chat,
            idle: st.up.between_chunks,
        };
        let res = rotation_phase(
            &*st.pool,
            &sender,
            &model,
            &eligible,
            &phase_config(st, true),
            "catch-all",
        )
        .await;
        outcome = res.outcome;
        if let Some((opened, key, _idx)) = res.resp {
            st.breaker.mark_success(&url);
            found = Some((opened, key, url));
            break;
        }
        let status = outcome.status.unwrap_or(0);
        let dead = status >= 500 && status != 504;
        let transient = matches!(
            outcome.class,
            Some(FailureClassTag::Exhausted) | Some(FailureClassTag::QueueTimeout)
        );
        if dead && !transient {
            st.breaker.mark_failure(&url);
        }
        if matches!(
            outcome.class,
            Some(FailureClassTag::Deterministic) | Some(FailureClassTag::QueueTimeout)
        ) {
            break;
        }
    }

    if let Some((opened, key, _url)) = found {
        st.success.fetch_add(1, Ordering::Relaxed);
        return Ok(Forwarded {
            opened,
            claim: Claim {
                pool: st.pool.clone(),
                key,
            },
            model,
            provider: None,
        });
    }

    if let Some(s) = outcome.status.filter(|s| *s != 0) {
        last_status = s;
    }
    let exempt = matches!(
        outcome.class,
        Some(FailureClassTag::Exhausted) | Some(FailureClassTag::QueueTimeout)
    );
    if !model.is_empty() && !exempt {
        st.pool.record_model_result(
            &model,
            ov_rotation::engine::ModelResult {
                status: last_status,
                ..Default::default()
            },
        );
    }
    if outcome.class == Some(FailureClassTag::Deterministic) {
        return Err(Failure {
            status: if last_status == 0 { 400 } else { last_status },
            body: json!({"error": error_message(&outcome, "request rejected"), "last_upstream_status": last_status}),
            retry_after: None,
        });
    }
    if is_chat {
        if let Some(f) = provider_fallback(st, &req, &model).await {
            return Ok(f);
        }
    }
    if outcome.class == Some(FailureClassTag::QueueTimeout) {
        return Err(Failure {
            status: 503,
            body: json!({"error": queue_message(&model), "last_upstream_status": 503}),
            retry_after: Some(QUEUE_RETRY_AFTER_S),
        });
    }
    if st.pool.is_pool_throttled() {
        return Err(Failure {
            status: 429,
            body: json!({
                "error": "upstream rate limit applies to the whole account, not to individual keys — rotating cannot help. Retry shortly.",
                "last_upstream_status": 429
            }),
            retry_after: Some(15),
        });
    }
    let mut msg = String::from("all keys exhausted");
    if !model.is_empty() {
        msg.push_str(&format!(" for {model}"));
        if st.pool.is_model_circuit_open(&model) {
            msg.push_str(" (circuit open — will auto-failover on next request)");
        }
    }
    Err(Failure {
        status: last_status,
        body: json!({"error": error_message(&outcome, &msg), "last_upstream_status": last_status}),
        retry_after: None,
    })
}

/// Opt-in alternative providers. Skipped for strict-model requests; never used after output began.
async fn provider_fallback(
    st: &Arc<AppState>,
    req: &Request<'_>,
    model: &str,
) -> Option<Forwarded> {
    if req.strict_model {
        return None;
    }
    let payload = match req.payload.as_ref()? {
        Value::Object(m) => m.clone(),
        _ => return None,
    };
    for provider in load_provider_configs_from_env(&st.config_dir) {
        let Some(resp) = try_fallback(&st.up.client, &payload, &provider).await else {
            continue;
        };
        st.log(&format!("⇄ fallback → {}", provider.name));
        st.success.fetch_add(1, Ordering::Relaxed);
        return Some(Forwarded {
            opened: Opened {
                headers: resp.headers().clone(),
                body: OpenedBody::Raw(resp),
            },
            claim: Claim {
                pool: st.pool.clone(),
                key: String::new(),
            },
            model: model.to_string(),
            provider: Some(provider.name.clone()),
        });
    }
    None
}

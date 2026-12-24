//! The path of one upstream request through the whole stack: endpoint choice
//! (`EndpointBreaker`), key rotation (`rotation_phase`), the gate, and the opt-in
//! provider fallback. Port of the body of `proxy_handler` in `proxy_app.py`.
//!
//! The automatic model swap (`swap.rs`, port of `failover.py`) happens here, exactly where
//! `proxy_app.py:845-880` and `:960-985` do it: on an open circuit before the request and
//! on a queue deadline after the first rotation. The `model_options.json` toggle is applied
//! to the payload of a swapped request (`proxy_app.py:865`).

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
use crate::model_options;
use crate::pool::NativePool;
use crate::providers::{self, ProviderId};
use crate::routing::Routing;
use crate::swap::{self, Failover};
use crate::upstream::{ChatSender, Opened, OpenedBody, forwarded_from};

pub const MAX_ROTATE_ATTEMPTS: usize = 5;
pub const MODEL_PROBE_TIMEOUT: Duration = Duration::from_secs(90);
pub const MIN_LIVE_FRACTION: f64 = 0.05;
pub const QUEUE_RETRY_AFTER_S: u64 = 15;
pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

pub struct AppState {
    pub pool: Arc<NativePool>,
    pub up: Upstream,
    pub breaker: Arc<EndpointBreaker>,
    pub providers: Arc<crate::provider_registry::ProviderRegistry>,
    pub emb: Mutex<EmbeddingCache>,
    pub config_dir: PathBuf,
    /// Per-user data directory: the failover log lives here.
    pub data_dir: PathBuf,
    pub port: u16,
    pub active_model: Mutex<String>,
    pub routing: Mutex<Routing>,
    pub traffic: Arc<crate::traffic::TrafficStore>,
    pub running: AtomicBool,
    pub requests: AtomicU64,
    pub success: AtomicU64,
    pub logs: Arc<crate::logbuf::LogBuffer>,
    /// Mirror log lines to stderr, as systemd and the journal expect.
    pub echo_logs: bool,
    pub json_logs: bool,
    /// Models admitted by probes (`ov-probe`); empty until a cycle has run.
    pub live: Mutex<ov_probe::live::LiveCatalog>,
    /// Optional Build metadata, one shared one-hour cache (`build-catalog.json`).
    pub catalog: Arc<crate::catalog::BuildCatalog>,
    /// One tool check at a time (`/api/validate-model`).
    pub probe_lock: tokio::sync::Mutex<()>,
    /// Summarising compaction: rolling cache and background jobs.
    pub compactor: crate::compact::Compactor,
    pub restart_requested: AtomicBool,
    /// True when a foreground process owns this proxy and can restart it.
    pub owner_present: AtomicBool,
    /// Optional cap on concurrent forwarded requests; `0` means no cap.
    pub max_in_flight: usize,
    pub in_flight: Arc<AtomicU64>,
    /// Dynamic cap applied while the host one-minute load average is above the threshold.
    pub load_cap: LoadCap,
    /// Milliseconds a model may stay silent to a one-word question; see [`attempt`].
    pub silence_ms: AtomicU64,
}

pub const SILENCE_DEFAULT_MS: u64 = 20_000;

/// Off unless somebody sets a threshold: a load of 16 is a busy laptop and an idle large server.
pub const LOAD_THRESHOLD_DEFAULT: f64 = 0.0;
pub const LOAD_MAX_IN_FLIGHT_DEFAULT: usize = 3;

/// Host-load admission policy, opt-in. A busy host forwards at most three requests at a time while
/// its one-minute load is above the chosen threshold.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadCap {
    pub threshold: f64,
    pub max_in_flight: usize,
}

impl LoadCap {
    pub fn from_env() -> Self {
        Self {
            threshold: load_threshold(
                std::env::var("OPENVIDIA_LOAD_THRESHOLD").ok().as_deref(),
                LOAD_THRESHOLD_DEFAULT,
            ),
            max_in_flight: load_max_in_flight(
                std::env::var("OPENVIDIA_LOAD_MAX_IN_FLIGHT")
                    .ok()
                    .as_deref(),
            ),
        }
    }

    pub fn active(&self, load1: Option<f64>) -> bool {
        self.threshold > 0.0
            && self.max_in_flight > 0
            && load1.is_some_and(|value| value.is_finite() && value > self.threshold)
    }
}

/// `0` turns the load cap off; anything unreadable or negative keeps the default.
fn load_threshold(value: Option<&str>, default: f64) -> f64 {
    value
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(default)
}

/// The load cap is deliberately bounded at 3: the rule says "at most 3".
pub fn load_max_in_flight(value: Option<&str>) -> usize {
    value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0 && *n <= LOAD_MAX_IN_FLIGHT_DEFAULT)
        .unwrap_or(LOAD_MAX_IN_FLIGHT_DEFAULT)
}

/// Reads the one-minute load average from `/proc/loadavg`-style text.
pub fn parse_load1(text: &str) -> Option<f64> {
    text.split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
}

pub fn host_load1_from(path: &str) -> Option<f64> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| parse_load1(&text))
}

pub fn host_load1() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        host_load1_from("/proc/loadavg")
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The load cap can only tighten the configured limit, never loosen it.
/// `configured == 0` means the static cap is off, which is the shipped default.
pub fn effective_in_flight_limit(configured: usize, load1: Option<f64>, cap: &LoadCap) -> usize {
    if cap.active(load1) {
        if configured == 0 {
            cap.max_in_flight
        } else {
            configured.min(cap.max_in_flight)
        }
    } else {
        configured
    }
}

/// Admission permit for the optional in-flight cap. Dropping it, including on
/// client disconnect or task cancellation, gives the slot back.
#[derive(Debug)]
pub struct InFlightPermit {
    counter: Arc<AtomicU64>,
}

impl Drop for InFlightPermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Relaxed);
    }
}

/// `OPENVIDIA_MAX_IN_FLIGHT`: a positive integer enables the cap, anything else
/// keeps it off, so the shipped behaviour stays unbounded.
pub fn max_in_flight(value: Option<&str>) -> usize {
    value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(0)
}

pub fn try_acquire_slot(
    limit: usize,
    counter: &Arc<AtomicU64>,
) -> Result<Option<InFlightPermit>, Failure> {
    if limit == 0 {
        return Ok(None);
    }
    let current = counter.fetch_add(1, Ordering::Relaxed);
    if current >= limit as u64 {
        counter.fetch_sub(1, Ordering::Relaxed);
        return Err(Failure {
            status: 429,
            body: json!({
                "error": "proxy concurrency limit reached; retry shortly",
                "reason": "slots_full",
                "limit": limit
            }),
            retry_after: Some(5),
        });
    }
    Ok(Some(InFlightPermit {
        counter: counter.clone(),
    }))
}

pub fn try_acquire_in_flight(st: &AppState) -> Result<Option<InFlightPermit>, Failure> {
    let limit = effective_in_flight_limit(st.max_in_flight, host_load1(), &st.load_cap);
    try_acquire_slot(limit, &st.in_flight)
}

impl AppState {
    pub fn capacity_json(&self) -> Value {
        let load1 = host_load1();
        let effective = effective_in_flight_limit(self.max_in_flight, load1, &self.load_cap);
        json!({
            "load1": load1,
            "load_threshold": self.load_cap.threshold,
            "load_max_in_flight": self.load_cap.max_in_flight,
            "load_cap_active": self.load_cap.active(load1),
            "configured_max_in_flight": self.max_in_flight,
            "effective_max_in_flight": effective,
            "in_flight": self.in_flight.load(Ordering::Relaxed),
        })
    }
}

impl AppState {
    pub fn log(&self, line: &str) {
        crate::logbuf::emit(&self.logs, line, self.echo_logs, self.json_logs);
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

impl Claim {
    /// The pool that owns the claimed key, so stream errors score the provider
    /// that actually served the request.
    pub fn pool(&self) -> &Arc<NativePool> {
        &self.pool
    }
}

pub struct Forwarded {
    pub opened: Opened,
    pub claim: Claim,
    pub model: String,
    /// Set when an alternative provider answered.
    pub provider: Option<String>,
    /// Set when the proxy answered with another model than the one requested.
    pub swap: Option<Failover>,
    /// Slot in the optional concurrency cap; held until the reply is done.
    pub permit: Option<InFlightPermit>,
}

#[derive(Debug)]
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

const ACCOUNT_THROTTLED: &str = "account_throttled";

/// Name the refusal when no key was tried. An untouched outcome means every key was resting; a
/// network fault leaves its message in the body and is not one of ours.
fn with_reason(mut body: Value, outcome: &Outcome) -> Value {
    let reason = if outcome.body == "account-wide rate limit" {
        Some(ACCOUNT_THROTTLED)
    } else if outcome.status.is_none() && outcome.body.is_empty() && outcome.class.is_none() {
        Some("keys_resting")
    } else {
        None
    };
    if let (Some(reason), Some(object)) = (reason, body.as_object_mut()) {
        object.insert("reason".into(), json!(reason));
    }
    body
}

pub struct Request<'a> {
    pub method: reqwest::Method,
    /// Path below the upstream base, e.g. `chat/completions`.
    pub path: &'a str,
    pub payload: Option<Value>,
    pub raw_body: Option<Bytes>,
    pub headers: &'a AxumHeaders,
    pub strict_model: bool,
    /// Models of the same route, best first, for when the chosen one does not answer.
    pub alternatives: Vec<String>,
    /// The route may try the opt-in provider fallback before any output. The
    /// protocol shims set it for non-streaming requests; a streaming shim
    /// already wrote protocol events, so it must not replay.
    pub provider_fallback: bool,
    /// Who is asking, already as a log label. The lines of rotation carry it:
    /// a cancellation without a name is unattributable days later.
    pub caller: Option<String>,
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

fn phase_config(model: &str, probe: bool) -> PhaseConfig {
    let profile = crate::model_profiles::get(Some(model));
    PhaseConfig {
        max_attempts: MAX_ROTATE_ATTEMPTS,
        read_timeout: profile.read_timeout,
        probe_timeout: probe.then_some(MODEL_PROBE_TIMEOUT),
        max_529_retries: profile.max_529_retries,
        backoff_529: profile.backoff_529,
    }
}

/// The probe deadline exists to detect a dead model quickly, not to cut a model that
/// already answered. A model with a clean recent record uses its own profile timeout
/// (13 Dec: kimi was cut at 90 s on every first attempt, while its profile allows 180 s).
///
/// Without streaming the first byte is the whole answer, so a long one looks like silence: it gets
/// all the time of a question, and [`attempt`] finds the model that is really silent.
fn phase_config_for(pool: &NativePool, model: &str, probe: bool, streaming: bool) -> PhaseConfig {
    let mut cfg = phase_config(model, probe);
    if cfg.probe_timeout.is_some() && pool.answered_recently(model) {
        cfg.probe_timeout = None;
    }
    if !streaming {
        cfg.read_timeout = cfg.read_timeout.max(QUESTION_TIME);
        cfg.probe_timeout = cfg.probe_timeout.map(|_| cfg.read_timeout);
    }
    cfg
}

/// One question gets this long in all, whatever number of models it takes: many clients leave at
/// 180 s, and an error they can read is better than a closed connection.
const QUESTION_TIME: Duration = Duration::from_secs(170);
/// Kept for the next model while there is one.
const NEXT_MODEL_TIME: Duration = Duration::from_secs(45);
/// Below this a model has no fair chance to answer.
const SHORTEST_TRY: Duration = Duration::from_secs(15);

/// What a failed attempt says about its model, when another model may still answer.
struct Unanswered {
    reason: &'static str,
    /// How long to leave the model aside; `None` when it was only busy.
    rest: Option<Duration>,
}

fn unanswered(outcome: &Outcome) -> Option<Unanswered> {
    let (reason, rest) = match (&outcome.class, outcome.status) {
        (Some(FailureClassTag::NotServed), _) => ("not-served", Some(crate::pool::REST_NOT_SERVED)),
        (Some(FailureClassTag::Exhausted | FailureClassTag::QueueTimeout), _) => ("busy", None),
        (Some(_), _) => return None,
        (None, Some(504)) => ("slow", Some(crate::pool::REST_SLOW)),
        (None, Some(529)) => ("busy", None),
        // The provider retired it, and says so.
        (None, Some(410)) => ("not-served", Some(crate::pool::REST_NOT_SERVED)),
        (None, Some(500 | 502)) => ("failed", None),
        _ => return None,
    };
    Some(Unanswered { reason, rest })
}

/// Time for one attempt: the profile of the model, inside what is left of the question.
fn limited(mut cfg: PhaseConfig, limit: Option<Duration>) -> PhaseConfig {
    if let Some(limit) = limit {
        cfg.read_timeout = cfg.read_timeout.min(limit);
        cfg.probe_timeout = cfg.probe_timeout.map(|probe| probe.min(limit));
    }
    cfg
}

/// Run one catch-all request through endpoints, rotation and provider fallback.
pub async fn forward(st: &Arc<AppState>, req: Request<'_>) -> Result<Forwarded, Failure> {
    forward_inner(st, req, true).await
}

/// Responses and Messages use the model profile from their first attempt.
pub async fn forward_protocol(st: &Arc<AppState>, req: Request<'_>) -> Result<Forwarded, Failure> {
    forward_inner(st, req, false).await
}

async fn forward_inner(
    st: &Arc<AppState>,
    mut req: Request<'_>,
    initial_probe: bool,
) -> Result<Forwarded, Failure> {
    let mut permit = try_acquire_in_flight(st)?;
    let started = std::time::Instant::now();
    let mut swap: Option<Failover> = None;
    let requested = req
        .payload
        .as_ref()
        .and_then(|p| p.get("model"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if providers::parse_prefixed(&requested).is_some() {
        return forward_explicit(st, req, initial_probe, permit.take(), requested).await;
    }
    let mut model = requested;
    let is_chat = req.path.ends_with("chat/completions");
    let streaming_chat = is_chat
        && req
            .payload
            .as_ref()
            .and_then(|p| p.get("stream"))
            .and_then(Value::as_bool)
            == Some(true);
    // `_rotation_phase` normalizes every JSON payload with the profile of the model
    // the client named, then re-serializes it (`responses_shim.py:259-267`). The
    // handler's own payload stays untouched, as in Python: provider fallback and
    // dashboard switches read it later.
    let profile = crate::model_profiles::get(Some(&model));
    let mut body = match (&req.raw_body, &req.payload) {
        (_, Some(p)) if p.is_object() => {
            let mut normalized = p.clone();
            crate::model_profiles::normalize_payload(&profile, &mut normalized);
            Some(Bytes::from(
                serde_json::to_vec(&normalized)
                    .map_err(|_| Failure::new(400, "invalid payload"))?,
            ))
        }
        (Some(raw), _) => Some(raw.clone()),
        _ => None,
    };

    let mut candidates = st.pool.candidates(&model);
    if candidates.is_empty() {
        st.log("✗ No valid keys available");
        if req.provider_fallback
            && let Some(mut f) = provider_fallback(st, &req, &model).await
        {
            f.permit = permit.take();
            return Ok(f);
        }
        return Err(Failure::new(503, "no valid keys available"));
    }

    let circuit_open = !model.is_empty() && st.pool.is_model_circuit_open(&model);
    if circuit_open || (st.pool.is_resting(&model) && req.alternatives.is_empty()) {
        let state = if circuit_open {
            "circuit OPEN"
        } else {
            "resting"
        };
        let retry = st.pool.circuit_retry_after_s(&model);
        let mut refused = "";
        let opts = model_options::load(&st.config_dir);
        if !swap::fallback_allowed(&opts, &model, strict_header(&req)) {
            if circuit_open {
                st.log(&format!("🔴 {model} circuit OPEN, fallback=off → 503"));
                refused = "fallback disabled";
            }
        } else {
            let pool = st.pool.clone();
            let target = swap::pick_fallback(
                &st.config_dir,
                &|m| pool.is_model_circuit_open(m) || pool.is_resting(m),
                &model,
            );
            match target {
                Some(t) if req.payload.as_ref().is_some_and(Value::is_object) => {
                    st.log(&format!("🔴 {model} {state} → failover to {t}"));
                    swap = Some(Failover {
                        requested: model.clone(),
                        served: t.clone(),
                        reason: if circuit_open { "circuit" } else { "resting" },
                    });
                    body = switch_model(st, &mut req, &t);
                    model = t;
                    candidates = st.pool.candidates(&model);
                }
                // Nobody can take its place: a resting model is asked again.
                _ if !circuit_open => {}
                _ => {
                    st.log(&format!("🔴 {model} circuit OPEN, no allowed fallback"));
                    refused = "no equal-or-stronger fallback available";
                }
            }
        }
        if !refused.is_empty() {
            if req.provider_fallback
                && let Some(mut f) = provider_fallback(st, &req, &model).await
            {
                f.permit = permit.take();
                return Ok(f);
            }
            return Err(Failure {
                status: 503,
                body: json!({"error": circuit_message(&model, retry, refused)}),
                retry_after: Some(retry),
            });
        }
    }

    let (live, total) = st.pool.count_live();
    let saturated =
        total > 0 && (live as f64) < (1.0f64).max((total as f64 * MIN_LIVE_FRACTION).floor());
    let mut last_status: u16 = if saturated { 429 } else { 503 };
    if saturated {
        st.log(&format!(
            "⚠ pool saturated ({live}/{total} live) → skip rotation"
        ));
    }

    let mut eligible: HashSet<String> = candidates.iter().map(|(_, k)| k.clone()).collect();
    let forward_headers = forwarded_from(req.headers);
    let mut outcome = Outcome::default();
    let mut found: Option<(Opened, String, String)> = None; // opened, key, endpoint url

    let first_limit =
        (!req.alternatives.is_empty()).then_some(QUESTION_TIME.saturating_sub(NEXT_MODEL_TIME));
    let endpoints = st.breaker.candidates_or_all();
    let mut last_url = String::new();
    for endpoint in endpoints {
        let url = format!("{endpoint}{}", req.path);
        last_url = url.clone();
        let mut res = attempt(
            st,
            &st.pool,
            &req,
            &url,
            &model,
            &eligible,
            body.clone(),
            &forward_headers,
            streaming_chat,
            initial_probe,
            first_limit,
        )
        .await;
        if res.outcome.class == Some(FailureClassTag::QueueTimeout) && is_chat {
            // `proxy_app.py:960-985`: a queue deadline swaps the model once, when allowed.
            let opts = model_options::load(&st.config_dir);
            let target = if swap::fallback_allowed(&opts, &model, strict_header(&req)) {
                let pool = st.pool.clone();
                swap::pick_fallback(
                    &st.config_dir,
                    &|m| pool.is_model_circuit_open(m) || pool.is_resting(m),
                    &model,
                )
            } else {
                None
            };
            if let Some(t) = target {
                let fresh = st.pool.candidates(&t);
                if !fresh.is_empty() && req.payload.as_ref().is_some_and(Value::is_object) {
                    st.log(&format!("⇄ {model} queue deadline → {t}"));
                    swap = Some(Failover {
                        requested: model.clone(),
                        served: t.clone(),
                        reason: "queue",
                    });
                    body = switch_model(st, &mut req, &t);
                    model = t;
                    eligible = fresh.iter().map(|(_, k)| k.clone()).collect();
                    res = attempt(
                        st,
                        &st.pool,
                        &req,
                        &url,
                        &model,
                        &eligible,
                        body.clone(),
                        &forward_headers,
                        streaming_chat,
                        initial_probe,
                        first_limit,
                    )
                    .await;
                }
            }
        }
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
        if is_chat && let Some(sw) = &swap {
            swap::record(&st.data_dir, sw);
        }
        return Ok(Forwarded {
            opened,
            claim: Claim {
                pool: st.pool.clone(),
                key,
            },
            model,
            provider: None,
            swap,
            permit,
        });
    }

    if let Some(s) = outcome.status.filter(|s| *s != 0) {
        last_status = s;
    }
    let exempt = matches!(
        outcome.class,
        Some(FailureClassTag::Exhausted) | Some(FailureClassTag::QueueTimeout)
    );
    if !exempt {
        record_final_model_failure(&st.pool, &model, &outcome);
    }
    if outcome.class == Some(FailureClassTag::Deterministic) {
        // The rejection states the real window ("maximum context length is N"): keep it.
        crate::compact::note_context_limit(&st.config_dir, &model, &outcome.body);
        return Err(Failure {
            status: if last_status == 0 { 400 } else { last_status },
            body: json!({"error": error_message(&outcome, "request rejected"), "last_upstream_status": last_status}),
            retry_after: None,
        });
    }
    // The request is valid, only this model did not answer: go on with the next one of the
    // route, or with the configured fallback. Nothing was written to the client yet, so a
    // stream can move too (13 Dec: 15.9k 404 in one hour while the configured target was healthy).
    let mut next = std::mem::take(&mut req.alternatives).into_iter();
    let mut asked = vec![model.clone()];
    let origin = swap.as_ref().map_or(&model, |s| &s.requested).clone();
    while is_chat && let Some(why) = unanswered(&outcome) {
        if let Some(rest) = why.rest {
            let rest = st.pool.rest_model(&model, rest);
            st.log(&format!(
                "💤 {model} {} → resting {} s",
                why.reason,
                rest.as_secs()
            ));
        }
        if req.strict_model || !req.payload.as_ref().is_some_and(Value::is_object) {
            break;
        }
        let routed = next.find(|m| !asked.contains(m) && !st.pool.is_model_circuit_open(m));
        let target = routed.or_else(|| {
            let opts = model_options::load(&st.config_dir);
            let pool = st.pool.clone();
            // Without a route only a model that is absent or silent is replaced, as set by the user.
            (why.rest.is_some() && swap::fallback_allowed(&opts, &model, strict_header(&req)))
                .then(|| {
                    swap::pick_fallback(
                        &st.config_dir,
                        &|m| {
                            pool.is_model_circuit_open(m)
                                || pool.is_resting(m)
                                || asked.iter().any(|a| a == m)
                        },
                        &model,
                    )
                })
                .flatten()
        });
        let left = QUESTION_TIME.saturating_sub(started.elapsed());
        let Some(target) = target.filter(|_| left >= SHORTEST_TRY) else {
            break;
        };
        let fresh = st.pool.candidates(&target);
        if fresh.is_empty() {
            break;
        }
        st.log(&format!("⇄ {model} {} → failover to {target}", why.reason));
        let sw = Failover {
            requested: origin.clone(),
            served: target.clone(),
            reason: why.reason,
        };
        body = switch_model(st, &mut req, &target);
        model = target;
        asked.push(model.clone());
        eligible = fresh.iter().map(|(_, k)| k.clone()).collect();
        let limit = if next.len() > 0 && left > NEXT_MODEL_TIME + SHORTEST_TRY {
            left - NEXT_MODEL_TIME
        } else {
            left
        };
        let retried = attempt(
            st,
            &st.pool,
            &req,
            &last_url,
            &model,
            &eligible,
            body.clone(),
            &forward_headers,
            streaming_chat,
            initial_probe,
            Some(limit),
        )
        .await;
        if let Some((opened, key, _idx)) = retried.resp {
            st.breaker.mark_success(&last_url);
            st.success.fetch_add(1, Ordering::Relaxed);
            swap::record(&st.data_dir, &sw);
            return Ok(Forwarded {
                opened,
                claim: Claim {
                    pool: st.pool.clone(),
                    key,
                },
                model,
                provider: None,
                swap: Some(sw),
                permit,
            });
        }
        outcome = retried.outcome;
        if let Some(status) = outcome.status.filter(|status| *status != 0) {
            last_status = status;
        }
    }
    if req.provider_fallback
        && !streaming_chat
        && let Some(mut f) = provider_fallback(st, &req, &model).await
    {
        f.permit = permit.take();
        return Ok(f);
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
                "reason": ACCOUNT_THROTTLED,
                "last_upstream_status": 429
            }),
            retry_after: Some(15),
        });
    }
    if asked.len() > 1
        || matches!(
            unanswered(&outcome),
            Some(Unanswered { reason: "slow", .. })
        )
    {
        return Err(Failure {
            status: last_status,
            body: with_reason(
                json!({
                    "error": format!(
                        "no answer from {} ({}). Choose another model in the dashboard, or allow a fallback there.",
                        asked.join(", "),
                        error_message(&outcome, "no first byte")
                    ),
                    "last_upstream_status": last_status
                }),
                &outcome,
            ),
            retry_after: None,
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
        body: with_reason(
            json!({"error": error_message(&outcome, &msg), "last_upstream_status": last_status}),
            &outcome,
        ),
        retry_after: None,
    })
}

/// Explicit `on-<provider>/<model>` requests: strip the prefix only in the
/// upstream payload, use that provider's pool and breaker, never swap to a
/// different model silently. Cross-provider failover only follows the explicit
/// `provider-failover.json` map and never runs for strict requests.
async fn forward_explicit(
    st: &Arc<AppState>,
    req: Request<'_>,
    initial_probe: bool,
    permit: Option<InFlightPermit>,
    requested_model: String,
) -> Result<Forwarded, Failure> {
    let is_chat = req.path.ends_with("chat/completions");
    let streaming_chat = is_chat
        && req
            .payload
            .as_ref()
            .and_then(|p| p.get("stream"))
            .and_then(Value::as_bool)
            == Some(true);
    let forward_headers = forwarded_from(req.headers);
    let mut targets = vec![requested_model.clone()];
    if req.provider_fallback && !req.strict_model {
        let map = providers::load_failover_map(&st.config_dir);
        if let Some(extra) = map.get(&requested_model) {
            for target in extra {
                if !targets.contains(target) {
                    targets.push(target.clone());
                }
            }
        }
    }
    let mut last_status: u16 = 503;
    let mut last_target = requested_model.clone();
    let mut last_outcome = Outcome::default();
    let mut had_attempt = false;
    let mut previous_reason = "unavailable";
    let mut circuit_retry: Option<u64> = None;
    for target in &targets {
        let Some((provider, upstream)) = providers::parse_prefixed(target) else {
            continue;
        };
        let Some(runtime) = st.providers.get(provider) else {
            previous_reason = "unavailable";
            continue;
        };
        last_target = target.clone();
        let pool_model = if provider == ProviderId::Nim {
            upstream.to_string()
        } else {
            target.clone()
        };
        if runtime.pool.is_model_circuit_open(&pool_model) {
            let retry = runtime.pool.circuit_retry_after_s(&pool_model);
            circuit_retry = Some(retry);
            previous_reason = "circuit";
            last_status = 503;
            st.log(&format!("🔴 {target} circuit OPEN"));
            continue;
        }
        let candidates = runtime.pool.candidates(&pool_model);
        if candidates.is_empty() {
            st.log(&format!("✗ No valid keys available for {target}"));
            previous_reason = "no-keys";
            last_status = 503;
            continue;
        }
        let eligible: HashSet<String> = candidates.iter().map(|(_, k)| k.clone()).collect();
        let body = explicit_body(st, &req, provider, upstream);
        let mut outcome = Outcome::default();
        let mut found: Option<(Opened, String)> = None;
        for endpoint in runtime.breaker.candidates_or_all() {
            let url = format!("{endpoint}{}", req.path);
            let res = attempt(
                st,
                &runtime.pool,
                &req,
                &url,
                &pool_model,
                &eligible,
                body.clone(),
                &forward_headers,
                streaming_chat,
                initial_probe,
                None,
            )
            .await;
            outcome = res.outcome;
            if let Some((opened, key, _idx)) = res.resp {
                runtime.breaker.mark_success(&url);
                found = Some((opened, key));
                break;
            }
            let status = outcome.status.unwrap_or(0);
            if status >= 500 && status != 504 {
                runtime.breaker.mark_failure(&url);
            }
            if matches!(
                outcome.class,
                Some(FailureClassTag::Deterministic) | Some(FailureClassTag::QueueTimeout)
            ) {
                break;
            }
        }
        if let Some((opened, key)) = found {
            st.success.fetch_add(1, Ordering::Relaxed);
            let swap = (target != &requested_model).then(|| Failover {
                requested: requested_model.clone(),
                served: target.clone(),
                reason: previous_reason,
            });
            if is_chat && let Some(sw) = &swap {
                swap::record(&st.data_dir, sw);
            }
            return Ok(Forwarded {
                opened,
                claim: Claim {
                    pool: runtime.pool.clone(),
                    key,
                },
                model: target.clone(),
                provider: Some(provider.id().to_string()),
                swap,
                permit,
            });
        }
        had_attempt = true;
        last_outcome = outcome;
        if let Some(s) = last_outcome.status.filter(|s| *s != 0) {
            last_status = s;
        }
        let exempt = matches!(
            last_outcome.class,
            Some(FailureClassTag::Exhausted) | Some(FailureClassTag::QueueTimeout)
        );
        if !exempt {
            record_final_model_failure(&runtime.pool, &pool_model, &last_outcome);
        }
        if last_outcome.class == Some(FailureClassTag::Deterministic) {
            crate::compact::note_context_limit(&st.config_dir, &pool_model, &last_outcome.body);
            return Err(Failure {
                status: if last_status == 0 { 400 } else { last_status },
                body: json!({
                    "error": error_message(&last_outcome, "request rejected"),
                    "last_upstream_status": last_status
                }),
                retry_after: None,
            });
        }
        previous_reason = if last_outcome.class == Some(FailureClassTag::NotServed) {
            "not-served"
        } else {
            "unavailable"
        };
    }
    if !had_attempt {
        if previous_reason == "circuit"
            && let Some(retry) = circuit_retry
        {
            return Err(Failure {
                status: 503,
                body: json!({
                    "error": circuit_message(&last_target, retry, "circuit open")
                }),
                retry_after: Some(retry),
            });
        }
        return Err(Failure::new(
            503,
            format!("no valid keys available for {last_target}"),
        ));
    }
    if last_outcome.class == Some(FailureClassTag::QueueTimeout) {
        return Err(Failure {
            status: 503,
            body: json!({
                "error": queue_message(&last_target),
                "last_upstream_status": 503
            }),
            retry_after: Some(QUEUE_RETRY_AFTER_S),
        });
    }
    let mut msg = String::from("all keys exhausted");
    msg.push_str(&format!(" for {last_target}"));
    Err(Failure {
        status: last_status,
        body: with_reason(
            json!({
                "error": error_message(&last_outcome, &msg),
                "last_upstream_status": last_status
            }),
            &last_outcome,
        ),
        retry_after: None,
    })
}

/// Outbound body for an explicit provider request: only the `model` field loses
/// its prefix (and NIM still receives its own profile normalization and model
/// options, which never touch the other providers' payloads).
fn explicit_body(
    st: &AppState,
    req: &Request<'_>,
    provider: ProviderId,
    upstream: &str,
) -> Option<Bytes> {
    let payload = req.payload.as_ref()?;
    if !payload.is_object() {
        return req.raw_body.clone();
    }
    let mut outbound = payload.clone();
    outbound["model"] = json!(upstream);
    if provider == ProviderId::Nim {
        model_options::apply(&st.config_dir, &mut outbound);
        let profile = crate::model_profiles::get(Some(upstream));
        crate::model_profiles::normalize_payload(&profile, &mut outbound);
    }
    serde_json::to_vec(&outbound).ok().map(Bytes::from)
}

fn strict_header(req: &Request<'_>) -> Option<&'static str> {
    req.strict_model.then_some("1")
}

/// The single model failure for a whole phase. A 504 is our own read timeout,
/// so it counts as `too_slow`; the engine leaves this registration to us.
/// A request rejection (400/404/...) and an attempt that never reached the
/// provider say nothing about the model, so they never score it.
fn record_final_model_failure(pool: &NativePool, model: &str, outcome: &Outcome) {
    if model.is_empty() {
        return;
    }
    let Some(status) = outcome.status else {
        return;
    };
    if ov_rotation::taxonomy::classify(status, Some(outcome.body.as_bytes())).is_deterministic() {
        return;
    }
    pool.record_model_result(
        model,
        ov_rotation::engine::ModelResult {
            status,
            too_slow: status == 504,
            ..Default::default()
        },
    );
}

/// Point the request at `target`, re-apply the thinking options for that model
/// (`config.apply_model_options`, `proxy_app.py:865`) and return the new body.
fn switch_model(st: &AppState, req: &mut Request<'_>, target: &str) -> Option<Bytes> {
    let payload = req.payload.as_mut()?;
    payload["model"] = json!(target);
    model_options::apply(&st.config_dir, payload);
    req.raw_body = None;
    // The next rotation call normalizes with the new model's profile; the stored
    // payload stays as the handler wrote it, as in Python.
    let mut outbound = payload.clone();
    crate::model_profiles::normalize_payload(
        &crate::model_profiles::get(Some(target)),
        &mut outbound,
    );
    serde_json::to_vec(&outbound).ok().map(Bytes::from)
}

/// One model gets the question. Without streaming, a model at work and a dead one look the same until the
/// whole answer is there. So a model that has not answered lately and is still quiet after a moment is asked for one word as a stream: a working model starts within seconds
/// (24 Dec: under 2 s, while the dead ones gave nothing in 50). Silence to that too, and the question goes on or ends with an error.
#[allow(clippy::too_many_arguments)]
async fn attempt(
    st: &Arc<AppState>,
    pool: &Arc<NativePool>,
    req: &Request<'_>,
    url: &str,
    model: &str,
    eligible: &HashSet<String>,
    body: Option<Bytes>,
    forward_headers: &reqwest::header::HeaderMap,
    streaming_chat: bool,
    initial_probe: bool,
    limit: Option<Duration>,
) -> ov_rotation::engine::PhaseResult<Opened> {
    // The name the provider knows, which can differ from the one the pool counts by.
    let asked = body
        .as_deref()
        .and_then(|body| serde_json::from_slice::<Value>(body).ok())
        .and_then(|body| body.get("model")?.as_str().map(str::to_string));
    let answer = rotate_once(
        st,
        pool,
        req,
        url,
        model,
        eligible,
        body,
        forward_headers,
        streaming_chat,
        initial_probe,
        limit,
    );
    let asked = asked.filter(|_| req.path == "chat/completions" && !streaming_chat);
    let Some(asked) = asked.filter(|_| !pool.answered_recently(model)) else {
        return answer.await;
    };
    let silence = Duration::from_millis(st.silence_ms.load(Ordering::Relaxed));
    let word = async {
        tokio::time::sleep(silence / 4).await;
        let mut word = json!({
            "model": asked,
            "messages": [{"role": "user", "content": "Say ok."}],
            "max_tokens": 8,
            "stream": true
        });
        let profile = crate::model_profiles::get(Some(model));
        crate::model_profiles::normalize_payload(&profile, &mut word);
        let word = Some(Bytes::from(word.to_string()));
        let heard = rotate_once(
            st,
            pool,
            req,
            url,
            model,
            eligible,
            word,
            forward_headers,
            true,
            false,
            Some(silence),
        )
        .await;
        if let Some((_, key, _)) = &heard.resp {
            drop(Claim {
                pool: pool.clone(),
                key: key.clone(),
            });
        }
        heard
    };
    tokio::pin!(answer);
    let heard = tokio::select! {
        answered = &mut answer => return answered,
        heard = word => heard,
    };
    if heard.resp.is_none() && unanswered(&heard.outcome).is_some_and(|why| why.reason == "slow") {
        st.log(&format!("🔇 {model} is silent to one word too"));
        return heard;
    }
    answer.await
}

#[allow(clippy::too_many_arguments)]
async fn rotate_once(
    st: &Arc<AppState>,
    pool: &Arc<NativePool>,
    req: &Request<'_>,
    url: &str,
    model: &str,
    eligible: &HashSet<String>,
    body: Option<Bytes>,
    forward_headers: &reqwest::header::HeaderMap,
    streaming_chat: bool,
    initial_probe: bool,
    limit: Option<Duration>,
) -> ov_rotation::engine::PhaseResult<Opened> {
    let sender = ChatSender {
        client: &st.up.client,
        gate: &st.up.gate,
        method: req.method.clone(),
        url: url.to_string(),
        body,
        forward: forward_headers.clone(),
        prepare_chat_stream: streaming_chat,
        idle: st.up.between_chunks,
    };
    let log_tag = if req.path == "models" {
        "models"
    } else {
        "catch-all"
    };
    rotation_phase(
        &**pool,
        &sender,
        model,
        eligible,
        &limited(
            phase_config_for(
                pool,
                model,
                initial_probe,
                streaming_chat || req.path != "chat/completions",
            ),
            limit,
        ),
        log_tag,
        req.caller.as_deref().unwrap_or_default(),
    )
    .await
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
            swap: None,
            permit: None,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_model_rests_and_a_wrong_request_stays_where_it_is() {
        let outcome = |status, class| Outcome {
            status: Some(status),
            body: String::new(),
            class,
        };
        let slow = unanswered(&outcome(504, None)).unwrap();
        assert_eq!(
            (slow.reason, slow.rest),
            ("slow", Some(crate::pool::REST_SLOW))
        );
        assert!(unanswered(&outcome(529, None)).unwrap().rest.is_none());
        assert!(unanswered(&outcome(400, Some(FailureClassTag::Deterministic))).is_none());
        assert!(unanswered(&outcome(429, None)).is_none());
        // 170 s for the question, 45 of them kept for the model after this one.
        let first = QUESTION_TIME - NEXT_MODEL_TIME;
        let cfg = limited(phase_config("moonshotai/kimi-k3.1-pro", false), Some(first));
        assert_eq!(cfg.read_timeout, Duration::from_secs(125));
    }

    #[test]
    fn load_cap_never_loosens_the_static_limit() {
        let cap = LoadCap {
            threshold: 16.0,
            max_in_flight: 3,
        };
        assert_eq!(effective_in_flight_limit(0, None, &cap), 0);
        assert_eq!(effective_in_flight_limit(0, Some(16.0), &cap), 0);
        assert_eq!(effective_in_flight_limit(0, Some(16.1), &cap), 3);
        assert_eq!(effective_in_flight_limit(2, Some(18.0), &cap), 2);
        assert_eq!(effective_in_flight_limit(5, Some(18.0), &cap), 3);
        assert_eq!(effective_in_flight_limit(5, Some(4.0), &cap), 5);
        assert_eq!(
            effective_in_flight_limit(
                5,
                Some(18.0),
                &LoadCap {
                    threshold: 16.0,
                    max_in_flight: 0
                }
            ),
            5
        );
        let disabled = LoadCap {
            threshold: 0.0,
            max_in_flight: 3,
        };
        assert!(!disabled.active(Some(99.0)));
        assert_eq!(parse_load1("18.42 12.00 8.10 1/900 12345\n"), Some(18.42));
        assert_eq!(parse_load1("nope 12.00"), None);
        assert_eq!(parse_load1("-1 2 3"), None);
    }

    #[test]
    fn the_load_cap_is_off_until_a_threshold_is_set() {
        let limit = |value| {
            let cap = LoadCap {
                threshold: load_threshold(value, LOAD_THRESHOLD_DEFAULT),
                max_in_flight: LOAD_MAX_IN_FLIGHT_DEFAULT,
            };
            effective_in_flight_limit(0, Some(40.0), &cap)
        };
        for off in [None, Some("0"), Some("-1"), Some("x")] {
            assert_eq!(limit(off), 0, "{off:?}");
        }
        assert_eq!(limit(Some("16")), 3);
    }

    #[test]
    fn load_cap_env_defaults_and_bounds() {
        let cap = LoadCap {
            threshold: load_threshold(Some("16"), 16.0),
            max_in_flight: load_max_in_flight(Some("3")),
        };
        assert_eq!(cap.threshold, 16.0);
        assert_eq!(cap.max_in_flight, 3);
        assert_eq!(load_threshold(Some("0"), 16.0), 0.0);
        assert_eq!(load_threshold(Some("x"), 16.0), 16.0);
        assert_eq!(load_max_in_flight(None), 3);
        assert_eq!(load_max_in_flight(Some("0")), 3);
        assert_eq!(load_max_in_flight(Some("9")), 3);
        assert_eq!(load_max_in_flight(Some("2")), 2);
    }

    #[test]
    fn an_in_flight_cap_is_opt_in_and_releases_on_drop() {
        assert_eq!(max_in_flight(None), 0);
        for bad in [Some("0"), Some("-2"), Some("x")] {
            assert_eq!(max_in_flight(bad), 0, "{bad:?}");
        }
        assert_eq!(max_in_flight(Some("3")), 3);

        let counter = Arc::new(AtomicU64::new(0));
        let first = try_acquire_slot(2, &counter).unwrap();
        let second = try_acquire_slot(2, &counter).unwrap();
        assert!(first.is_some() && second.is_some());
        let denied = try_acquire_slot(2, &counter).expect_err("third must be refused");
        assert_eq!(denied.status, 429);
        assert_eq!(denied.retry_after, Some(5));
        assert_eq!(denied.body["reason"], json!("slots_full"));
        drop(first);
        let reused = try_acquire_slot(2, &counter).unwrap();
        assert!(reused.is_some());
        assert_eq!(counter.load(Ordering::Relaxed), 2);
        drop(second);
        drop(reused);
        assert_eq!(counter.load(Ordering::Relaxed), 0);
        assert!(try_acquire_slot(0, &counter).unwrap().is_none());
    }

    #[test]
    fn only_a_refusal_of_ours_gets_a_reason() {
        let named =
            |outcome: Outcome| with_reason(json!({"error": "x"}), &outcome)["reason"].clone();
        assert_eq!(named(Outcome::default()), json!("keys_resting"));
        let said = |status, body: &str| Outcome {
            status,
            body: body.into(),
            class: None,
        };
        assert_eq!(
            named(said(Some(429), "account-wide rate limit")),
            json!("account_throttled")
        );
        assert_eq!(named(said(Some(429), "slow down")), Value::Null);
        assert_eq!(named(said(None, "connection refused")), Value::Null);
    }

    #[test]
    fn catch_all_uses_the_initial_probe_timeout() {
        for model in ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash"] {
            let cfg = phase_config(model, true);
            assert_eq!(cfg.probe_timeout, Some(MODEL_PROBE_TIMEOUT));
            assert_eq!(
                cfg.read_timeout,
                crate::model_profiles::get(Some(model)).read_timeout
            );
        }
    }

    #[test]
    fn responses_and_messages_use_the_profile_from_the_first_attempt() {
        for (model, seconds) in [
            ("moonshotai/kimi-k3.1-pro", 180),
            ("minimaxai/minimax-m3.1-flash", 60),
            ("z-ai/glm-5.3-flash", 120),
        ] {
            let cfg = phase_config(model, false);
            assert_eq!(cfg.probe_timeout, None);
            assert_eq!(cfg.read_timeout, Duration::from_secs(seconds));
        }
    }

    #[test]
    fn a_read_timeout_is_registered_once_as_too_slow() {
        let pool = crate::pool::NativePool::new(vec!["k0".into()], Box::new(|_| {}));
        let outcome = Outcome {
            status: Some(504),
            body: String::new(),
            class: None,
        };
        record_final_model_failure(&pool, "vendor/m", &outcome);
        let health = pool.model_health();
        let (_, h) = &health[0];
        assert_eq!(h["consecutive_failures"], json!(1));
        assert_eq!(h["too_slow"], json!(1));
        assert_eq!(h["gateway_timeouts"], json!(0));
    }

    #[test]
    fn a_rejected_request_never_scores_the_model() {
        let pool = crate::pool::NativePool::new(vec!["k0".into()], Box::new(|_| {}));
        let rejected = Outcome {
            status: Some(400),
            body: r#"{"message":"maximum context length exceeded"}"#.into(),
            class: Some(FailureClassTag::Deterministic),
        };
        record_final_model_failure(&pool, "vendor/m", &rejected);
        assert!(pool.model_health().is_empty());

        let overloaded = Outcome {
            status: Some(503),
            body: r#"{"message":"Service temporarily overloaded"}"#.into(),
            class: None,
        };
        record_final_model_failure(&pool, "vendor/m", &overloaded);
        assert_eq!(pool.model_health()[0].1["consecutive_failures"], json!(1));
    }

    /// A model that already answered keeps its profile timeout: the 90 s probe deadline
    /// exists to find a dead model, not to cut a working one (kimi lost 20 calls to it).
    #[test]
    fn a_model_that_answered_keeps_its_profile_timeout() {
        let pool = crate::pool::NativePool::new(vec!["k0".into()], Box::new(|_| {}));
        let unknown = phase_config_for(&pool, "moonshotai/kimi-k3.1-pro", true, true);
        assert_eq!(unknown.probe_timeout, Some(MODEL_PROBE_TIMEOUT));
        pool.record_model_result(
            "moonshotai/kimi-k3.1-pro",
            ov_rotation::engine::ModelResult {
                ok: true,
                ttft: Some(1.0),
                ..Default::default()
            },
        );
        let known = phase_config_for(&pool, "moonshotai/kimi-k3.1-pro", true, true);
        assert_eq!(known.probe_timeout, None);
        assert_eq!(known.read_timeout, Duration::from_secs(180));
    }

    /// The strong model was cut at 90 s on every first answer without streaming.
    #[test]
    fn a_whole_answer_gets_the_time_of_the_question() {
        let pool = crate::pool::NativePool::new(vec!["k0".into()], Box::new(|_| {}));
        let strong = "nvidia/nemotron-3-ultra-550b-a55b";
        let first =
            |model, streaming| phase_config_for(&pool, model, true, streaming).probe_timeout;
        assert_eq!(first(strong, false), Some(Duration::from_secs(170)));
        assert_eq!(first(strong, true), Some(MODEL_PROBE_TIMEOUT));
        assert_eq!(first("vendor/m", false), Some(QUESTION_TIME));
    }

    /// A failure puts the short probe deadline back: the model has to prove itself again.
    #[test]
    fn a_model_that_just_failed_probes_again() {
        let pool = crate::pool::NativePool::new(vec!["k0".into()], Box::new(|_| {}));
        pool.record_model_result(
            "vendor/m",
            ov_rotation::engine::ModelResult {
                ok: true,
                ttft: Some(1.0),
                ..Default::default()
            },
        );
        pool.record_model_result(
            "vendor/m",
            ov_rotation::engine::ModelResult {
                status: 503,
                ..Default::default()
            },
        );
        assert_eq!(
            phase_config_for(&pool, "vendor/m", true, true).probe_timeout,
            Some(MODEL_PROBE_TIMEOUT)
        );
    }

    /// Protocol shims never had a probe deadline, and still do not get one.
    #[test]
    fn protocol_shims_never_probe() {
        let pool = crate::pool::NativePool::new(vec!["k0".into()], Box::new(|_| {}));
        for model in ["moonshotai/kimi-k3.1-pro", "vendor/m"] {
            assert_eq!(
                phase_config_for(&pool, model, false, true).probe_timeout,
                None,
                "{model}"
            );
        }
    }
}

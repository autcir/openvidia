//! `/v1/messages` (Claude Code) and `/v1/responses` (Codex): request translation to
//! chat/completions, the same `forward` path as every other request, and response
//! translation back. Port of the entry points of `anthropic_shim.py` and
//! `responses_shim.py`.
//!
//! Streams are produced by a task that writes to a bounded channel: a client that
//! leaves closes the channel, the task stops, and the key claim is released.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use bytes::Bytes;
use futures_util::stream;
use ov_protocol::anthropic as anth;
use ov_protocol::responses as resp;
use ov_protocol::sse::{FrameSplitter, keepalive_until};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::forward::{AppState, Failure, Forwarded, MAX_BODY_BYTES, Request};
use crate::proxy::json_response;
use crate::upstream::OpenedBody;

static COUNTER: AtomicU64 = AtomicU64::new(1);

/// `prefix` + 24 hex characters, unique per process and unpredictable enough for ids.
pub fn new_id(prefix: &str) -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mix = |mut x: u64| {
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    };
    format!(
        "{prefix}{:016x}{:08x}",
        mix(t ^ n.rotate_left(17)),
        mix(n) as u32
    )
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn is_strict(h: &HeaderMap) -> bool {
    h.get("x-openvidia-strict-model")
        .and_then(|v| v.to_str().ok())
        == Some("1")
}

fn message_of(f: &Failure) -> String {
    f.body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("request failed")
        .to_string()
}

fn with_retry(mut r: Response, f: &Failure) -> Response {
    if let Some(s) = f.retry_after
        && let Ok(v) = HeaderValue::from_str(&s.to_string())
    {
        r.headers_mut().insert("retry-after", v);
    }
    r
}

/// Name the alternative provider that answered, like the catch-all route does.
fn with_provider(mut r: Response, provider: Option<&str>) -> Response {
    if let Some(p) = provider
        && let Ok(v) = HeaderValue::from_str(p)
    {
        r.headers_mut().insert("x-openvidia-provider", v);
    }
    r
}

/// The model a shim request runs on, and the ones to try after it. A client that names an explicit NVIDIA model
/// (`provider/model`) gets that model; Claude Code and Codex send their own names
/// (`claude-*`, `gpt-*`, `openvidia`), which carry no provider prefix and mean "the model
/// the user selected". The Python shims always use the active selection
/// (`anthropic_shim.py:195-198`, `responses_shim.py:792-798`); this follows the explicit
/// request of the coordinator after the live comparison of 2026-12-07.
pub fn choose_model(
    st: &AppState,
    headers: &HeaderMap,
    body: &Value,
) -> Result<(String, Vec<String>), Failure> {
    if let Some(choice) = crate::route::choose(st, headers, Some(body))? {
        return Ok((choice.model, choice.then));
    }
    let requested = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if requested != "openvidia"
        && requested.contains('/')
        && ov_probe::validation::is_valid_model_id(requested)
    {
        return Ok((requested.to_string(), Vec::new()));
    }
    Ok((st.default_model(), Vec::new()))
}

fn invalid_request(status: u16) -> bool {
    matches!(status, 400 | 404 | 405 | 413 | 415 | 422)
}

/// Cached proofs from `model-proof.json`, reloaded at most once per TTL so the
/// vision check does not re-read and re-parse the file on every request.
struct CachedProofs {
    proofs: BTreeMap<String, ov_probe::proof::Proof>,
    refreshed: Instant,
}

static PROOF_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedProofs>>> = OnceLock::new();

/// Vision proofs are re-read at most this often; within the TTL the last in-memory
/// copy is served so `/v1/messages` and `/v1/responses` do not hit disk per request.
const PROOF_CACHE_TTL: Duration = Duration::from_secs(60);

/// Proofs for `config_dir`, cached in memory and reloaded after `PROOF_CACHE_TTL`.
fn cached_proofs(config_dir: &Path) -> BTreeMap<String, ov_probe::proof::Proof> {
    let cache = PROOF_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if let Some(cached) = cache.get(config_dir)
        && now.duration_since(cached.refreshed) < PROOF_CACHE_TTL
    {
        return cached.proofs.clone();
    }
    let proofs = ov_probe::driver::ProofStore::new(config_dir).load(ov_probe::clock::now() as u64);
    cache.insert(
        config_dir.to_path_buf(),
        CachedProofs {
            proofs: proofs.clone(),
            refreshed: now,
        },
    );
    proofs
}

/// A model may receive images only while `model-proof.json` holds a fresh
/// `vision=true` proof. The proof comes from the short-lived cache, so a check run
/// by the dashboard takes effect within a minute, without restarting the proxy.
fn model_has_vision(st: &AppState, model: &str) -> bool {
    cached_proofs(&st.config_dir)
        .get(model)
        .is_some_and(|proof| proof.vision == Some(true))
}

async fn read_json(f: Forwarded, mut observation: crate::traffic::Observation) -> Option<Value> {
    let bytes = match f.opened.body {
        OpenedBody::Raw(r) => match r.bytes().await {
            Ok(bytes) => bytes,
            Err(_) => {
                observation.fail(crate::traffic::Outcome::UpstreamError, Some(502));
                return None;
            }
        },
        OpenedBody::Chat { first, .. } => first.unwrap_or_default(),
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => {
            observation.on_json(&value);
            observation.complete();
            Some(value)
        }
        Err(_) => {
            observation.fail(crate::traffic::Outcome::InvalidResponse, Some(502));
            None
        }
    }
}

fn sse_response(rx: mpsc::Receiver<Bytes>, extra: &[(&str, String)]) -> Response {
    let body = Body::from_stream(stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|b| (Ok::<Bytes, std::io::Error>(b), rx))
    }));
    let mut r = Response::new(body);
    let h = r.headers_mut();
    h.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    h.insert("cache-control", HeaderValue::from_static("no-cache"));
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    for (k, v) in extra {
        if let (Ok(n), Ok(v)) = (
            axum::http::HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            h.insert(n, v);
        }
    }
    r
}

/// Feed every `data:` JSON of the upstream body to `on_data`, send what it returns.
/// `false` means the client is gone. A broken upstream just ends the pump: the
/// translators always write one terminator afterwards.
async fn pump(
    body: OpenedBody,
    tx: &mpsc::Sender<Bytes>,
    relay_comments: bool,
    mut observation: crate::traffic::Observation,
    mut on_data: impl FnMut(&Value) -> Vec<Bytes>,
) -> bool {
    let mut split = FrameSplitter::new();
    let mut batches: Vec<Bytes> = Vec::new();
    let mut handle = |split: &mut FrameSplitter,
                      bytes: &[u8],
                      out: &mut Vec<Bytes>,
                      observation: &mut crate::traffic::Observation|
     -> bool {
        let frames = match split.push(bytes) {
            Ok(frames) => frames,
            Err(_) => {
                observation.fail(crate::traffic::Outcome::InvalidResponse, Some(502));
                return true;
            }
        };
        for f in frames {
            if relay_comments && f.is_comment_only() {
                // `responses_shim.py` (stream loop): upstream `:` lines are passed through
                // as `<line>\n\n`; the Messages adapter drops them.
                for line in String::from_utf8_lossy(&f.raw).lines() {
                    if line.starts_with(':') {
                        out.push(Bytes::from(format!("{line}\n\n")));
                    }
                }
                continue;
            }
            let Some(d) = f.data else { continue };
            observation.mark_ttft();
            if d.trim() == "[DONE]" {
                observation.complete();
                return true;
            }
            match serde_json::from_str::<Value>(&d) {
                Ok(v) => {
                    observation.on_json(&v);
                    out.extend(on_data(&v));
                }
                Err(_) => observation.fail(crate::traffic::Outcome::InvalidResponse, Some(502)),
            }
        }
        false
    };
    match body {
        OpenedBody::Chat { first, mut rest } => {
            if let Some(f) = first {
                let done = handle(&mut split, &f, &mut batches, &mut observation);
                if !flush(tx, &mut batches).await {
                    return false;
                }
                if done {
                    return true;
                }
            }
            loop {
                let bytes = match rest.next().await {
                    Ok(Some(bytes)) => bytes,
                    Ok(None) => {
                        observation.finish(crate::traffic::Outcome::Incomplete);
                        return true;
                    }
                    Err(_) => {
                        observation.fail(crate::traffic::Outcome::UpstreamError, Some(502));
                        return false;
                    }
                };
                let done = handle(&mut split, &bytes, &mut batches, &mut observation);
                if !flush(tx, &mut batches).await {
                    return false;
                }
                if done {
                    return true;
                }
            }
        }
        OpenedBody::Raw(mut r) => loop {
            let bytes = match r.chunk().await {
                Ok(Some(bytes)) => bytes,
                Ok(None) => {
                    observation.finish(crate::traffic::Outcome::Incomplete);
                    return true;
                }
                Err(_) => {
                    observation.fail(crate::traffic::Outcome::UpstreamError, Some(502));
                    return false;
                }
            };
            let done = handle(&mut split, &bytes, &mut batches, &mut observation);
            if !flush(tx, &mut batches).await {
                return false;
            }
            if done {
                return true;
            }
        },
    }
}

async fn flush(tx: &mpsc::Sender<Bytes>, out: &mut Vec<Bytes>) -> bool {
    for b in out.drain(..) {
        if tx.send(b).await.is_err() {
            return false;
        }
    }
    true
}

async fn send_all(tx: &mpsc::Sender<Bytes>, events: Vec<Bytes>) -> bool {
    let mut e = events;
    flush(tx, &mut e).await
}

// ── /v1/messages ─────────────────────────────────────────────────────────

fn anthropic_error(status: u16, kind: &str, message: &str) -> Response {
    json_response(
        status,
        json!({"type": "error", "error": {"type": kind, "message": message}}),
    )
}

pub async fn messages_handler(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::Extension(peer): axum::Extension<crate::caller::Peer>,
    body: Bytes,
) -> Response {
    if !st.running.load(Ordering::Relaxed) {
        return anthropic_error(503, "api_error", "proxy stopped");
    }
    st.requests.fetch_add(1, Ordering::Relaxed);
    if body.len() > MAX_BODY_BYTES {
        return anthropic_error(413, "invalid_request_error", "payload too large");
    }
    let Ok(parsed) = serde_json::from_slice::<Value>(&body) else {
        return anthropic_error(400, "invalid_request_error", "invalid JSON");
    };
    // The client's model (alias or explicit), before routing picks the served one.
    let requested_model = parsed
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (model, alternatives) = match choose_model(&st, &headers, &parsed) {
        Ok(choice) => choice,
        Err(f) => {
            return with_retry(anthropic_error(f.status, "api_error", &message_of(&f)), &f);
        }
    };
    if model.is_empty() {
        return anthropic_error(
            400,
            "invalid_request_error",
            "no model selected — pick one in the dashboard",
        );
    }
    let n_img = parsed
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("content").and_then(Value::as_array))
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("image"))
        .count();
    let vision = model_has_vision(&st, &model);
    if n_img > 0 && !vision {
        st.log(&format!(
            "  ⚠ anthropic: {n_img} image(s) omitted (no vision proof for {model})"
        ));
    }
    let mut ids = |p: &str| new_id(p);
    let mut payload = anth::build_chat_payload(&parsed, &model, vision, &mut ids);
    if crate::providers::resolve(&model).0 == crate::providers::ProviderId::Nim {
        crate::model_options::apply(&st.config_dir, &mut payload);
        crate::compact::compact_payload(&st, &mut payload).await;
    }
    let want_stream = parsed
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let strict = is_strict(&headers);
    let caller = crate::caller::Caller::new(&headers, peer);
    let caller_label = caller.label();
    let mut observation =
        crate::traffic::Observation::new(&st.traffic, &requested_model, caller.clone());
    if want_stream {
        payload["stream"] = json!(true);
        if payload.get("stream_options").is_none() {
            payload["stream_options"] = json!({"include_usage": true});
        }
        let (tx, rx) = mpsc::channel::<Bytes>(32);
        let st2 = st.clone();
        let keepalive = crate::model_profiles::get(Some(&model)).keepalive_interval;
        tokio::spawn(async move {
            let msg_id = new_id("msg_");
            if tx
                .send(anth::StreamTranslator::start(&model, &msg_id))
                .await
                .is_err()
            {
                return;
            }
            let fut = crate::forward::forward_protocol(
                &st2,
                Request {
                    method: reqwest::Method::POST,
                    path: "chat/completions",
                    payload: Some(payload),
                    raw_body: None,
                    headers: &headers,
                    strict_model: strict,
                    alternatives,
                    provider_fallback: false,
                    caller: Some(caller_label.clone()),
                },
            );
            let Some(res) = keepalive_until(fut, keepalive, &tx).await else {
                return;
            };
            let fwd = match res {
                Ok(f) => {
                    observation.served(&f.model, f.provider.as_deref(), false);
                    f
                }
                Err(f) => {
                    observation.served(&model, None, false);
                    observation.refused(f.status, &f.body);
                    let kind = if invalid_request(f.status) {
                        "invalid_request_error"
                    } else {
                        "api_error"
                    };
                    let _ = tx
                        .send(anth::sse_event("error", &json!({"type": "error", "error": {"type": kind, "message": message_of(&f)}})))
                        .await;
                    return;
                }
            };
            let mut tr = anth::StreamTranslator::new();
            let mut gen_id = |p: &str| new_id(p);
            let alive = pump(fwd.opened.body, &tx, false, observation, |v| {
                tr.on_chunk(v, &mut gen_id)
            })
            .await;
            if alive {
                let _ = send_all(&tx, tr.finish()).await;
            }
            drop(fwd.claim);
        });
        return sse_response(rx, &[]);
    }
    let res = crate::forward::forward_protocol(
        &st,
        Request {
            method: reqwest::Method::POST,
            path: "chat/completions",
            payload: Some(payload),
            raw_body: None,
            headers: &headers,
            strict_model: strict,
            alternatives,
            provider_fallback: true,
            caller: Some(caller.label()),
        },
    )
    .await;
    match res {
        Err(f) => {
            observation.served(&model, None, false);
            observation.refused(f.status, &f.body);
            let kind = if invalid_request(f.status) {
                "invalid_request_error"
            } else {
                "api_error"
            };
            let status = if invalid_request(f.status) {
                f.status
            } else {
                503
            };
            with_retry(anthropic_error(status, kind, &message_of(&f)), &f)
        }
        Ok(fwd) => {
            observation.served(&fwd.model, fwd.provider.as_deref(), false);
            let served = fwd.model.clone();
            let provider = fwd.provider.clone();
            match read_json(fwd, observation).await {
                Some(chat) => {
                    let mut g = |p: &str| new_id(p);
                    with_provider(
                        json_response(200, anth::chat_to_response(&chat, &served, &mut g)),
                        provider.as_deref(),
                    )
                }
                None => anthropic_error(502, "api_error", "upstream returned an unreadable body"),
            }
        }
    }
}

// ── /v1/responses ────────────────────────────────────────────────────────

pub async fn responses_handler(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::Extension(peer): axum::Extension<crate::caller::Peer>,
    body: Bytes,
) -> Response {
    if !st.running.load(Ordering::Relaxed) {
        return json_response(503, json!({"error": "proxy stopped"}));
    }
    st.requests.fetch_add(1, Ordering::Relaxed);
    if body.len() > MAX_BODY_BYTES {
        return json_response(413, json!({"error": "payload too large"}));
    }
    let Ok(parsed) = serde_json::from_slice::<Value>(&body) else {
        return json_response(400, json!({"error": "invalid JSON"}));
    };
    // The client's model (alias or explicit), before routing picks the served one.
    let requested_model = parsed
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (model, alternatives) = match choose_model(&st, &headers, &parsed) {
        Ok(choice) => choice,
        Err(f) => {
            let status = f.status;
            return with_retry(json_response(status, f.body.clone()), &f);
        }
    };
    if model.is_empty() {
        return json_response(
            400,
            json!({"error": "no model selected — pick one in the dashboard"}),
        );
    }
    let vision = model_has_vision(&st, &model);
    let mut ids = |p: &str| new_id(p);
    let mut payload = resp::build_chat_payload(&parsed, &model, vision, &mut ids);
    if crate::providers::resolve(&model).0 == crate::providers::ProviderId::Nim {
        crate::model_options::apply(&st.config_dir, &mut payload);
        crate::compact::compact_payload(&st, &mut payload).await;
    }
    let strict = is_strict(&headers);
    let want_stream = parsed
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let caller = crate::caller::Caller::new(&headers, peer);
    let caller_label = caller.label();
    let mut observation =
        crate::traffic::Observation::new(&st.traffic, &requested_model, caller.clone());
    if want_stream {
        payload["stream"] = json!(true);
        if payload.get("stream_options").is_none() {
            payload["stream_options"] = json!({"include_usage": true});
        }
        let (tx, rx) = mpsc::channel::<Bytes>(32);
        let st2 = st.clone();
        let served_model = model.clone();
        let keepalive = crate::model_profiles::get(Some(&model)).keepalive_interval;
        tokio::spawn(async move {
            let mut gen_id = |p: &str| new_id(p);
            let mut tr = resp::StreamTranslator::new(&served_model, now_secs(), &mut gen_id);
            if !send_all(&tx, tr.opening()).await {
                return;
            }
            let fut = crate::forward::forward_protocol(
                &st2,
                Request {
                    method: reqwest::Method::POST,
                    path: "chat/completions",
                    payload: Some(payload),
                    raw_body: None,
                    headers: &headers,
                    strict_model: strict,
                    alternatives,
                    provider_fallback: false,
                    caller: Some(caller_label.clone()),
                },
            );
            let Some(res) = keepalive_until(fut, keepalive, &tx).await else {
                return;
            };
            match res {
                Err(f) => {
                    observation.served(&served_model, None, false);
                    observation.refused(f.status, &f.body);
                    let _ =
                        send_all(&tx, tr.failure(invalid_request(f.status), &message_of(&f))).await;
                }
                Ok(fwd) => {
                    observation.served(&fwd.model, fwd.provider.as_deref(), false);
                    let alive = pump(fwd.opened.body, &tx, true, observation, |v| {
                        tr.on_chunk(v, &mut gen_id)
                    })
                    .await;
                    if alive {
                        let _ = send_all(&tx, tr.finish()).await;
                    }
                    drop(fwd.claim);
                }
            }
        });
        return sse_response(rx, &[("x-openvidia-served-model", model)]);
    }
    let res = crate::forward::forward_protocol(
        &st,
        Request {
            method: reqwest::Method::POST,
            path: "chat/completions",
            payload: Some(payload),
            raw_body: None,
            headers: &headers,
            strict_model: strict,
            alternatives,
            provider_fallback: true,
            caller: Some(caller.label()),
        },
    )
    .await;
    match res {
        Err(f) => {
            observation.served(&model, None, false);
            observation.refused(f.status, &f.body);
            let status = if invalid_request(f.status) {
                f.status
            } else {
                503
            };
            with_retry(json_response(status, json!({"error": message_of(&f)})), &f)
        }
        Ok(fwd) => {
            observation.served(&fwd.model, fwd.provider.as_deref(), false);
            let served = fwd.model.clone();
            let provider = fwd.provider.clone();
            match read_json(fwd, observation).await {
                Some(chat) => {
                    let mut g = |p: &str| new_id(p);
                    let mut r = json_response(
                        200,
                        resp::chat_to_response(&chat, &served, now_secs(), &mut g),
                    );
                    if let Ok(v) = HeaderValue::from_str(&served) {
                        r.headers_mut().insert("x-openvidia-served-model", v);
                    }
                    with_provider(r, provider.as_deref())
                }
                None => json_response(
                    502,
                    json!({"error": "upstream returned an unreadable body"}),
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // R2-superficie D6: the vision proof is read once per TTL, not from disk per
    // request, and a change to the file does not reach a request until it expires.
    #[test]
    fn proofs_are_cached_between_requests() {
        let dir = tempfile::tempdir().unwrap();
        let now = ov_probe::clock::now() as u64;
        std::fs::write(
            dir.path().join("model-proof.json"),
            json!({"schema_version": 1, "models": {"vendor/m1": {"checked_at": now, "vision": true}}})
                .to_string(),
        )
        .unwrap();
        assert!(
            cached_proofs(dir.path())
                .get("vendor/m1")
                .is_some_and(|p| p.vision == Some(true))
        );

        // Replacing the file inside the TTL must not re-parse it on every request.
        std::fs::write(
            dir.path().join("model-proof.json"),
            json!({"schema_version": 1, "models": {"vendor/m2": {"checked_at": now, "vision": true}}})
                .to_string(),
        )
        .unwrap();
        let cached = cached_proofs(dir.path());
        assert!(cached.contains_key("vendor/m1"));
        assert!(!cached.contains_key("vendor/m2"));
    }
}

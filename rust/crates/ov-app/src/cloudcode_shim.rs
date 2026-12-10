//! Antigravity "Cloud Code" routes (`/v1internal:*`).
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, Uri};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::stream;
use ov_protocol::cloudcode::{self, CloudModel};
use ov_protocol::cloudcode_request::{gemini_to_openai, unwrap_envelope};
use ov_protocol::cloudcode_response::{StreamState, openai_to_gemini, sse_event, wrap_response};
use ov_protocol::sse::{FrameSplitter, keepalive_until};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::cloudcode_pass as pass;
use crate::forward::{AppState, MAX_BODY_BYTES, Request};
use crate::proxy::json_response;
use crate::upstream::OpenedBody;

/// Real answer of Google when the app has an account, our fixed one otherwise.
async fn real_or(path: &str, headers: &HeaderMap, body: Bytes, fake: Value) -> Response {
    if pass::has_auth(headers)
        && let Ok(reply) = pass::send(&Method::POST, path, headers, body).await
    {
        return pass::relay(reply);
    }
    Json(fake).into_response()
}

pub async fn load_code_assist(headers: HeaderMap, body: Bytes) -> Response {
    real_or(
        "/v1internal:loadCodeAssist",
        &headers,
        body,
        cloudcode::load_code_assist(),
    )
    .await
}

pub async fn onboard_user(headers: HeaderMap, body: Bytes) -> Response {
    real_or(
        "/v1internal:onboardUser",
        &headers,
        body,
        cloudcode::onboard_user(),
    )
    .await
}

/// With an account: Google's experiments, with our models allowed as orchestrators and executors.
pub async fn list_experiments(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = "/v1internal:listExperiments";
    if pass::has_auth(&headers)
        && let Ok(reply) = pass::send(&Method::POST, path, &headers, body).await
    {
        if !reply.status().is_success() {
            return pass::relay(reply);
        }
        let status = reply.status();
        if let Ok(bytes) = reply.bytes().await
            && let Ok(upstream) = serde_json::from_slice::<Value>(&bytes)
        {
            let ids: Vec<String> = our_models(&st)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|m| m.id)
                .collect();
            let merged = cloudcode::merge_orchestrator_roles(&upstream, &ids);
            return json_response(status.as_u16(), merged);
        }
        return json_response(
            502,
            json!({"error": "Cloud Code returned an unreadable body"}),
        );
    }
    Json(cloudcode::list_experiments()).into_response()
}

/// Minimal `FetchUserInfoResponse` (fields `userSettings`, `userTags`, `regionCode`).
pub async fn fetch_user_info(headers: HeaderMap, body: Bytes) -> Response {
    real_or(
        "/v1internal:fetchUserInfo",
        &headers,
        body,
        json!({"userSettings": {}, "regionCode": "US"}),
    )
    .await
}

pub async fn retrieve_user_quota_summary(headers: HeaderMap, body: Bytes) -> Response {
    real_or(
        "/v1internal:retrieveUserQuotaSummary",
        &headers,
        body,
        cloudcode::retrieve_user_quota_summary(),
    )
    .await
}

/// Our models: the live catalog (same source as `GET /v1/models`, chat models only) and Claude when a key exists.
/// `Err` is the answer to give when the catalog itself is unavailable.
async fn our_models(st: &Arc<AppState>) -> Result<Vec<CloudModel>, Response> {
    let config_dir = st.config_dir.clone();
    let resp = crate::proxy::models(State(st.clone())).await;
    let mut list: Vec<CloudModel> = Vec::new();
    if resp.status().is_success() {
        let bytes = to_bytes(resp.into_body(), 4 << 20)
            .await
            .unwrap_or_default();
        list = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|m| m.get("id").and_then(Value::as_str))
            .filter(|id| is_chat_model(id))
            .map(|id| CloudModel {
                id: id.to_string(),
                display_name: id.to_string(),
                context_window: NVIDIA_CONTEXT_WINDOW,
                max_output: 8192,
            })
            .collect();
    } else if anthropic_key(&config_dir).is_none() {
        return Err(resp);
    }
    if let Some(key) = anthropic_key(&config_dir) {
        for id in claude_models(&key).await {
            list.push(CloudModel {
                display_name: id.clone(),
                id,
                context_window: 200_000,
                max_output: 16_384,
            });
        }
    }
    Ok(list)
}

/// With an account: Google's real model list plus ours. Without: ours only.
pub async fn fetch_available_models(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = "/v1internal:fetchAvailableModels";
    if pass::has_auth(&headers)
        && let Ok(reply) = pass::send(&Method::POST, path, &headers, body).await
    {
        if !reply.status().is_success() {
            return pass::relay(reply);
        }
        if let Ok(bytes) = reply.bytes().await
            && let Ok(upstream) = serde_json::from_slice::<Value>(&bytes)
        {
            let ours = our_models(&st).await.unwrap_or_default();
            return Json(cloudcode::merge_models(&upstream, &ours)).into_response();
        }
    }
    match our_models(&st).await {
        Ok(list) => Json(cloudcode::fetch_available_models(&list)).into_response(),
        Err(response) => response,
    }
}

// ── /v1internal:generateContent ─────────────────────────────────────

// ── Claude through Anthropic's OpenAI-compatible API (API key, never a subscription token) ──

const ANTHROPIC_BASE: &str = "https://api.anthropic.com";
const ANTHROPIC_MODELS_TTL: Duration = Duration::from_secs(600);

/// Ids that cannot chat (embedding, safety, retrieval, CLIP, PII, detectors): never offered to the app.
const NON_CHAT: &[&str] = &[
    "embed",
    "guard",
    "safety",
    "topic-control",
    "nvclip",
    "gliner",
    "detector",
    "calibration",
    "retriever",
    "rerank",
    "riva-translate",
    "parse",
];

fn is_chat_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    !NON_CHAT.iter().any(|word| lower.contains(word))
}

/// Antigravity derives its context-summarisation budget as `window - 50_000 - max(40_000, max_output)` before it reads
/// any per-model setting; a smaller advertised window gives 0 and the agent stops before calling the model
/// ("maxMessageTokens must be positive, got 0"). Claude advertises 200k; NVIDIA models get a safe value above 90k.
const NVIDIA_CONTEXT_WINDOW: u32 = 131_072;
const _: () = assert!(NVIDIA_CONTEXT_WINDOW > 50_000 + 40_000 + 8192);

/// Diagnostics: with `OPENVIDIA_CLOUDCODE_DUMP=<dir>` request bodies and error messages are saved there.
/// Headers (the account token) are never written.
fn dump(name: &str, data: &[u8]) {
    let Ok(dir) = std::env::var("OPENVIDIA_CLOUDCODE_DUMP") else {
        return;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(format!("{dir}/{stamp}-{name}"), data);
}

fn google_models_allowed() -> bool {
    std::env::var("OPENVIDIA_CLOUDCODE_GOOGLE_MODELS").is_ok_and(|v| v.trim() == "1")
}

/// Model that answers for every Google model name: `OPENVIDIA_CLOUDCODE_FALLBACK` or the default alias. Also used when Google refuses a request for lack of quota: `OPENVIDIA_CLOUDCODE_FALLBACK` or the default alias.
fn fallback_model() -> String {
    std::env::var("OPENVIDIA_CLOUDCODE_FALLBACK")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| is_claude(v) || (v.contains('/') && ov_probe::validation::is_valid_model_id(v)))
        .unwrap_or_else(|| "openvidia".to_string())
}

fn is_claude(id: &str) -> bool {
    id.starts_with("claude-")
}

/// Our models: Claude by API key, the `openvidia` alias and any `provider/model` id of the NVIDIA catalog.
/// Everything else (Google's own models) belongs to the real service.
fn is_ours(id: &str) -> bool {
    is_claude(id)
        || id == "openvidia"
        || (id.contains('/') && ov_probe::validation::is_valid_model_id(id))
}

/// First non-empty line of `<config dir>/anthropic_key`. The value is never logged or returned.
fn anthropic_key(config_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(config_dir.join("anthropic_key")).ok()?;
    let key = text.lines().next()?.trim().to_string();
    (!key.is_empty()).then_some(key)
}

fn anthropic_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(600))
            .build()
            .unwrap_or_default()
    })
}

type ModelsCache = Option<(Instant, Vec<String>)>;

/// Claude model ids of the account, cached for ten minutes; empty on any error.
async fn claude_models(key: &str) -> Vec<String> {
    static CACHE: OnceLock<Mutex<ModelsCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((at, ids)) = guard.as_ref()
        && at.elapsed() < ANTHROPIC_MODELS_TTL
    {
        return ids.clone();
    }
    let reply = anthropic_client()
        .get(format!("{ANTHROPIC_BASE}/v1/models"))
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .timeout(Duration::from_secs(8))
        .send()
        .await;
    let ids: Vec<String> = match reply {
        Ok(r) if r.status().is_success() => read_value(r)
            .await
            .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|m| m.get("id").and_then(Value::as_str))
            .filter(|id| is_claude(id))
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), ids.clone()));
    }
    ids
}

/// Anthropic needs `max_tokens`; its compatibility layer has no use for `stream_options`.
fn claude_prepare(payload: &mut Value) {
    if let Some(object) = payload.as_object_mut() {
        object.remove("stream_options");
        object
            .entry("max_tokens")
            .or_insert_with(|| Value::from(8192));
    }
}

async fn claude_post(key: &str, payload: &Value) -> Result<reqwest::Response, Response> {
    anthropic_client()
        .post(format!("{ANTHROPIC_BASE}/v1/chat/completions"))
        .bearer_auth(key)
        .header("content-type", "application/json")
        .body(payload.to_string())
        .send()
        .await
        .map_err(|e| {
            json_response(
                502,
                json!({"error": format!("Anthropic request failed: {}", e.without_url())}),
            )
        })
}

async fn read_value(reply: reqwest::Response) -> Option<Value> {
    serde_json::from_slice(&reply.bytes().await.ok()?).ok()
}

fn anthropic_message(body: &Value) -> String {
    body.pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("Anthropic request failed")
        .to_string()
}

async fn claude_generate(model: &str, key: &str, mut payload: Value) -> Response {
    claude_prepare(&mut payload);
    let reply = match claude_post(key, &payload).await {
        Ok(r) => r,
        Err(response) => return response,
    };
    let status = reply.status();
    let Some(body) = read_value(reply).await else {
        return json_response(
            502,
            json!({"error": "Anthropic returned an unreadable body"}),
        );
    };
    if !status.is_success() {
        let code = if invalid_request(status.as_u16()) {
            status.as_u16()
        } else {
            503
        };
        dump("error-claude.txt", anthropic_message(&body).as_bytes());
        return json_response(code, json!({"error": anthropic_message(&body)}));
    }
    json_response(200, wrap_response(openai_to_gemini(&body, model)))
}

fn claude_stream(key: String, mut payload: Value) -> Response {
    claude_prepare(&mut payload);
    let (tx, rx) = mpsc::channel::<Bytes>(32);
    tokio::spawn(async move {
        let fail =
            |message: String| Bytes::from(sse_event(&wrap_response(json!({"error": message}))));
        let reply = match claude_post(&key, &payload).await {
            Ok(r) => r,
            Err(_) => {
                let _ = tx.send(fail("Anthropic request failed".into())).await;
                return;
            }
        };
        if !reply.status().is_success() {
            let body = read_value(reply).await.unwrap_or_default();
            dump("error-claude.txt", anthropic_message(&body).as_bytes());
            let _ = tx.send(fail(anthropic_message(&body))).await;
            return;
        }
        let mut ts = StreamState::default();
        let on_data = |v: &Value| -> Vec<Bytes> {
            let mut out = Vec::new();
            if let Some(chunk) = ts.push_chunk(v) {
                out.push(Bytes::from(sse_event(&wrap_response(chunk))));
            }
            out
        };
        let alive = pump(OpenedBody::Raw(reply), &tx, on_data).await;
        if alive && let Some(last) = ts.finish() {
            let _ = tx.send(Bytes::from(sse_event(&wrap_response(last)))).await;
        }
    });
    sse_response(rx)
}

fn invalid_request(status: u16) -> bool {
    matches!(status, 400 | 404 | 405 | 413 | 415 | 422)
}

fn message_of(f: &crate::forward::Failure) -> String {
    f.body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("request failed")
        .to_string()
}

fn with_retry(mut r: Response, f: &crate::forward::Failure) -> Response {
    if let Some(s) = f.retry_after
        && let Ok(v) = HeaderValue::from_str(&s.to_string())
    {
        r.headers_mut().insert("retry-after", v);
    }
    r
}

/// Model for the `openvidia` alias inside Antigravity: first line of `cloudcode_model` in the config dir when it is a
/// valid `provider/model` id. The app's active model can be a slow one chosen for other work.
fn cloudcode_default(config_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(config_dir.join("cloudcode_model")).ok()?;
    let id = text.lines().next()?.trim().to_string();
    (id.contains('/') && ov_probe::validation::is_valid_model_id(&id)).then_some(id)
}

fn choose_model(st: &AppState, envelope_model: &str) -> String {
    if envelope_model != "openvidia"
        && envelope_model.contains('/')
        && ov_probe::validation::is_valid_model_id(envelope_model)
    {
        return envelope_model.to_string();
    }
    cloudcode_default(&st.config_dir).unwrap_or_else(|| st.default_model())
}

fn sse_response(rx: mpsc::Receiver<Bytes>) -> Response {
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
    r
}

async fn read_json(f: crate::forward::Forwarded) -> Option<Value> {
    let bytes = match f.opened.body {
        OpenedBody::Raw(r) => r.bytes().await.ok()?,
        OpenedBody::Chat { first, .. } => first.unwrap_or_default(),
    };
    serde_json::from_slice(&bytes).ok()
}

async fn flush_batches(tx: &mpsc::Sender<Bytes>, batches: &mut Vec<Bytes>) -> bool {
    for b in batches.drain(..) {
        if tx.send(b).await.is_err() {
            return false;
        }
    }
    true
}

/// Feed every `data:` JSON of the upstream body through `on_data`; `false`
/// means the client is gone. One call per upstream chunk.
async fn pump(
    body: OpenedBody,
    tx: &mpsc::Sender<Bytes>,
    mut on_data: impl FnMut(&Value) -> Vec<Bytes>,
) -> bool {
    let mut split = FrameSplitter::new();
    let mut batches: Vec<Bytes> = Vec::new();
    let mut handle = |split: &mut FrameSplitter, bytes: &[u8], out: &mut Vec<Bytes>| -> bool {
        let Ok(frames) = split.push(bytes) else {
            return true;
        };
        for f in frames {
            let Some(d) = f.data else { continue };
            if d.trim() == "[DONE]" {
                return true;
            }
            if let Ok(v) = serde_json::from_str::<Value>(&d) {
                out.extend(on_data(&v));
            }
        }
        false
    };
    match body {
        OpenedBody::Chat { first, mut rest } => {
            if let Some(f) = first {
                let done = handle(&mut split, &f, &mut batches);
                if !flush_batches(tx, &mut batches).await {
                    return false;
                }
                if done {
                    return true;
                }
            }
            while let Ok(Some(b)) = rest.next().await {
                let done = handle(&mut split, &b, &mut batches);
                if !flush_batches(tx, &mut batches).await {
                    return false;
                }
                if done {
                    break;
                }
            }
        }
        OpenedBody::Raw(mut r) => {
            while let Ok(Some(b)) = r.chunk().await {
                let done = handle(&mut split, &b, &mut batches);
                if !flush_batches(tx, &mut batches).await {
                    return false;
                }
                if done {
                    break;
                }
            }
        }
    }
    true
}

pub async fn generate_content(
    State(st): State<Arc<AppState>>,
    uri: Uri,
    headers: HeaderMap,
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
    let Some((mut envelope_model, inner)) = unwrap_envelope(&parsed) else {
        return json_response(400, json!({"error": "invalid envelope"}));
    };
    dump("request.json", &body);
    if !is_ours(&envelope_model) {
        // Sub-agents (browser, planner) ask for Google models: they are answered by ours, so nothing spends the
        // Google quota. `OPENVIDIA_CLOUDCODE_GOOGLE_MODELS=1` sends them to Google, with ours as the 429 fallback.
        if google_models_allowed() && pass::has_auth(&headers) {
            let target = uri
                .path_and_query()
                .map_or_else(|| uri.path().to_string(), ToString::to_string);
            match pass::send(&Method::POST, &target, &headers, body.clone()).await {
                Ok(reply) if reply.status().as_u16() == 429 => {
                    dump("google-429.txt", envelope_model.as_bytes());
                    envelope_model = fallback_model();
                }
                Ok(reply) => return pass::relay(reply),
                Err(_) => {
                    return json_response(502, json!({"error": "Cloud Code upstream unreachable"}));
                }
            }
        } else {
            envelope_model = fallback_model();
        }
    }
    if is_claude(&envelope_model) {
        let Some(key) = anthropic_key(&st.config_dir) else {
            return json_response(400, json!({"error": "no Anthropic key configured"}));
        };
        return match gemini_to_openai(inner, &envelope_model, false) {
            Ok(payload) => claude_generate(&envelope_model, &key, payload).await,
            Err(msg) => json_response(400, json!({"error": msg})),
        };
    }
    let model = choose_model(&st, &envelope_model);
    if model.is_empty() {
        return json_response(
            400,
            json!({"error": "no model selected — pick one in the dashboard"}),
        );
    }
    let mut payload = match gemini_to_openai(inner, &model, false) {
        Ok(p) => p,
        Err(msg) => return json_response(400, json!({"error": msg})),
    };
    crate::model_options::apply(&st.config_dir, &mut payload);
    crate::compact::compact_payload(&st, &mut payload).await;
    let strict = headers
        .get("x-openvidia-strict-model")
        .and_then(|v| v.to_str().ok())
        == Some("1");
    let res = crate::forward::forward_protocol(
        &st,
        Request {
            method: reqwest::Method::POST,
            path: "chat/completions",
            payload: Some(payload),
            raw_body: None,
            headers: &headers,
            strict_model: strict,
            provider_fallback: true,
        },
    )
    .await;
    match res {
        Err(f) => {
            dump("error-upstream.txt", message_of(&f).as_bytes());
            let status = if invalid_request(f.status) {
                f.status
            } else {
                503
            };
            with_retry(json_response(status, json!({"error": message_of(&f)})), &f)
        }
        Ok(fwd) => {
            let served = fwd.model.clone();
            match read_json(fwd).await {
                Some(chat) => {
                    let inner = openai_to_gemini(&chat, &served);
                    json_response(200, wrap_response(inner))
                }
                None => json_response(
                    502,
                    json!({"error": "upstream returned an unreadable body"}),
                ),
            }
        }
    }
}

pub async fn stream_generate_content(
    State(st): State<Arc<AppState>>,
    uri: Uri,
    headers: HeaderMap,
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
    let Some((mut envelope_model, inner)) = unwrap_envelope(&parsed) else {
        return json_response(400, json!({"error": "invalid envelope"}));
    };
    dump("request.json", &body);
    if !is_ours(&envelope_model) {
        // Sub-agents (browser, planner) ask for Google models: they are answered by ours, so nothing spends the
        // Google quota. `OPENVIDIA_CLOUDCODE_GOOGLE_MODELS=1` sends them to Google, with ours as the 429 fallback.
        if google_models_allowed() && pass::has_auth(&headers) {
            let target = uri
                .path_and_query()
                .map_or_else(|| uri.path().to_string(), ToString::to_string);
            match pass::send(&Method::POST, &target, &headers, body.clone()).await {
                Ok(reply) if reply.status().as_u16() == 429 => {
                    dump("google-429.txt", envelope_model.as_bytes());
                    envelope_model = fallback_model();
                }
                Ok(reply) => return pass::relay(reply),
                Err(_) => {
                    return json_response(502, json!({"error": "Cloud Code upstream unreachable"}));
                }
            }
        } else {
            envelope_model = fallback_model();
        }
    }
    if is_claude(&envelope_model) {
        let Some(key) = anthropic_key(&st.config_dir) else {
            return json_response(400, json!({"error": "no Anthropic key configured"}));
        };
        return match gemini_to_openai(inner, &envelope_model, true) {
            Ok(payload) => claude_stream(key, payload),
            Err(msg) => json_response(400, json!({"error": msg})),
        };
    }
    let model = choose_model(&st, &envelope_model);
    if model.is_empty() {
        return json_response(
            400,
            json!({"error": "no model selected — pick one in the dashboard"}),
        );
    }
    let mut payload = match gemini_to_openai(inner, &model, true) {
        Ok(p) => p,
        Err(msg) => return json_response(400, json!({"error": msg})),
    };
    crate::model_options::apply(&st.config_dir, &mut payload);
    crate::compact::compact_payload(&st, &mut payload).await;
    let strict = headers
        .get("x-openvidia-strict-model")
        .and_then(|v| v.to_str().ok())
        == Some("1");
    let (tx, rx) = mpsc::channel::<Bytes>(32);
    let st2 = st.clone();
    let keepalive = crate::model_profiles::get(Some(&model)).keepalive_interval;
    tokio::spawn(async move {
        let fut = crate::forward::forward_protocol(
            &st2,
            Request {
                method: reqwest::Method::POST,
                path: "chat/completions",
                payload: Some(payload),
                raw_body: None,
                headers: &headers,
                strict_model: strict,
                provider_fallback: false,
            },
        );
        let Some(res) = keepalive_until(fut, keepalive, &tx).await else {
            return;
        };
        let fwd = match res {
            Ok(f) => f,
            Err(f) => {
                dump("error-upstream.txt", message_of(&f).as_bytes());
                let _ = tx
                    .send(Bytes::from(sse_event(&wrap_response(
                        json!({"error": message_of(&f)}),
                    ))))
                    .await;
                return;
            }
        };
        let mut ts = StreamState::default();
        let on_data = |v: &Value| -> Vec<Bytes> {
            let mut out = Vec::new();
            if let Some(chunk) = ts.push_chunk(v) {
                out.push(Bytes::from(sse_event(&wrap_response(chunk))));
            }
            out
        };
        let alive = pump(fwd.opened.body, &tx, on_data).await;
        if alive && let Some(final_chunk) = ts.finish() {
            let _ = tx
                .send(Bytes::from(sse_event(&wrap_response(final_chunk))))
                .await;
        }
        drop(fwd.claim);
    });
    sse_response(rx)
}

#[cfg(test)]
mod tests {

    use super::{anthropic_key, claude_prepare, is_chat_model, is_claude};
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use serde_json::json;
    use tower::ServiceExt;

    fn test_app(keys: &str) -> (tempfile::TempDir, axum::Router) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("keys.json"), keys).unwrap();
        let b = crate::app::build(d.path(), 1919, false).unwrap();
        (d, b.router)
    }

    async fn call(app: &axum::Router, path: &str) -> (u16, String) {
        let req = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "localhost:1919")
            .body(Body::from("{}"))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn static_routes_answer_200() {
        let (_d, app) = test_app(r#"["k1"]"#);
        let (s, body) = call(&app, "/v1internal:loadCodeAssist").await;
        assert_eq!(s, 200);
        assert!(body.contains("\"allowedTiers\""));
        let (s, body) = call(&app, "/v1internal:onboardUser").await;
        assert_eq!(s, 200);
        assert!(body.contains("\"done\":true"));
        let (s, body) = call(&app, "/v1internal:listExperiments").await;
        assert_eq!(s, 200);
        assert!(body.contains("\"experimentIds\""));
        let (s, body) = call(&app, "/v1internal:retrieveUserQuotaSummary").await;
        assert_eq!(s, 200);
        assert!(body.contains("\"buckets\""));
        let (s, body) = call(&app, "/v1internal:fetchUserInfo").await;
        assert_eq!(s, 200);
        assert!(body.contains("\"userSettings\""));
        let (s, body) = call(&app, "/v1internal:someUnknownMethod").await;
        assert_eq!(s, 200);
        assert_eq!(body, "{}");
    }

    #[tokio::test]
    async fn fetch_available_models_without_keys_answers_503() {
        let (_d, app) = test_app("[]");
        let (s, _body) = call(&app, "/v1internal:fetchAvailableModels").await;
        assert_eq!(s, 503);
    }

    fn envelope(model: &str, text: &str) -> String {
        serde_json::json!({
            "project": "test-project",
            "model": model,
            "request": {
                "contents": [{"role": "user", "parts": [{"text": text}]}]
            }
        })
        .to_string()
    }

    async fn call_body(app: &axum::Router, path: &str, raw: &str) -> (u16, String) {
        let req = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "localhost:1919")
            .header("content-type", "application/json")
            .body(Body::from(raw.to_string()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn wired_app(
        body: &str,
        stream: bool,
    ) -> (
        tempfile::TempDir,
        tempfile::TempDir,
        axum::Router,
        wiremock::MockServer,
    ) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        let server = wiremock::MockServer::start().await;
        let template = ResponseTemplate::new(200).set_body_string(body.to_string());
        let template = if stream {
            template.insert_header("content-type", "text/event-stream")
        } else {
            template.insert_header("content-type", "application/json")
        };
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(template)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keys.json"), r#"["nvapi-test-key-1"]"#).unwrap();
        std::fs::write(
            dir.path().join("endpoints.json"),
            serde_json::json!({"endpoints": [format!("{}/v1", server.uri())]}).to_string(),
        )
        .unwrap();
        std::fs::write(dir.path().join("active_model"), "vendor/test-model").unwrap();
        let built =
            crate::app::build_with(dir.path(), 1919, false, data.path().to_path_buf()).unwrap();
        (dir, data, built.router, server)
    }

    #[tokio::test]
    async fn generate_content_answers_wrapped_gemini() {
        let body = serde_json::json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "model": "vendor/test-model",
            "choices": [{"index": 0, "finish_reason": "stop",
                         "message": {"role": "assistant", "content": "hello"}}],
            "usage": {"prompt_tokens": 3, "completion_tokens": 5, "total_tokens": 8}
        })
        .to_string();
        let (_d, _data, app, _server) = wired_app(&body, false).await;
        let (s, text) = call_body(
            &app,
            "/v1internal:generateContent",
            &envelope("vendor/test-model", "hi"),
        )
        .await;
        assert_eq!(s, 200);
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(parsed.get("response").is_some());
        assert!(parsed["response"]["candidates"].is_array());
        assert!(text.contains("hello"));
    }

    #[tokio::test]
    async fn stream_generate_content_emits_sse_lines() {
        let sse = "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"vendor/test-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hi\"}}]}\n\ndata: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"vendor/test-model\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let (_d, _data, app, _server) = wired_app(sse, true).await;
        let (s, text) = call_body(
            &app,
            "/v1internal:streamGenerateContent",
            &envelope("vendor/test-model", "hi"),
        )
        .await;
        assert_eq!(s, 200);
        let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
        assert!(!lines.is_empty());
        assert!(lines.iter().all(|l| l.starts_with("data: ")));
        assert!(text.contains("hello") || text.contains("hi"));
    }

    #[tokio::test]
    async fn invalid_json_gives_400() {
        let (_d, app) = test_app(r#"["k1"]"#);
        let (s, text) = call_body(&app, "/v1internal:generateContent", "not json").await;
        assert_eq!(s, 400);
        assert!(text.contains("invalid JSON"));
    }

    #[test]
    fn claude_helpers() {
        assert!(is_claude("claude-haiku-5-5"));
        assert!(!is_claude("nvidia/nemotron-3-ultra-550b-a55b"));
        assert!(is_chat_model("thinkingmachines/inkling-2-mini"));
        assert!(is_chat_model("nvidia/nemotron-3-ultra-550b-a55b"));
        assert!(is_chat_model("google/gemma-3-12b-it"));
        assert!(!is_chat_model("nvidia/nemotron-3.5-embed-8b"));
        assert!(!is_chat_model("nvidia/nemotron-3.5-content-safety"));
        assert!(!is_chat_model("fastino/gliner2-pii"));
        assert!(!is_chat_model("nvidia/nvclip"));
        let mut payload =
            json!({"model": "claude-haiku-5-5", "stream_options": {"include_usage": true}});
        claude_prepare(&mut payload);
        assert_eq!(payload["max_tokens"], 8192);
        assert!(payload.get("stream_options").is_none());
        let mut set = json!({"max_tokens": 77});
        claude_prepare(&mut set);
        assert_eq!(set["max_tokens"], 77);
    }

    #[test]
    fn cloudcode_default_reads_a_valid_model_id_only() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(super::cloudcode_default(d.path()), None);
        std::fs::write(d.path().join("cloudcode_model"), "not a model\n").unwrap();
        assert_eq!(super::cloudcode_default(d.path()), None);
        std::fs::write(
            d.path().join("cloudcode_model"),
            " nvidia/nemotron-3.5-lightning-30b-a3b \nignored\n",
        )
        .unwrap();
        assert_eq!(
            super::cloudcode_default(d.path()).as_deref(),
            Some("nvidia/nemotron-3.5-lightning-30b-a3b")
        );
    }

    #[test]
    fn anthropic_key_reads_first_line_only() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(anthropic_key(d.path()), None);
        std::fs::write(d.path().join("anthropic_key"), "  \n").unwrap();
        assert_eq!(anthropic_key(d.path()), None);
        std::fs::write(d.path().join("anthropic_key"), " abc123 \nsecond line\n").unwrap();
        assert_eq!(anthropic_key(d.path()).as_deref(), Some("abc123"));
    }

    #[tokio::test]
    async fn claude_model_without_key_answers_400() {
        let (_d, app) = test_app(r#"["k1"]"#);
        let raw = r#"{"model":"claude-haiku-5-5","request":{"contents":[{"role":"user","parts":[{"text":"hi"}]}]}}"#;
        for path in [
            "/v1internal:generateContent",
            "/v1internal:streamGenerateContent",
        ] {
            let (s, body) = call_body(&app, path, raw).await;
            assert_eq!(s, 400);
            assert!(body.contains("no Anthropic key configured"));
        }
    }
}

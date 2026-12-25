//! Antigravity "Cloud Code" routes (`/v1internal:*`).
use std::collections::HashMap;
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
use crate::logbuf::LogBuffer;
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

/// Favorites starred in the dashboard (`presets.json`).
fn presets(st: &Arc<AppState>) -> Vec<String> {
    std::fs::read_to_string(st.config_dir.join("presets.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default()
}

/// When true, the Cloud Code model list answers with the favorites only, and
/// never relays a real Google account list. `cloudcode_scope.json` holds it.
fn only_favorites(st: &Arc<AppState>) -> bool {
    std::fs::read_to_string(st.config_dir.join("cloudcode_scope.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("only_favorites").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// Our models: the live catalog (same source as `GET /v1/models`, chat models only) and Claude when a key exists.
/// `Err` is the answer to give when the catalog itself is unavailable.
async fn our_models(st: &Arc<AppState>) -> Result<Vec<CloudModel>, Response> {
    let config_dir = st.config_dir.clone();
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::USER_AGENT,
        HeaderValue::from_static("openvidia cloudcode"),
    );
    let resp = crate::proxy::models(
        State(st.clone()),
        headers,
        axum::Extension(crate::caller::Peer::default()),
    )
    .await;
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
            .filter_map(|m| {
                let id = m.get("id").and_then(Value::as_str)?;
                if !is_chat_model(id) {
                    return None;
                }
                Some(CloudModel {
                    id: id.to_string(),
                    display_name: id.to_string(),
                    context_window: NVIDIA_CONTEXT_WINDOW,
                    max_output: 8192,
                    efforts: catalog_efforts(m),
                })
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
                efforts: Vec::new(),
            });
        }
    }
    if only_favorites(st) {
        let keep = presets(st);
        list.retain(|m| keep.iter().any(|id| id == &m.id));
    }
    Ok(list)
}

/// Effort levels the live catalog says a model accepts, reduced to the picker's
/// suffixes. Experiential lists `supported_reasoning_efforts`; OpenRouter has a
/// `reasoning` object (sometimes with `supported_efforts`); NIM marks
/// `supports_thinking`; anything else must list `reasoning_effort` among its
/// supported parameters.
fn catalog_efforts(m: &Value) -> Vec<String> {
    fn names(value: &Value) -> Vec<&str> {
        value
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    }
    if let Some(list) = m.get("supported_reasoning_efforts") {
        let raw = names(list);
        if !raw.is_empty() {
            return cloudcode::app_efforts(&raw);
        }
    }
    if let Some(reasoning) = m.get("reasoning").and_then(Value::as_object) {
        if let Some(list) = reasoning.get("supported_efforts") {
            let raw = names(list);
            if !raw.is_empty() {
                return cloudcode::app_efforts(&raw);
            }
        }
        // OpenRouter normalizes the standard effort names for every reasoning model.
        return cloudcode::app_efforts(&["low", "medium", "high", "xhigh"]);
    }
    if m.get("supports_thinking").and_then(Value::as_bool) == Some(true) {
        // NIM's thinking models read reasoning_effort on low / high / max.
        return cloudcode::app_efforts(&["low", "high", "xhigh"]);
    }
    if m.get("supported_parameters")
        .and_then(Value::as_array)
        .is_some_and(|p| p.iter().any(|v| v == "reasoning_effort"))
    {
        return cloudcode::app_efforts(&["low", "medium", "high", "xhigh"]);
    }
    Vec::new()
}

fn is_effort_suffix(suffix: &str) -> bool {
    matches!(suffix, "low" | "medium" | "high" | "xhigh")
}

/// The picker sends the key of the chosen row: thinking rows are `<id>-<suffix>`
/// (or the `<id>@<suffix>` form of `modelUrl`), plain rows are the bare id. Only
/// our own ids lose the suffix, so a Google model that ends in `-high` is left
/// alone. No id in our catalog ends in one of the four effort suffixes today.
fn split_effort(model: &str) -> (String, Option<String>) {
    // The app sometimes sends the `models/` prefixed form of the id.
    let model = model.strip_prefix("models/").unwrap_or(model);
    if let Some((base, suffix)) = model.rsplit_once('@')
        && is_effort_suffix(suffix)
        && is_ours(base)
    {
        return (base.to_string(), Some(suffix.to_string()));
    }
    for suffix in ["-xhigh", "-medium", "-high", "-low"] {
        if let Some(base) = model.strip_suffix(suffix)
            && is_ours(base)
        {
            return (base.to_string(), Some(suffix[1..].to_string()));
        }
    }
    (model.to_string(), None)
}

/// Puts the effort chosen in the picker on the outbound payload in the shape each
/// provider reads: OpenRouter takes `reasoning.effort`, everything else (NIM,
/// Experiential) takes `reasoning_effort`. For NIM the following
/// `model_options::apply` maps it to the model's native levels.
fn apply_effort(model: &str, payload: &mut Value, effort: &str) {
    let Some(obj) = payload.as_object_mut() else {
        return;
    };
    if crate::providers::resolve(model).0 == crate::providers::ProviderId::OpenRouter {
        obj.insert("reasoning".to_string(), json!({"effort": effort}));
    } else {
        obj.insert(
            "reasoning_effort".to_string(),
            Value::String(effort.to_string()),
        );
    }
}

/// With an account: Google's real model list plus ours. Without: ours only.
pub async fn fetch_available_models(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = "/v1internal:fetchAvailableModels";
    // Favorites-only mode is a plain answer of ours: no Google account is needed and
    // no real list is relayed, so the picker shows exactly the starred models.
    if only_favorites(&st) {
        return match our_models(&st).await {
            Ok(list) => Json(cloudcode::fetch_available_models(&list)).into_response(),
            Err(response) => response,
        };
    }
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
            let merged = cloudcode::merge_models(&upstream, &ours);
            eprintln!(
                "fetchAvailableModels: merged with Google ({} models, {} of ours, {} sorts)",
                merged
                    .get("models")
                    .and_then(Value::as_object)
                    .map_or(0, |m| m.len()),
                ours.len(),
                merged
                    .get("agentModelSorts")
                    .and_then(Value::as_array)
                    .map_or(0, |s| s.len())
            );
            return Json(merged).into_response();
        }
    }
    match our_models(&st).await {
        Ok(list) => {
            let body = cloudcode::fetch_available_models(&list);
            eprintln!(
                "fetchAvailableModels: own list ({} models, {} of ours)",
                body.get("models")
                    .and_then(Value::as_object)
                    .map_or(0, |m| m.len()),
                list.len()
            );
            Json(body).into_response()
        }
        Err(response) => response,
    }
}

// ── /v1internal:generateContent ─────────────────────────────────────

// ── Claude through Anthropic's native Messages API with prompt caching (API key, never a subscription token) ──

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
    "decision",
    "decider",
    "parse",
];

pub(crate) fn is_chat_model(id: &str) -> bool {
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

/// Anthropic needs `max_tokens` and has no use for `stream_options`.
fn claude_prepare(payload: &mut Value) {
    if let Some(object) = payload.as_object_mut() {
        object.remove("stream_options");
        object
            .entry("max_tokens")
            .or_insert_with(|| Value::from(8192));
    }
}

/// Below this many characters (system + tools + messages) a cache write costs more than it can ever save.
const CACHE_MIN_CHARS: usize = 1500;

fn anthropic_base() -> String {
    base_from(std::env::var("OPENVIDIA_ANTHROPIC_BASE").ok().as_deref())
}

fn base_from(value: Option<&str>) -> String {
    value
        .map(|v| v.trim().trim_end_matches('/'))
        .filter(|v| !v.is_empty())
        .unwrap_or(ANTHROPIC_BASE)
        .to_string()
}

fn text_block(text: &str) -> Option<Value> {
    (!text.is_empty()).then(|| json!({"type": "text", "text": text}))
}

/// `data:<mime>;base64,<data>` -> a base64 image block; an http(s) URL -> a URL image block.
fn image_block(url: &str) -> Option<Value> {
    if let Some(rest) = url.strip_prefix("data:") {
        let (meta, data) = rest.split_once(',')?;
        let mime = meta.strip_suffix(";base64")?;
        return Some(json!({
            "type": "image",
            "source": {"type": "base64", "media_type": mime, "data": data},
        }));
    }
    (url.starts_with("http://") || url.starts_with("https://"))
        .then(|| json!({"type": "image", "source": {"type": "url", "url": url}}))
}

/// OpenAI message content (string or array of parts) -> Anthropic content blocks. Empty text is dropped:
/// Anthropic rejects empty text blocks.
fn content_blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::String(text) => text_block(text).into_iter().collect(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| match part.get("type").and_then(Value::as_str) {
                Some("text") => text_block(part.get("text").and_then(Value::as_str).unwrap_or("")),
                Some("image_url") => {
                    let image = part.get("image_url")?;
                    image_block(image.get("url").or(Some(image))?.as_str()?)
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn tool_input(arguments: Option<&Value>) -> Value {
    let parsed = match arguments {
        Some(Value::String(text)) => serde_json::from_str(text).ok(),
        Some(other) => Some(other.clone()),
        None => None,
    };
    parsed.filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn push_turn(turns: &mut Vec<(String, Vec<Value>)>, role: &str, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    match turns.last_mut() {
        Some((last, existing)) if last == role => existing.extend(blocks),
        _ => turns.push((role.to_string(), blocks)),
    }
}

fn anthropic_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter_map(|tool| {
            let function = tool.get("function")?;
            let name = function.get("name").and_then(Value::as_str)?;
            let mut out = json!({
                "name": name,
                "input_schema": function
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
            });
            if let Some(description) = function
                .get("description")
                .and_then(Value::as_str)
                .filter(|d| !d.is_empty())
            {
                out["description"] = Value::String(description.to_string());
            }
            Some(out)
        })
        .collect()
}

fn anthropic_tool_choice(choice: &Value) -> Option<Value> {
    match choice {
        Value::String(s) => match s.as_str() {
            "auto" => Some(json!({"type": "auto"})),
            "none" => Some(json!({"type": "none"})),
            "required" | "any" => Some(json!({"type": "any"})),
            _ => None,
        },
        Value::Object(_) => {
            let name = choice.pointer("/function/name").and_then(Value::as_str)?;
            Some(json!({"type": "tool", "name": name}))
        }
        _ => None,
    }
}

fn mark_cache(block: Option<&mut Value>) {
    if let Some(block) = block.and_then(Value::as_object_mut) {
        block.insert("cache_control".into(), json!({"type": "ephemeral"}));
    }
}

/// OpenAI-style chat payload (what `gemini_to_openai` makes) -> native Anthropic Messages request.
/// Unless the prompt is tiny, up to three cache breakpoints are set: the last system block, the last tool and the
/// last block of the last user message (a rolling one, so the next step of an agent reads the history from cache).
fn openai_to_anthropic(payload: &Value) -> Value {
    let mut system: Vec<Value> = Vec::new();
    let mut turns: Vec<(String, Vec<Value>)> = Vec::new();
    let empty = Vec::new();
    for message in payload
        .get("messages")
        .and_then(Value::as_array)
        .unwrap_or(&empty)
    {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        let content = message.get("content").unwrap_or(&Value::Null);
        match role {
            "system" | "developer" => system.extend(
                content_blocks(content)
                    .into_iter()
                    .filter(|b| b["type"] == "text"),
            ),
            "user" => push_turn(&mut turns, "user", content_blocks(content)),
            "assistant" => {
                let mut blocks = content_blocks(content);
                for call in message
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .unwrap_or(&empty)
                {
                    let function = call.get("function");
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": call.get("id").and_then(Value::as_str).unwrap_or(""),
                        "name": function
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        "input": tool_input(function.and_then(|f| f.get("arguments"))),
                    }));
                }
                push_turn(&mut turns, "assistant", blocks);
            }
            "tool" => {
                let mut block = json!({
                    "type": "tool_result",
                    "tool_use_id": message
                        .get("tool_call_id")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                });
                match content {
                    Value::String(text) if !text.is_empty() => {
                        block["content"] = Value::String(text.clone());
                    }
                    Value::Array(_) => {
                        let inner = content_blocks(content);
                        if !inner.is_empty() {
                            block["content"] = Value::Array(inner);
                        }
                    }
                    _ => {}
                }
                push_turn(&mut turns, "user", vec![block]);
            }
            _ => {}
        }
    }
    let mut messages: Vec<Value> = turns
        .into_iter()
        .map(|(role, mut blocks)| {
            if role == "user" {
                blocks.sort_by_key(|b| b["type"] != "tool_result");
            }
            json!({"role": role, "content": blocks})
        })
        .collect();
    let mut tools = payload
        .get("tools")
        .and_then(Value::as_array)
        .map(|t| anthropic_tools(t))
        .unwrap_or_default();

    let size = serde_json::to_string(&(&system, &tools, &messages)).map_or(0, |s| s.len());
    if size >= CACHE_MIN_CHARS {
        mark_cache(system.last_mut());
        mark_cache(tools.last_mut());
        let last_user = messages.iter_mut().rev().find(|m| m["role"] == "user");
        mark_cache(
            last_user
                .and_then(|m| m.get_mut("content"))
                .and_then(Value::as_array_mut)
                .and_then(|c| c.last_mut()),
        );
    }

    let mut out = json!({
        "model": payload.get("model").cloned().unwrap_or(Value::Null),
        "max_tokens": payload
            .get("max_tokens")
            .or_else(|| payload.get("max_completion_tokens"))
            .cloned()
            .unwrap_or_else(|| Value::from(8192)),
        "messages": messages,
    });
    if !system.is_empty() {
        out["system"] = Value::Array(system);
    }
    if !tools.is_empty() {
        out["tools"] = Value::Array(tools);
        if let Some(choice) = payload.get("tool_choice").and_then(anthropic_tool_choice) {
            out["tool_choice"] = choice;
        }
    }
    for key in ["temperature", "top_p"] {
        if let Some(value) = payload.get(key).filter(|v| v.is_number()) {
            out[key] = value.clone();
        }
    }
    match payload.get("stop") {
        Some(Value::String(s)) if !s.is_empty() => out["stop_sequences"] = json!([s]),
        Some(Value::Array(a)) if !a.is_empty() => out["stop_sequences"] = Value::Array(a.clone()),
        _ => {}
    }
    if payload.get("stream").and_then(Value::as_bool) == Some(true) {
        out["stream"] = Value::Bool(true);
    }
    out
}

/// Token counts of one Claude request. Anthropic reports cached tokens apart from `input_tokens`.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct ClaudeUsage {
    input: u64,
    cache_creation: u64,
    cache_read: u64,
    output: u64,
}

impl ClaudeUsage {
    /// Overwrite the counters present in `usage` (streams repeat them cumulatively).
    fn merge(&mut self, usage: &Value) {
        let field = |name: &str, slot: &mut u64| {
            if let Some(n) = usage.get(name).and_then(Value::as_u64) {
                *slot = n;
            }
        };
        field("input_tokens", &mut self.input);
        field("cache_creation_input_tokens", &mut self.cache_creation);
        field("cache_read_input_tokens", &mut self.cache_read);
        field("output_tokens", &mut self.output);
    }

    fn prompt_tokens(&self) -> u64 {
        self.input + self.cache_read + self.cache_creation
    }

    fn to_openai(self) -> Value {
        json!({
            "prompt_tokens": self.prompt_tokens(),
            "completion_tokens": self.output,
            "total_tokens": self.prompt_tokens() + self.output,
        })
    }
}

/// One info line per Claude request: counts only, never the prompt or the key.
fn log_claude_usage(logs: &LogBuffer, model: &str, usage: &ClaudeUsage) {
    let line = format!(
        "claude usage model={model} input_tokens={} cache_creation_input_tokens={} cache_read_input_tokens={} output_tokens={}",
        usage.input, usage.cache_creation, usage.cache_read, usage.output
    );
    logs.push(&line);
    dump("usage-claude.txt", line.as_bytes());
}

fn openai_finish_reason(stop_reason: &str) -> &'static str {
    match stop_reason {
        "max_tokens" => "length",
        "tool_use" => "tool_calls",
        _ => "stop",
    }
}

/// Native Messages response -> the chat-completion JSON `openai_to_gemini` reads.
fn anthropic_to_openai(body: &Value) -> Value {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    for block in body
        .get("content")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
    {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => text.push_str(block.get("text").and_then(Value::as_str).unwrap_or("")),
            Some("thinking") => {
                reasoning.push_str(block.get("thinking").and_then(Value::as_str).unwrap_or(""));
            }
            Some("tool_use") => tool_calls.push(json!({
                "id": block.get("id").and_then(Value::as_str).unwrap_or(""),
                "type": "function",
                "function": {
                    "name": block.get("name").and_then(Value::as_str).unwrap_or(""),
                    "arguments": block.get("input").cloned().unwrap_or_else(|| json!({})).to_string(),
                },
            })),
            _ => {}
        }
    }
    let mut message = json!({"role": "assistant", "content": text});
    if !reasoning.is_empty() {
        message["reasoning_content"] = Value::String(reasoning);
    }
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls);
    }
    let mut usage = ClaudeUsage::default();
    if let Some(u) = body.get("usage") {
        usage.merge(u);
    }
    json!({
        "object": "chat.completion",
        "model": body.get("model").cloned().unwrap_or(Value::Null),
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": openai_finish_reason(
                body.get("stop_reason").and_then(Value::as_str).unwrap_or("end_turn"),
            ),
        }],
        "usage": usage.to_openai(),
    })
}

/// Anthropic SSE events -> OpenAI `chat.completion.chunk` values for `StreamState`.
#[derive(Default)]
struct AnthropicStream {
    usage: ClaudeUsage,
    tool_index: HashMap<u64, u64>,
}

impl AnthropicStream {
    fn chunk(delta: Value, finish: Option<&str>, usage: Option<Value>) -> Value {
        let mut out = json!({
            "object": "chat.completion.chunk",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        });
        if let Some(usage) = usage {
            out["usage"] = usage;
        }
        out
    }

    fn tool_delta(index: u64, id: Option<&str>, name: Option<&str>, arguments: &str) -> Value {
        let mut call = json!({"index": index, "function": {"arguments": arguments}});
        if let Some(id) = id {
            call["id"] = Value::String(id.to_string());
            call["type"] = Value::String("function".into());
        }
        if let Some(name) = name {
            call["function"]["name"] = Value::String(name.to_string());
        }
        json!({"tool_calls": [call]})
    }

    /// `error` events are the caller's business; `ping`, `message_stop` and unknown types give nothing.
    fn push(&mut self, event: &Value) -> Option<Value> {
        let block_index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
        match event.get("type").and_then(Value::as_str)? {
            "message_start" => {
                if let Some(u) = event.pointer("/message/usage") {
                    self.usage.merge(u);
                }
                None
            }
            "content_block_start" => {
                let block = event.get("content_block")?;
                match block.get("type").and_then(Value::as_str)? {
                    "tool_use" => {
                        let next = self.tool_index.len() as u64;
                        let index = *self.tool_index.entry(block_index).or_insert(next);
                        Some(Self::chunk(
                            Self::tool_delta(
                                index,
                                Some(block.get("id").and_then(Value::as_str).unwrap_or("")),
                                Some(block.get("name").and_then(Value::as_str).unwrap_or("")),
                                "",
                            ),
                            None,
                            None,
                        ))
                    }
                    "text" => block
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|t| !t.is_empty())
                        .map(|t| Self::chunk(json!({"content": t}), None, None)),
                    _ => None,
                }
            }
            "content_block_delta" => {
                let delta = event.get("delta")?;
                match delta.get("type").and_then(Value::as_str)? {
                    "text_delta" => {
                        let text = delta.get("text").and_then(Value::as_str)?;
                        Some(Self::chunk(json!({"content": text}), None, None))
                    }
                    "thinking_delta" => {
                        let text = delta.get("thinking").and_then(Value::as_str)?;
                        Some(Self::chunk(json!({"reasoning_content": text}), None, None))
                    }
                    "input_json_delta" => {
                        let index = *self.tool_index.get(&block_index)?;
                        let part = delta.get("partial_json").and_then(Value::as_str)?;
                        Some(Self::chunk(
                            Self::tool_delta(index, None, None, part),
                            None,
                            None,
                        ))
                    }
                    _ => None,
                }
            }
            "message_delta" => {
                if let Some(u) = event.get("usage") {
                    self.usage.merge(u);
                }
                let stop = event
                    .pointer("/delta/stop_reason")
                    .and_then(Value::as_str)?;
                Some(Self::chunk(
                    json!({}),
                    Some(openai_finish_reason(stop)),
                    Some(self.usage.to_openai()),
                ))
            }
            _ => None,
        }
    }
}

async fn claude_post(
    base: &str,
    key: &str,
    payload: &Value,
) -> Result<reqwest::Response, Response> {
    anthropic_client()
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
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

async fn claude_generate(st: &AppState, model: &str, key: &str, payload: Value) -> Response {
    claude_generate_at(&anthropic_base(), &st.logs, model, key, payload).await
}

async fn claude_generate_at(
    base: &str,
    logs: &LogBuffer,
    model: &str,
    key: &str,
    mut payload: Value,
) -> Response {
    claude_prepare(&mut payload);
    let native = openai_to_anthropic(&payload);
    let reply = match claude_post(base, key, &native).await {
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
    let chat = anthropic_to_openai(&body);
    let mut usage = ClaudeUsage::default();
    if let Some(u) = body.get("usage") {
        usage.merge(u);
    }
    log_claude_usage(logs, model, &usage);
    json_response(200, wrap_response(openai_to_gemini(&chat, model)))
}

fn claude_stream(st: &AppState, key: String, payload: Value) -> Response {
    claude_stream_at(anthropic_base(), st.logs.clone(), key, payload)
}

fn claude_stream_at(
    base: String,
    logs: Arc<LogBuffer>,
    key: String,
    mut payload: Value,
) -> Response {
    claude_prepare(&mut payload);
    let model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let native = openai_to_anthropic(&payload);
    let (tx, rx) = mpsc::channel::<Bytes>(32);
    tokio::spawn(async move {
        let fail =
            |message: String| Bytes::from(sse_event(&wrap_response(json!({"error": message}))));
        let reply = match claude_post(&base, &key, &native).await {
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
        let mut native_stream = AnthropicStream::default();
        let on_data = |v: &Value| -> Vec<Bytes> {
            let mut out = Vec::new();
            if v.get("type").and_then(Value::as_str) == Some("error") {
                out.push(fail(anthropic_message(v)));
            } else if let Some(chunk) = native_stream.push(v).and_then(|c| ts.push_chunk(&c)) {
                out.push(Bytes::from(sse_event(&wrap_response(chunk))));
            }
            out
        };
        let alive = pump(OpenedBody::Raw(reply), &tx, None, on_data).await;
        log_claude_usage(&logs, &model, &native_stream.usage);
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

fn choose_model(
    st: &Arc<AppState>,
    envelope_model: &str,
    headers: &HeaderMap,
    body: &Value,
) -> Result<(String, Vec<String>), crate::forward::Failure> {
    if envelope_model != "openvidia"
        && envelope_model.contains('/')
        && ov_probe::validation::is_valid_model_id(envelope_model)
    {
        return Ok((envelope_model.to_string(), Vec::new()));
    }
    if st.config_dir.join("instradamento.json").is_file()
        && let Some(choice) = crate::route::choose(st, headers, Some(body))?
    {
        return Ok((choice.model, choice.then));
    }
    let model = cloudcode_default(&st.config_dir).unwrap_or_else(|| st.default_model());
    Ok((model, Vec::new()))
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

async fn read_json(
    f: crate::forward::Forwarded,
    mut observation: crate::traffic::Observation,
) -> Option<Value> {
    let bytes = match f.opened.body {
        OpenedBody::Raw(r) => match r.bytes().await {
            Ok(bytes) => bytes,
            Err(_) => {
                observation.fail(crate::traffic::Outcome::UpstreamError, None);
                return None;
            }
        },
        OpenedBody::Chat { first, .. } => first.unwrap_or_default(),
    };
    observation.mark_ttft();
    match serde_json::from_slice(&bytes) {
        Ok(value) => {
            observation.on_json(&value);
            observation.finish(crate::traffic::Outcome::Complete);
            Some(value)
        }
        Err(_) => {
            observation.fail(crate::traffic::Outcome::UpstreamError, None);
            None
        }
    }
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
    mut observation: Option<&mut crate::traffic::Observation>,
    mut on_data: impl FnMut(&Value) -> Vec<Bytes>,
) -> bool {
    let mut split = FrameSplitter::new();
    let mut batches: Vec<Bytes> = Vec::new();
    let mut saw_done = false;
    let mut failed = false;
    let mut handle = |split: &mut FrameSplitter, bytes: &[u8], out: &mut Vec<Bytes>| -> bool {
        let Ok(frames) = split.push(bytes) else {
            return true;
        };
        for f in frames {
            let Some(d) = f.data else { continue };
            if let Some(observation) = observation.as_deref_mut() {
                observation.mark_ttft();
            }
            if d.trim() == "[DONE]" {
                saw_done = true;
                return true;
            }
            match serde_json::from_str::<Value>(&d) {
                Ok(v) => {
                    if let Some(observation) = observation.as_deref_mut() {
                        observation.on_json(&v);
                    }
                    out.extend(on_data(&v));
                }
                Err(_) => {
                    if let Some(observation) = observation.as_deref_mut() {
                        observation.fail(crate::traffic::Outcome::InvalidResponse, Some(502));
                    }
                }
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
            loop {
                let b = match rest.next().await {
                    Ok(Some(b)) => b,
                    Ok(None) => break,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                };
                let done = handle(&mut split, &b, &mut batches);
                if !flush_batches(tx, &mut batches).await {
                    return false;
                }
                if done {
                    break;
                }
            }
        }
        OpenedBody::Raw(mut r) => loop {
            let b = match r.chunk().await {
                Ok(Some(b)) => b,
                Ok(None) => break,
                Err(_) => {
                    failed = true;
                    break;
                }
            };
            let done = handle(&mut split, &b, &mut batches);
            if !flush_batches(tx, &mut batches).await {
                return false;
            }
            if done {
                break;
            }
        },
    }
    if let Some(observation) = observation {
        observation.finish(if saw_done {
            crate::traffic::Outcome::Complete
        } else if failed {
            crate::traffic::Outcome::UpstreamError
        } else {
            crate::traffic::Outcome::Incomplete
        });
    }
    true
}

pub async fn generate_content(
    State(st): State<Arc<AppState>>,
    uri: Uri,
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
    let Some((envelope_model, inner)) = unwrap_envelope(&parsed) else {
        return json_response(400, json!({"error": "invalid envelope"}));
    };
    // The client's model (or Google sub-agent model), before routing replaces it.
    let requested_model = envelope_model.clone();
    dump("request.json", &body);
    // The picker sends the key of the chosen row: strip the effort suffix before
    // routing, the Google fallback branch below works on the bare id.
    let (mut envelope_model, effort) = split_effort(&envelope_model);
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
            Ok(payload) => claude_generate(&st, &envelope_model, &key, payload).await,
            Err(msg) => json_response(400, json!({"error": msg})),
        };
    }
    let (model, alternatives) = match choose_model(&st, &envelope_model, &headers, inner) {
        Ok(choice) => choice,
        Err(f) => {
            return with_retry(json_response(503, json!({"error": message_of(&f)})), &f);
        }
    };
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
    if let Some(effort) = effort.as_deref() {
        apply_effort(&model, &mut payload, effort);
    }
    if crate::providers::resolve(&model).0 == crate::providers::ProviderId::Nim {
        crate::model_options::apply(&st.config_dir, &mut payload);
        crate::compact::compact_payload(&st, &mut payload).await;
    }
    let strict = headers
        .get("x-openvidia-strict-model")
        .and_then(|v| v.to_str().ok())
        == Some("1");
    let caller = crate::caller::Caller::new(&headers, peer);
    let mut observation =
        crate::traffic::Observation::new(&st.traffic, &requested_model, caller.clone());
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
            dump("error-upstream.txt", message_of(&f).as_bytes());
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
            match read_json(fwd, observation).await {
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
    let Some((envelope_model, inner)) = unwrap_envelope(&parsed) else {
        return json_response(400, json!({"error": "invalid envelope"}));
    };
    // The client's model (or Google sub-agent model), before routing replaces it.
    let requested_model = envelope_model.clone();
    dump("request.json", &body);
    // The picker sends the key of the chosen row: strip the effort suffix before
    // routing, the Google fallback branch below works on the bare id.
    let (mut envelope_model, effort) = split_effort(&envelope_model);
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
            Ok(payload) => claude_stream(&st, key, payload),
            Err(msg) => json_response(400, json!({"error": msg})),
        };
    }
    let (model, alternatives) = match choose_model(&st, &envelope_model, &headers, inner) {
        Ok(choice) => choice,
        Err(f) => {
            return with_retry(json_response(503, json!({"error": message_of(&f)})), &f);
        }
    };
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
    if let Some(effort) = effort.as_deref() {
        apply_effort(&model, &mut payload, effort);
    }
    if crate::providers::resolve(&model).0 == crate::providers::ProviderId::Nim {
        crate::model_options::apply(&st.config_dir, &mut payload);
        crate::compact::compact_payload(&st, &mut payload).await;
    }
    let strict = headers
        .get("x-openvidia-strict-model")
        .and_then(|v| v.to_str().ok())
        == Some("1");
    let (tx, rx) = mpsc::channel::<Bytes>(32);
    let st2 = st.clone();
    let keepalive = crate::model_profiles::get(Some(&model)).keepalive_interval;
    let caller = crate::caller::Caller::new(&headers, peer);
    let caller_label = caller.label();
    let mut observation = crate::traffic::Observation::new(&st.traffic, &requested_model, caller);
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
                alternatives,
                provider_fallback: false,
                caller: Some(caller_label.clone()),
            },
        );
        let Some(res) = keepalive_until(fut, keepalive, &tx).await else {
            return;
        };
        let fwd = match res {
            Ok(f) => f,
            Err(f) => {
                observation.served(&model, None, false);
                observation.refused(f.status, &f.body);
                dump("error-upstream.txt", message_of(&f).as_bytes());
                let _ = tx
                    .send(Bytes::from(sse_event(&wrap_response(
                        json!({"error": message_of(&f)}),
                    ))))
                    .await;
                return;
            }
        };
        observation.served(&fwd.model, fwd.provider.as_deref(), false);
        let mut ts = StreamState::default();
        let on_data = |v: &Value| -> Vec<Bytes> {
            let mut out = Vec::new();
            if let Some(chunk) = ts.push_chunk(v) {
                out.push(Bytes::from(sse_event(&wrap_response(chunk))));
            }
            out
        };
        let alive = pump(fwd.opened.body, &tx, Some(&mut observation), on_data).await;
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

    use super::{
        anthropic_key, base_from, claude_generate_at, claude_prepare, claude_stream_at,
        is_chat_model, is_claude, openai_to_anthropic,
    };
    use crate::logbuf::LogBuffer;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use serde_json::json;
    use std::sync::Arc;
    use tower::ServiceExt;

    fn test_app(keys: &str) -> (tempfile::TempDir, axum::Router) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("keys.json"), keys).unwrap();
        let b = crate::app::build_with(d.path(), 1919, false, d.path().join("data")).unwrap();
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
    async fn picker_effort_reaches_provider_body_in_both_paths() {
        let body = serde_json::json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "model": "vendor/test-model",
            "choices": [{"index": 0, "finish_reason": "stop",
                         "message": {"role": "assistant", "content": "hello"}}],
            "usage": {"prompt_tokens": 3, "completion_tokens": 5, "total_tokens": 8}
        })
        .to_string();
        let (_d, _data, app, server) = wired_app(&body, false).await;
        let (s, _) = call_body(
            &app,
            "/v1internal:generateContent",
            &envelope("vendor/test-model-high", "hi"),
        )
        .await;
        assert_eq!(s, 200);
        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let sent: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
        assert_eq!(sent["reasoning_effort"], json!("high"));

        let sse = "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"vendor/test-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hi\"}}]}\n\ndata: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"vendor/test-model\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let (_d2, _data2, app2, server2) = wired_app(sse, true).await;
        let (s2, _) = call_body(
            &app2,
            "/v1internal:streamGenerateContent",
            &envelope("vendor/test-model@xhigh", "hi"),
        )
        .await;
        assert_eq!(s2, 200);
        let reqs2 = server2.received_requests().await.unwrap();
        assert_eq!(reqs2.len(), 1);
        let sent2: serde_json::Value = serde_json::from_slice(&reqs2[0].body).unwrap();
        assert_eq!(sent2["reasoning_effort"], json!("xhigh"));
    }

    #[tokio::test]
    async fn invalid_json_gives_400() {
        let (_d, app) = test_app(r#"["k1"]"#);
        let (s, text) = call_body(&app, "/v1internal:generateContent", "not json").await;
        assert_eq!(s, 400);
        assert!(text.contains("invalid JSON"));
    }

    #[test]
    fn effort_suffixes_split_only_our_models() {
        assert_eq!(
            super::split_effort("on-opr/vendor/model:free-high"),
            (
                "on-opr/vendor/model:free".to_string(),
                Some("high".to_string())
            )
        );
        assert_eq!(
            super::split_effort("moonshotai/kimi-k3.1-pro@xhigh"),
            (
                "moonshotai/kimi-k3.1-pro".to_string(),
                Some("xhigh".to_string())
            )
        );
        assert_eq!(
            super::split_effort("vendor/test-model-low"),
            ("vendor/test-model".to_string(), Some("low".to_string()))
        );
        // A Google model ending in an effort word keeps its full id.
        assert_eq!(
            super::split_effort("gemini-2.5-pro-high"),
            ("gemini-2.5-pro-high".to_string(), None)
        );
        assert_eq!(
            super::split_effort("openvidia"),
            ("openvidia".to_string(), None)
        );
        // The `models/` prefixed form of the picker key is stripped.
        assert_eq!(
            super::split_effort("models/on-opr/vendor/model:free-high"),
            (
                "on-opr/vendor/model:free".to_string(),
                Some("high".to_string())
            )
        );
    }

    #[test]
    fn effort_is_put_in_each_provider_shape() {
        let mut p = json!({"model": "on-opr/vendor/model:free-high"});
        super::apply_effort("on-opr/vendor/model:free", &mut p, "medium");
        assert_eq!(p["reasoning"], json!({"effort": "medium"}));
        assert!(p.get("reasoning_effort").is_none());
        let mut p = json!({"model": "on-exp/vendor/model"});
        super::apply_effort("on-exp/vendor/model", &mut p, "xhigh");
        assert_eq!(p["reasoning_effort"], "xhigh");
        let mut p = json!({"model": "moonshotai/kimi-k3.1-pro"});
        super::apply_effort("moonshotai/kimi-k3.1-pro", &mut p, "low");
        assert_eq!(p["reasoning_effort"], "low");
    }

    #[test]
    fn catalog_efforts_reads_live_catalog_fields() {
        let exp = json!({"supported_reasoning_efforts": ["none", "low", "medium", "high", "xhigh", "max"]});
        assert_eq!(
            super::catalog_efforts(&exp),
            vec!["low", "medium", "high", "xhigh"]
        );
        let opr = json!({"reasoning": {"supported_efforts": ["max", "low"]}});
        assert_eq!(super::catalog_efforts(&opr), vec!["low", "xhigh"]);
        let nim = json!({"supports_thinking": true});
        assert_eq!(super::catalog_efforts(&nim), vec!["low", "high", "xhigh"]);
        assert!(
            super::catalog_efforts(&json!({"supported_parameters": ["temperature"]})).is_empty()
        );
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

    fn big_text(n: usize) -> String {
        "lorem ipsum ".repeat(n)
    }

    fn agent_payload() -> serde_json::Value {
        json!({
            "model": "claude-haiku-5-5",
            "messages": [
                {"role": "system", "content": big_text(100)},
                {"role": "system", "content": "second rule"},
                {"role": "user", "content": "list the files"},
                {"role": "assistant", "content": "ok", "tool_calls": [
                    {"id": "t1", "type": "function", "function": {"name": "ls", "arguments": "{\"path\":\".\"}"}},
                    {"id": "t2", "type": "function", "function": {"name": "pwd", "arguments": "not json"}}
                ]},
                {"role": "tool", "tool_call_id": "t1", "content": "a.txt b.txt"},
                {"role": "tool", "tool_call_id": "t2", "content": "/work"},
                {"role": "user", "content": [{"type": "text", "text": "now read a.txt"}]}
            ],
            "tools": [
                {"type": "function", "function": {"name": "ls", "description": "list", "parameters": {"type": "object", "properties": {"path": {"type": "string"}}}}},
                {"type": "function", "function": {"name": "pwd", "description": "cwd", "parameters": {"type": "object", "properties": {}}}}
            ],
            "tool_choice": "required",
            "temperature": 0.2,
            "top_p": 0.9,
            "stop": "END",
            "stream": true,
            "stream_options": {"include_usage": true}
        })
    }

    fn cache_marks(v: &serde_json::Value) -> usize {
        v.to_string().matches("cache_control").count()
    }

    #[test]
    fn anthropic_request_carries_three_cache_breakpoints() {
        let out = openai_to_anthropic(&agent_payload());
        let ephemeral = json!({"type": "ephemeral"});
        assert_eq!(out["system"].as_array().unwrap().len(), 2);
        assert!(out["system"][0].get("cache_control").is_none());
        assert_eq!(out["system"][1]["cache_control"], ephemeral);
        assert!(out["tools"][0].get("cache_control").is_none());
        assert_eq!(out["tools"][1]["cache_control"], ephemeral);
        assert_eq!(out["tools"][1]["input_schema"]["type"], "object");
        let messages = out["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        assert_eq!(last["role"], "user");
        let blocks = last["content"].as_array().unwrap();
        assert_eq!(blocks.last().unwrap()["cache_control"], ephemeral);
        assert_eq!(cache_marks(&out), 3);
        assert_eq!(out["max_tokens"], 8192);
        assert_eq!(out["tool_choice"], json!({"type": "any"}));
        assert_eq!(out["stop_sequences"], json!(["END"]));
        assert_eq!(out["temperature"], 0.2);
        assert_eq!(out["top_p"], 0.9);
        assert_eq!(out["stream"], true);
        assert!(out.get("stream_options").is_none());
    }

    #[test]
    fn tiny_prompt_has_no_cache_breakpoint() {
        let out = openai_to_anthropic(&json!({
            "model": "claude-haiku-5-5",
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": "hi"}
            ],
            "tools": [{"type": "function", "function": {"name": "t", "parameters": {"type": "object"}}}],
            "max_tokens": 50
        }));
        assert_eq!(cache_marks(&out), 0);
        assert_eq!(out["max_tokens"], 50);
        assert_eq!(out["system"][0]["text"], "be brief");
    }

    #[test]
    fn tool_calls_and_tool_messages_become_tool_use_and_merged_results() {
        let out = openai_to_anthropic(&agent_payload());
        let messages = out["messages"].as_array().unwrap();
        let roles: Vec<&str> = messages
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant", "user"]);
        let assistant = messages[1]["content"].as_array().unwrap();
        assert_eq!(assistant[0], json!({"type": "text", "text": "ok"}));
        assert_eq!(
            assistant[1],
            json!({"type": "tool_use", "id": "t1", "name": "ls", "input": {"path": "."}})
        );
        assert_eq!(
            assistant[2],
            json!({"type": "tool_use", "id": "t2", "name": "pwd", "input": {}})
        );
        let results = messages[2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(results[0]["type"], "tool_result");
        assert_eq!(results[0]["tool_use_id"], "t1");
        assert_eq!(results[0]["content"], "a.txt b.txt");
        assert_eq!(results[1]["tool_use_id"], "t2");
        assert_eq!(results[2]["text"], "now read a.txt");
    }

    #[test]
    fn images_and_tool_choice_mapping() {
        let out = openai_to_anthropic(&json!({
            "model": "claude-haiku-5-5",
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "what is this"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
            ]}],
            "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
            "tool_choice": {"type": "function", "function": {"name": "f"}}
        }));
        assert_eq!(
            out["messages"][0]["content"][1],
            json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}})
        );
        assert_eq!(out["tool_choice"], json!({"type": "tool", "name": "f"}));
        for (choice, want) in [("auto", "auto"), ("none", "none"), ("required", "any")] {
            let mut p = json!({
                "model": "m",
                "messages": [{"role": "user", "content": "x"}],
                "tools": [{"type": "function", "function": {"name": "f"}}]
            });
            p["tool_choice"] = json!(choice);
            assert_eq!(openai_to_anthropic(&p)["tool_choice"]["type"], want);
        }
    }

    #[test]
    fn anthropic_base_defaults_and_overrides() {
        assert_eq!(base_from(None), "https://api.anthropic.com");
        assert_eq!(base_from(Some("  ")), "https://api.anthropic.com");
        assert_eq!(base_from(Some("http://127.0.0.1:9/")), "http://127.0.0.1:9");
    }

    async fn messages_server(status: u16, content_type: &str, body: &str) -> wiremock::MockServer {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, ResponseTemplate};
        let server = wiremock::MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-fake"))
            .and(header("anthropic-version", "2023-06-01"))
            .respond_with(
                ResponseTemplate::new(status)
                    .insert_header("content-type", content_type)
                    .set_body_string(body.to_string()),
            )
            .mount(&server)
            .await;
        server
    }

    async fn body_text(resp: axum::response::Response) -> (u16, String) {
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    fn sse(events: &[(&str, serde_json::Value)]) -> String {
        events
            .iter()
            .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
            .collect()
    }

    fn data_lines(text: &str) -> Vec<serde_json::Value> {
        text.lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .map(|d| serde_json::from_str(d).unwrap())
            .collect()
    }

    fn all_parts(frames: &[serde_json::Value]) -> Vec<serde_json::Value> {
        frames
            .iter()
            .flat_map(|f| {
                f["response"]["candidates"][0]["content"]["parts"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }

    #[tokio::test]
    async fn non_stream_reply_is_converted_with_cache_usage() {
        let reply = json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
            "content": [
                {"type": "text", "text": "Reading "},
                {"type": "text", "text": "now."},
                {"type": "tool_use", "id": "tu_1", "name": "read", "input": {"file": "a.txt"}}
            ],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": 10, "cache_creation_input_tokens": 200,
                      "cache_read_input_tokens": 3000, "output_tokens": 7}
        })
        .to_string();
        let server = messages_server(200, "application/json", &reply).await;
        let logs = LogBuffer::default();
        let resp = claude_generate_at(
            &server.uri(),
            &logs,
            "claude-haiku-5-5",
            "sk-ant-fake",
            json!({"model": "claude-haiku-5-5", "messages": [{"role": "user", "content": "hi"}]}),
        )
        .await;
        let (status, text) = body_text(resp).await;
        assert_eq!(status, 200);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let parts = v["response"]["candidates"][0]["content"]["parts"]
            .as_array()
            .unwrap();
        assert_eq!(parts[0]["text"], "Reading now.");
        assert_eq!(parts[1]["functionCall"]["name"], "read");
        assert_eq!(parts[1]["functionCall"]["args"], json!({"file": "a.txt"}));
        assert_eq!(parts[1]["functionCall"]["id"], "tu_1");
        assert_eq!(v["response"]["candidates"][0]["finishReason"], "STOP");
        assert_eq!(v["response"]["usageMetadata"]["promptTokenCount"], 3210);
        assert_eq!(v["response"]["usageMetadata"]["candidatesTokenCount"], 7);
        assert_eq!(v["response"]["usageMetadata"]["totalTokenCount"], 3217);
        let lines: Vec<String> = logs.snapshot().into_iter().map(|e| e.msg).collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("model=claude-haiku-5-5"));
        assert!(lines[0].contains("input_tokens=10"));
        assert!(lines[0].contains("cache_creation_input_tokens=200"));
        assert!(lines[0].contains("cache_read_input_tokens=3000"));
        assert!(lines[0].contains("output_tokens=7"));
        assert!(!lines[0].contains("sk-ant-fake"));
        let seen = server.received_requests().await.unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].headers.get("authorization").is_none());
        let sent: serde_json::Value = serde_json::from_slice(&seen[0].body).unwrap();
        assert_eq!(sent["messages"][0]["content"][0]["text"], "hi");
        assert_eq!(sent["max_tokens"], 8192);
    }

    #[tokio::test]
    async fn max_tokens_stop_reason_maps_to_max_tokens_finish() {
        let reply = json!({
            "content": [{"type": "text", "text": "cut"}],
            "stop_reason": "max_tokens",
            "usage": {"input_tokens": 1, "output_tokens": 2}
        })
        .to_string();
        let server = messages_server(200, "application/json", &reply).await;
        let resp = claude_generate_at(
            &server.uri(),
            &LogBuffer::default(),
            "claude-haiku-5-5",
            "sk-ant-fake",
            json!({"model": "claude-haiku-5-5", "messages": [{"role": "user", "content": "hi"}]}),
        )
        .await;
        let (_, text) = body_text(resp).await;
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["response"]["candidates"][0]["finishReason"], "MAX_TOKENS");
    }

    #[tokio::test]
    async fn streamed_text_reply() {
        let body = sse(&[
            (
                "message_start",
                json!({"type": "message_start", "message": {"id": "m", "usage": {
                "input_tokens": 5, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 100, "output_tokens": 1}}}),
            ),
            (
                "content_block_start",
                json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            ),
            ("ping", json!({"type": "ping"})),
            (
                "content_block_delta",
                json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hel"}}),
            ),
            (
                "content_block_delta",
                json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "lo"}}),
            ),
            (
                "content_block_stop",
                json!({"type": "content_block_stop", "index": 0}),
            ),
            (
                "message_delta",
                json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 4}}),
            ),
            ("message_stop", json!({"type": "message_stop"})),
        ]);
        let server = messages_server(200, "text/event-stream", &body).await;
        let logs = Arc::new(LogBuffer::default());
        let resp = claude_stream_at(
            server.uri(),
            logs.clone(),
            "sk-ant-fake".into(),
            json!({"model": "claude-haiku-5-5", "stream": true,
                   "messages": [{"role": "user", "content": "hi"}]}),
        );
        let (status, text) = body_text(resp).await;
        assert_eq!(status, 200);
        assert!(
            text.lines()
                .filter(|l| !l.is_empty())
                .all(|l| l.starts_with("data: "))
        );
        let frames = data_lines(&text);
        let joined: String = all_parts(&frames)
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect();
        assert_eq!(joined, "Hello");
        let last = frames.last().unwrap();
        assert_eq!(last["response"]["candidates"][0]["finishReason"], "STOP");
        assert_eq!(last["response"]["usageMetadata"]["promptTokenCount"], 105);
        assert_eq!(last["response"]["usageMetadata"]["candidatesTokenCount"], 4);
        let lines: Vec<String> = logs.snapshot().into_iter().map(|e| e.msg).collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("cache_read_input_tokens=100"));
        assert!(lines[0].contains("output_tokens=4"));
        let seen = server.received_requests().await.unwrap();
        let sent: serde_json::Value = serde_json::from_slice(&seen[0].body).unwrap();
        assert_eq!(sent["stream"], true);
    }

    #[tokio::test]
    async fn streamed_tool_call_with_partial_json() {
        let body = sse(&[
            (
                "message_start",
                json!({"type": "message_start", "message": {"usage": {"input_tokens": 9, "output_tokens": 1}}}),
            ),
            (
                "content_block_start",
                json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            ),
            (
                "content_block_delta",
                json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Let me look."}}),
            ),
            (
                "content_block_stop",
                json!({"type": "content_block_stop", "index": 0}),
            ),
            (
                "content_block_start",
                json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "tu_9", "name": "grep", "input": {}}}),
            ),
            (
                "content_block_delta",
                json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": ""}}),
            ),
            (
                "content_block_delta",
                json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"pattern\": \"fo"}}),
            ),
            (
                "content_block_delta",
                json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "o\", \"n\": 3}"}}),
            ),
            (
                "content_block_stop",
                json!({"type": "content_block_stop", "index": 1}),
            ),
            (
                "content_block_start",
                json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "tu_10", "name": "pwd", "input": {}}}),
            ),
            (
                "content_block_delta",
                json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": ""}}),
            ),
            (
                "content_block_stop",
                json!({"type": "content_block_stop", "index": 2}),
            ),
            (
                "message_delta",
                json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 30}}),
            ),
            ("message_stop", json!({"type": "message_stop"})),
        ]);
        let server = messages_server(200, "text/event-stream", &body).await;
        let resp = claude_stream_at(
            server.uri(),
            Arc::new(LogBuffer::default()),
            "sk-ant-fake".into(),
            json!({"model": "claude-haiku-5-5", "stream": true,
                   "messages": [{"role": "user", "content": "hi"}]}),
        );
        let (_, text) = body_text(resp).await;
        let frames = data_lines(&text);
        let parts = all_parts(&frames);
        let calls: Vec<&serde_json::Value> = parts
            .iter()
            .filter(|p| p.get("functionCall").is_some())
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["functionCall"]["name"], "grep");
        assert_eq!(calls[0]["functionCall"]["id"], "tu_9");
        assert_eq!(
            calls[0]["functionCall"]["args"],
            json!({"pattern": "foo", "n": 3})
        );
        assert_eq!(calls[1]["functionCall"]["name"], "pwd");
        assert_eq!(calls[1]["functionCall"]["args"], json!({}));
        let joined: String = parts.iter().filter_map(|p| p["text"].as_str()).collect();
        assert_eq!(joined, "Let me look.");
    }

    #[tokio::test]
    async fn anthropic_error_body_keeps_mapping() {
        let err = json!({"type": "error", "error": {"type": "invalid_request_error", "message": "max_tokens: too large"}})
            .to_string();
        let server = messages_server(400, "application/json", &err).await;
        let payload =
            json!({"model": "claude-haiku-5-5", "messages": [{"role": "user", "content": "hi"}]});
        let resp = claude_generate_at(
            &server.uri(),
            &LogBuffer::default(),
            "claude-haiku-5-5",
            "sk-ant-fake",
            payload.clone(),
        )
        .await;
        let (status, text) = body_text(resp).await;
        assert_eq!(status, 400);
        assert!(text.contains("max_tokens: too large"));
        let resp = claude_stream_at(
            server.uri(),
            Arc::new(LogBuffer::default()),
            "sk-ant-fake".into(),
            payload,
        );
        let (_, text) = body_text(resp).await;
        assert!(text.contains("max_tokens: too large"));
        let overloaded =
            json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}})
                .to_string();
        let server = messages_server(529, "application/json", &overloaded).await;
        let resp = claude_generate_at(
            &server.uri(),
            &LogBuffer::default(),
            "claude-haiku-5-5",
            "sk-ant-fake",
            json!({"model": "claude-haiku-5-5", "messages": []}),
        )
        .await;
        assert_eq!(body_text(resp).await.0, 503);
    }

    /// Live check against the real API; run by hand: `ANTHROPIC_API_KEY_LIVE=... cargo test -p ov-app --lib live_prompt_cache -- --ignored --nocapture`.
    /// The key stays in memory (environment variable) and is never written anywhere. Two identical requests with a
    /// long prompt must show cache creation on the first and cache reads on the second.
    #[tokio::test]
    #[ignore = "calls the real Anthropic API with a key from the environment"]
    async fn live_prompt_cache_is_written_then_read() {
        let key = std::env::var("ANTHROPIC_API_KEY_LIVE").expect("set ANTHROPIC_API_KEY_LIVE");
        let filler =
            "The quick brown fox jumps over the lazy dog near the river bank. ".repeat(450);
        let payload = || {
            json!({
                "model": "claude-haiku-5-5",
                "max_tokens": 16,
                "messages": [
                    {"role": "system", "content": format!("Reference text: {filler}")},
                    {"role": "user", "content": "Reply with the single word: ready"}
                ]
            })
        };
        let logs = LogBuffer::default();
        for _ in 0..2 {
            let resp = claude_generate_at(
                "https://api.anthropic.com",
                &logs,
                "claude-haiku-5-5",
                &key,
                payload(),
            )
            .await;
            assert_eq!(body_text(resp).await.0, 200);
        }
        let lines: Vec<String> = logs
            .snapshot()
            .into_iter()
            .map(|e| e.msg)
            .filter(|m| m.starts_with("claude usage"))
            .collect();
        for line in &lines {
            println!("{line}");
        }
        assert_eq!(lines.len(), 2);
        assert!(
            lines[1].contains("cache_read_input_tokens=")
                && !lines[1].contains("cache_read_input_tokens=0 ")
        );
    }
}

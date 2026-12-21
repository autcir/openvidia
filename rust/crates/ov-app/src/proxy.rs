//! axum front door: `/health`, `/ready`, `/v1/models`, the `/v1/*` catch-all and
//! the guarded `/ops/*` routes. Port of the route layer of `proxy_app.py`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Request as AxReq, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use bytes::Bytes;
use futures_util::stream;
use ov_rotation::engine::{KeyPool, ModelResult};
use serde_json::{Value, json};

use crate::forward::{AppState, Failure, Forwarded, MAX_BODY_BYTES, Request};
use crate::guard::{Guard, guard_middleware};
use crate::upstream::{OpenedBody, STRIPPED_RESPONSE_HEADERS, StreamError, stream_error};

pub fn json_response(status: u16, body: Value) -> Response {
    (
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
        axum::Json(body),
    )
        .into_response()
}

pub fn failure_response(f: Failure) -> Response {
    let mut r = json_response(f.status, f.body);
    if let Some(s) = f.retry_after
        && let Ok(v) = HeaderValue::from_str(&s.to_string())
    {
        r.headers_mut().insert("retry-after", v);
    }
    r
}

struct BodyState {
    body: Option<OpenedBody>,
    #[allow(dead_code)]
    claim: crate::forward::Claim,
    #[allow(dead_code)]
    permit: Option<crate::forward::InFlightPermit>,
    st: Arc<AppState>,
    model: String,
    observation: crate::traffic::Observation,
    splitter: ov_protocol::sse::FrameSplitter,
    streaming: bool,
    json_buf: Vec<u8>,
}

/// Stream a forwarded response to the client. The key claim is released when the
/// stream ends or the client leaves (the stream is dropped).
pub fn forwarded_response(
    st: &Arc<AppState>,
    f: Forwarded,
    extra: &[(&str, String)],
    observation: crate::traffic::Observation,
) -> Response {
    let streaming = match &f.opened.body {
        OpenedBody::Chat { .. } => true,
        OpenedBody::Raw(response) => response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream")),
    };
    let mut headers = HeaderMap::new();
    for (k, v) in f.opened.headers.iter() {
        if STRIPPED_RESPONSE_HEADERS.contains(&k.as_str()) {
            continue;
        }
        headers.insert(k.clone(), v.clone());
    }
    for (k, v) in extra {
        if let (Ok(n), Ok(v)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            headers.insert(n, v);
        }
    }
    if let Some(p) = &f.provider
        && let Ok(v) = HeaderValue::from_str(p)
    {
        headers.insert("x-openvidia-provider", v);
    }
    if let Some(sw) = &f.swap {
        for (k, v) in sw.headers() {
            if let (Ok(n), Ok(v)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(&v),
            ) {
                headers.insert(n, v);
            }
        }
    }
    let Forwarded {
        opened,
        claim,
        model,
        provider: _,
        swap: _,
        permit,
    } = f;
    let state = BodyState {
        body: Some(opened.body),
        claim,
        permit,
        st: st.clone(),
        model,
        observation,
        splitter: ov_protocol::sse::FrameSplitter::new(),
        streaming,
        json_buf: Vec::new(),
    };
    let body_stream = stream::unfold(state, |mut s| async move {
        let body = s.body.as_mut()?;
        let next: Result<Option<Bytes>, &'static str> = match body {
            OpenedBody::Chat { first, rest } => match first.take() {
                Some(h) => Ok(Some(h)),
                None => rest.next().await.map_err(|e| match e {
                    StreamError::Interrupted => "upstream stream interrupted",
                    StreamError::TooLarge => "upstream stream event too large",
                }),
            },
            OpenedBody::Raw(resp) => resp
                .chunk()
                .await
                .map_err(|_| "upstream stream interrupted"),
        };
        match next {
            Ok(Some(b)) => {
                if s.streaming {
                    if let Ok(frames) = s.splitter.push(&b) {
                        for frame in frames {
                            if let Some(data) = frame.data {
                                s.observation.mark_ttft();
                                if let Ok(value) = serde_json::from_str::<Value>(&data) {
                                    s.observation.on_json(&value);
                                }
                            }
                        }
                    }
                } else if s.json_buf.len() < 1_048_576 {
                    let remaining = 1_048_576usize.saturating_sub(s.json_buf.len());
                    s.json_buf.extend_from_slice(&b[..b.len().min(remaining)]);
                }
                Some((Ok::<Bytes, std::io::Error>(b), s))
            }
            Ok(None) => {
                if !s.streaming
                    && let Ok(value) = serde_json::from_slice::<Value>(&s.json_buf)
                {
                    s.observation.on_json(&value);
                }
                s.observation.complete();
                None
            }
            Err(msg) => {
                // The client already has a 200 and some bytes: say so in the stream.
                s.st.pool.record_model_result(
                    &s.model,
                    ModelResult {
                        status: 502,
                        ..Default::default()
                    },
                );
                s.observation
                    .fail(crate::traffic::Outcome::UpstreamError, Some(502));
                s.st.log(&format!("stream interrupted: {msg}"));
                s.body = None;
                Some((Ok(stream_error(msg)), s))
            }
        }
    });
    let mut resp = Response::new(Body::from_stream(body_stream));
    *resp.headers_mut() = headers;
    resp
}

fn not_running() -> Response {
    json_response(503, json!({"error": "proxy stopped"}))
}

async fn health(State(st): State<Arc<AppState>>) -> Response {
    json_response(
        200,
        json!({"service": "openvidia", "status": "ok", "keys": st.pool.key_count(), "port": st.port}),
    )
}

async fn ready(State(st): State<Arc<AppState>>) -> Response {
    let (live, total) = st.pool.count_live();
    let ready_now = st.running.load(Ordering::Relaxed) && live > 0 && !st.pool.is_pool_throttled();
    json_response(
        if ready_now { 200 } else { 503 },
        json!({
            "service": "openvidia",
            "ready": ready_now,
            "running": st.running.load(Ordering::Relaxed),
            "healthy_keys": total,
            "available_keys": live,
        }),
    )
}

/// One model's validation row, as `model-validation.json` stores it.
type EvidenceRow = serde_json::Map<String, serde_json::Value>;

/// Cached evidence from `model-validation.json`, reloaded at most once per TTL.
/// Keyed by config directory so a proxy serving several directories keeps them separate.
struct CachedValidation {
    data: HashMap<String, EvidenceRow>,
    refreshed: Instant,
}

static VALIDATION_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedValidation>>> = OnceLock::new();

/// Validation evidence is re-read at most this often; within the TTL the last
/// in-memory copy is served so the hot `/v1/models` path does not hit disk per request.
const VALIDATION_CACHE_TTL: Duration = Duration::from_secs(60);

/// Local validation evidence for models in `config_dir`, cached in memory and
/// reloaded after `VALIDATION_CACHE_TTL` instead of being parsed on every request.
fn validation_evidence(config_dir: &std::path::Path) -> HashMap<String, EvidenceRow> {
    let cache = VALIDATION_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if let Some(cached) = cache.get(config_dir)
        && now.duration_since(cached.refreshed) < VALIDATION_CACHE_TTL
    {
        return cached.data.clone();
    }
    let data: HashMap<String, EvidenceRow> = ov_probe::validation::ValidationStore::new(config_dir)
        .load()
        .into_iter()
        .collect();
    cache.insert(
        config_dir.to_path_buf(),
        CachedValidation {
            data: data.clone(),
            refreshed: now,
        },
    );
    data
}

/// `GET /v1/models`: the upstream list with the `openvidia` alias on top, in both
/// the OpenAI (`data`) and the compatibility (`models`) shapes. Build-catalog
/// enrichment and local validation evidence are not ported yet.
pub(crate) async fn models(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    peer: axum::Extension<crate::caller::Peer>,
) -> Response {
    if !st.running.load(Ordering::Relaxed) {
        return not_running();
    }
    if st.pool.key_count() == 0 {
        return json_response(503, json!({"error": "no keys"}));
    }
    // The upstream list is fetched with an empty header set, as before: the caller's
    // user agent is for attribution only, never forwarded.
    let caller = crate::caller::Caller::new(&headers, peer.0);
    let forward_headers = HeaderMap::new();
    let res = crate::forward::forward(
        &st,
        Request {
            method: reqwest::Method::GET,
            path: "models",
            payload: None,
            raw_body: None,
            headers: &forward_headers,
            strict_model: true,
            provider_fallback: false,
            caller: Some(caller.label()),
        },
    )
    .await;
    let f = match res {
        Ok(f) => f,
        Err(_) => return json_response(503, json!({"error": "all keys failed"})),
    };
    let bytes = match f.opened.body {
        OpenedBody::Raw(r) => r.bytes().await.unwrap_or_default(),
        OpenedBody::Chat { first, .. } => first.unwrap_or_default(),
    };
    let Ok(Value::Object(mut data)) = serde_json::from_slice::<Value>(&bytes) else {
        return json_response(503, json!({"error": "all keys failed"}));
    };

    // One enriched source for both formats (`proxy_app.py:598-631`). The upstream
    // `models` copy is never trusted: it may carry stale rows, and the enriched
    // `data` is what both lists must show.
    if let Some(Value::Array(mut list)) = data.remove("data") {
        // Live catalog (`ov-probe`): once a cycle has run, only models that passed a probe
        // (and have not left after N "not served" probes) are listed.
        if let Ok(live) = st.live.lock()
            && !live.models().is_empty()
        {
            list.retain(|m| {
                m.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| live.contains(id))
            });
        }
        let info = st.catalog.enrich(&mut list).await;
        data.insert("catalog".into(), info);
        // Local evidence only: an upstream `validation` key is not evidence, so it
        // is removed first and re-added only for a model the store knows.
        let evidence = validation_evidence(&st.config_dir);
        for model in list.iter_mut() {
            let Some(obj) = model.as_object_mut() else {
                continue;
            };
            obj.remove("validation");
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_default();
            let owned = obj
                .get("owned_by")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(url) = crate::logos::logo_url(&id, &owned) {
                obj.insert("logo".into(), Value::String(url));
            }
            let row = obj
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| evidence.get(id))
                .cloned();
            if let Some(row) = row {
                obj.insert("validation".into(), Value::Object(row));
            }
        }

        // Rebuild the compatibility list from the same enriched entries, with the
        // slug fields other clients read (and the `data` rows keep them too,
        // Python shares the same dicts).
        for model in list.iter_mut() {
            if let Some(obj) = model.as_object_mut() {
                let id = obj.get("id").cloned().unwrap_or_else(|| json!(""));
                obj.insert("slug".into(), id.clone());
                obj.insert("display_name".into(), id);
            }
        }
        data.insert("models".into(), Value::Array(list.clone()));
        data.insert("data".into(), Value::Array(list));
    }

    // Health learned from real traffic, and swaps from the last day, on both lists.
    let health: std::collections::HashMap<String, Value> =
        st.pool.model_health().into_iter().collect();
    let swaps = crate::swap::recent_counts(&st.data_dir, 24.0);
    for key in ["data", "models"] {
        let Some(Value::Array(list)) = data.get_mut(key) else {
            continue;
        };
        for model in list.iter_mut() {
            let Some(obj) = model.as_object_mut() else {
                continue;
            };
            let Some(id) = obj.get("id").and_then(Value::as_str).map(str::to_string) else {
                continue;
            };
            if let Some(h) = health.get(&id) {
                obj.insert("health".into(), h.clone());
            }
            if let Some(n) = swaps.get(&id) {
                obj.insert("failovers_24h".into(), json!(n));
            }
        }
    }

    // The `openvidia` alias, first in both lists, so CLI pickers can select it.
    let alias = json!({"id": "openvidia", "object": "model", "slug": "openvidia", "display_name": "OpenVidia (dashboard auto-select)"});
    for key in ["models", "data"] {
        if let Some(Value::Array(list)) = data.get_mut(key) {
            list.insert(0, alias.clone());
        }
    }
    json_response(200, Value::Object(data))
}

async fn ops_keys(State(st): State<Arc<AppState>>) -> Response {
    let views = st.pool.key_views();
    let (live, total) = st.pool.count_live();
    json_response(
        200,
        json!({
            "keys": views.iter().map(|v| json!({
                "index": v.index,
                "in_flight": v.in_flight,
                "consecutive_failures": v.failures,
                "cooldown_remaining": (v.cooldown_remaining_s * 10.0).round() / 10.0,
                "cooldown_reason": v.cooldown_reason,
                "rpm": v.rpm,
                "rpm_ceiling": v.rpm_ceiling,
                "requests": v.requests, "success": v.success, "failed": v.failed,
            })).collect::<Vec<_>>(),
            "n_keys": total,
            "n_live_rpm": live,
            "aggregate_rpm": views.iter().map(|v| v.rpm).sum::<usize>(),
            "aggregate_rpm_ceiling": total * 28,
            "capacity": st.capacity_json(),
        }),
    )
}

async fn ops_traffic(State(st): State<Arc<AppState>>) -> Response {
    axum::Json(st.traffic.snapshot()).into_response()
}

/// Daily quality bench from the Team plugin cache, with the age of the run.
async fn ops_bench() -> Response {
    let home = crate::setup::home();
    let (banco, ranking) = crate::bench::default_paths(&home);
    json_response(
        200,
        crate::bench::load(&banco, &ranking, crate::bench::now_s()),
    )
}

async fn ops_health(State(st): State<Arc<AppState>>) -> Response {
    let models: Vec<Value> = st
        .pool
        .model_stats()
        .into_iter()
        .map(|(m, requests, success)| {
            json!({
                "model": m, "requests": requests, "success": success,
                "median_ttft_s": st.pool.model_ttft_p50(&m),
                "circuit_open": st.pool.is_model_circuit_open(&m),
                "circuit_reset_in_s": st.pool.circuit_retry_after_s(&m),
            })
        })
        .collect();
    let (live, total) = st.pool.count_live();
    let all = st.logs.snapshot();
    let logs: Vec<String> = all
        .iter()
        .skip(all.len().saturating_sub(50))
        .map(|e| e.msg.clone())
        .collect();
    json_response(
        200,
        json!({
            "pool": {"n_keys": total, "n_live_rpm": live},
            "capacity": st.capacity_json(),
            "endpoints": st.breaker.as_dict(),
            "embedding_cache": st.emb.lock().map(|e| json!({"entries": e.len(), "hits": e.hits, "misses": e.misses})).unwrap_or(Value::Null),
            "models": models,
            "logs": logs,
        }),
    )
}

/// `/v1/{path}`: chat completions, embeddings and every other upstream path.
async fn catch_all(
    State(st): State<Arc<AppState>>,
    Path(path): Path<String>,
    axum::Extension(crate::caller::Peer(peer)): axum::Extension<crate::caller::Peer>,
    req: AxReq,
) -> Response {
    if !st.running.load(Ordering::Relaxed) {
        return not_running();
    }
    st.requests.fetch_add(1, Ordering::Relaxed);
    let (parts, body) = req.into_parts();
    let raw = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => return json_response(413, json!({"error": "payload too large"})),
    };
    let mut payload: Option<Value> = serde_json::from_slice(&raw).ok().filter(Value::is_object);
    let mut raw_body = (!raw.is_empty()).then(|| raw.clone());
    // A body that is not a JSON object carries no `model` to route and no payload the
    // providers accept: it would reach them as an anonymous request, burn an attempt
    // and come back as an opaque 400 under an empty model name. Refuse it here. A
    // method that carries no body (`GET`, `DELETE`, ...) still reaches the provider
    // untouched, as it did before: the proxy has nothing to validate there.
    let expects_body = matches!(
        parts.method,
        reqwest::Method::POST | reqwest::Method::PUT | reqwest::Method::PATCH
    );
    if expects_body && payload.is_none() {
        return json_response(400, json!({"error": "request body must be a JSON object"}));
    }

    // What the client asked for, before routing replaces it with the chosen model.
    // `/ops/traffic` keeps the alias next to the model that actually served the request.
    let requested_model = payload
        .as_ref()
        .and_then(|p| p.get("model"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    if let Some(p) = payload.as_mut() {
        match crate::route::choose(&st, &parts.headers, Some(p)) {
            Ok(Some(chosen)) => {
                p["model"] = json!(chosen);
                raw_body = None;
            }
            Ok(None) => {}
            Err(fail) => return failure_response(fail),
        }
        let model = p
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if model == "openvidia" || model.is_empty() {
            let resolved = st.default_model();
            if resolved.is_empty() {
                return json_response(
                    400,
                    json!({"error": "no model selected — pick one in the dashboard"}),
                );
            }
            p["model"] = json!(resolved);
            raw_body = None;
        }
        // Thinking toggle (`proxy_app.py:790-795`): the dashboard setting never overrides the client.
        // Apply it after routing so a model selected here receives its own native fields.
        if p.get("model")
            .and_then(Value::as_str)
            .is_some_and(|m| !m.is_empty())
        {
            let before = p.clone();
            crate::model_options::apply(&st.config_dir, p);
            if *p != before {
                raw_body = None;
            }
        }
        // Auto-compaction (`proxy_app.py:796-813`): chat requests only.
        if path.ends_with("chat/completions") && crate::compact::compact_payload(&st, p).await {
            raw_body = None;
        }
        // Streaming clients rarely ask for the final usage chunk, but without it
        // completion_tokens and tokens/s stay empty on the traffic that matters.
        // Add it only when the client has not chosen, never overwrite an explicit value.
        if path.ends_with("chat/completions")
            && p.get("stream").and_then(Value::as_bool) == Some(true)
            && match p.get("stream_options") {
                None => true,
                Some(Value::Object(o)) => !o.contains_key("include_usage"),
                Some(_) => false,
            }
        {
            match p.get_mut("stream_options").and_then(Value::as_object_mut) {
                Some(o) => {
                    o.insert("include_usage".into(), json!(true));
                }
                None => p["stream_options"] = json!({"include_usage": true}),
            }
            raw_body = None;
        }
        // Provider rule, not a client error: NVIDIA NIM answers `tools: []` with
        // "tools array cannot be empty; omit the field entirely". An empty list means
        // the same as an absent field, so drop it (with the fields that only make
        // sense next to it) instead of letting the provider refuse the request.
        if strip_empty_tools(p) {
            raw_body = None;
        }
    }

    let is_embeddings = path.ends_with("embeddings")
        && payload
            .as_ref()
            .and_then(|p| p.get("input"))
            .is_some_and(|i| i.is_string() || i.is_array());
    let model_name = payload
        .as_ref()
        .and_then(|p| p.get("model"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let input = payload.as_ref().and_then(|p| p.get("input")).cloned();
    if is_embeddings && let Some(inp) = &input {
        let hit = st.emb.lock().ok().and_then(|mut c| c.get(&model_name, inp));
        if let Some(body) = hit {
            let mut r = Response::new(Body::from(body));
            r.headers_mut()
                .insert("content-type", HeaderValue::from_static("application/json"));
            return r;
        }
    }

    let strict = parts
        .headers
        .get("x-openvidia-strict-model")
        .and_then(|v| v.to_str().ok())
        == Some("1");
    let caller = crate::caller::Caller::new(&parts.headers, crate::caller::Peer(peer));
    let mut observation =
        crate::traffic::Observation::new(&st.traffic, &requested_model, caller.clone());
    let res = crate::forward::forward(
        &st,
        Request {
            method: parts.method.clone(),
            path: &path,
            payload,
            raw_body,
            headers: &parts.headers,
            strict_model: strict,
            provider_fallback: true,
            caller: Some(caller.label()),
        },
    )
    .await;
    let f = match res {
        Ok(f) => {
            observation.served(&f.model, f.provider.as_deref(), false);
            f
        }
        Err(fail) => {
            observation.served(&model_name, None, false);
            observation.fail(crate::traffic::Outcome::HttpError, Some(fail.status));
            return failure_response(fail);
        }
    };
    if is_embeddings {
        let model = f.model.clone();
        let body = match f.opened.body {
            OpenedBody::Raw(r) => r.bytes().await.unwrap_or_default(),
            OpenedBody::Chat { first, .. } => first.unwrap_or_default(),
        };
        if let Ok(value) = serde_json::from_slice::<Value>(&body) {
            observation.on_json(&value);
        }
        observation.complete();
        if let (Some(inp), false) = (&input, model.is_empty())
            && let Ok(mut c) = st.emb.lock()
        {
            c.set(&model, inp, body.to_vec());
        }
        let mut r = Response::new(Body::from(body));
        r.headers_mut()
            .insert("content-type", HeaderValue::from_static("application/json"));
        return r;
    }
    let mut extra: Vec<(&str, String)> = Vec::new();
    if path.ends_with("chat/completions") {
        extra.push(("x-openvidia-served-model", f.model.clone()));
    }
    forwarded_response(&st, f, &extra, observation)
}

/// Drop an empty `tools` list and the fields that are refused without it.
///
/// NVIDIA NIM rejects `tools: []` with "tools array cannot be empty; omit the field
/// entirely", and rejects `tool_choice` / `parallel_tool_calls` when `tools` is
/// absent. The empty list means the same as an absent field, so both go together.
/// A non-array `tools` is left alone: rewriting it would hide the client's mistake.
/// Returns `true` when `payload` changed.
fn strip_empty_tools(payload: &mut Value) -> bool {
    let Some(obj) = payload.as_object_mut() else {
        return false;
    };
    match obj.get("tools") {
        Some(Value::Array(items)) if items.is_empty() => {}
        _ => return false,
    }
    obj.remove("tools");
    obj.remove("tool_choice");
    obj.remove("parallel_tool_calls");
    true
}

/// Port of `LocalOnlyMiddleware` + the routes above. Dashboard and shims attach in `app`.
pub fn core_router(st: Arc<AppState>, guard: Guard) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/v1/models", get(models))
        .route("/ops/keys", get(ops_keys))
        .route("/ops/health", get(ops_health))
        .route("/ops/traffic", get(ops_traffic))
        .route("/ops/bench", get(ops_bench))
        .route("/v1/messages", post(crate::shims::messages_handler))
        .route("/v1/responses", post(crate::shims::responses_handler))
        .route(
            "/v1internal:loadCodeAssist",
            post(crate::cloudcode_shim::load_code_assist),
        )
        .route(
            "/v1internal:onboardUser",
            post(crate::cloudcode_shim::onboard_user),
        )
        .route(
            "/v1internal:listExperiments",
            post(crate::cloudcode_shim::list_experiments),
        )
        .route(
            "/v1internal:retrieveUserQuotaSummary",
            post(crate::cloudcode_shim::retrieve_user_quota_summary),
        )
        .route(
            "/v1internal:fetchAvailableModels",
            post(crate::cloudcode_shim::fetch_available_models),
        )
        .route(
            "/v1internal:generateContent",
            post(crate::cloudcode_shim::generate_content),
        )
        .route(
            "/v1internal:streamGenerateContent",
            post(crate::cloudcode_shim::stream_generate_content),
        )
        .route(
            "/v1internal:fetchUserInfo",
            post(crate::cloudcode_shim::fetch_user_info),
        )
        .route(
            "/v1internal:{method}",
            any(crate::cloudcode_pass::forward_any),
        )
        .route(
            "/v1internal/{*rest}",
            any(crate::cloudcode_pass::forward_any),
        )
        .route("/v1/{*path}", any(catch_all))
        .merge(crate::webui::routes())
        .with_state(st)
        .layer(from_fn_with_state(guard, guard_middleware))
        // Who asked. The last layer wraps the guard, so a rejected request is attributed
        // too, and the handlers below read `Peer` out of the extensions it fills.
        .layer(from_fn(crate::caller::peer_info))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passed() -> ov_probe::validation::Outcome {
        ov_probe::validation::Outcome {
            ok: true,
            stream: true,
            tool_call: true,
            tool_result: true,
            ..ov_probe::validation::Outcome::default()
        }
    }

    // R1-core D6: `/v1/models` reads the validation file once per TTL, not per
    // request, so a growing file is not parsed on the hot path.
    #[test]
    fn validation_evidence_is_cached_between_requests() {
        let dir = tempfile::tempdir().unwrap();
        let store = ov_probe::validation::ValidationStore::new(dir.path());
        let now = ov_probe::clock::now();
        store.record_at("vendor/m1", &passed(), now).unwrap();

        let first = validation_evidence(dir.path());
        assert!(first.contains_key("vendor/m1"));

        // Replace the file inside the TTL: the cached copy is what a request sees.
        let second_row = json!({"schema_version": 1, "models": {"vendor/m2": {
            "status": "passed",
            "tested_at": ov_probe::clock::iso_utc(now),
            "expires_at": ov_probe::clock::iso_utc(now + ov_probe::validation::TTL_SECS / 2.0),
            "stream": true,
            "tool_call": true,
            "tool_result": true,
            "opencode": false
        }}});
        std::fs::write(
            dir.path().join("model-validation.json"),
            second_row.to_string(),
        )
        .unwrap();
        let second = validation_evidence(dir.path());
        assert!(second.contains_key("vendor/m1"));
        assert!(!second.contains_key("vendor/m2"));
    }

    // NVIDIA NIM refuses `tools: []`; the field has to disappear before forwarding.
    #[test]
    fn empty_tools_is_dropped() {
        let mut payload = json!({"model": "m", "tools": []});
        assert!(strip_empty_tools(&mut payload));
        assert_eq!(payload, json!({"model": "m"}));
    }

    // `tool_choice` and `parallel_tool_calls` are refused without `tools`, so they go too.
    #[test]
    fn empty_tools_takes_dependent_fields_with_it() {
        let mut payload = json!({
            "model": "m",
            "messages": [],
            "tools": [],
            "tool_choice": "auto",
            "parallel_tool_calls": true
        });
        assert!(strip_empty_tools(&mut payload));
        assert_eq!(payload, json!({"model": "m", "messages": []}));
    }

    #[test]
    fn non_empty_tools_is_left_alone() {
        let original = json!({"model": "m", "tools": [{"type": "function"}]});
        let mut payload = original.clone();
        assert!(!strip_empty_tools(&mut payload));
        assert_eq!(payload, original);
    }

    #[test]
    fn tools_that_is_not_an_array_is_left_alone() {
        let original = json!({"model": "m", "tools": "x"});
        let mut payload = original.clone();
        assert!(!strip_empty_tools(&mut payload));
        assert_eq!(payload, original);
    }
}

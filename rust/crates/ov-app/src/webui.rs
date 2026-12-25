//! Dashboard routes: the static bundle (embedded at compile time) and the `/api/*`
//! surface of `webui.py`. `/api/test-model` and `/api/validate-model` are in `prober.rs`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::response::Response;
use axum::routing::{get, post};
use bytes::Bytes;
use futures_util::stream;
use ov_http::redact::mask_key;
use serde_json::{Value, json};

use crate::config;
use crate::forward::AppState;
use crate::key_probe::{self, Verdict};
use crate::proxy::json_response;

const INDEX: &[u8] = include_bytes!("../web/index.html");
const STYLES: &[u8] = include_bytes!("../web/styles.css");
const MAIN_JS: &[u8] = include_bytes!("../web/main.js");
const LOGO: &[u8] = include_bytes!("../web/logo.png");
const FAVICON: &[u8] = include_bytes!("../web/favicon.ico");

fn asset(bytes: &'static [u8], mime: &'static str) -> Response {
    let mut r = Response::new(Body::from(bytes));
    r.headers_mut()
        .insert("content-type", HeaderValue::from_static(mime));
    r
}

pub use ov_probe::validation::is_valid_model_id;

fn masked(keys: &[String]) -> Vec<String> {
    keys.iter().map(|k| mask_key(k)).collect()
}

fn save_keys(st: &AppState, keys: &[String]) -> bool {
    config::ensure_private_dir(&st.config_dir);
    let text = serde_json::to_string_pretty(keys).unwrap_or_else(|_| "[]".into());
    config::write_locked(&st.config_dir.join("keys.json"), &text).is_ok()
}

/// The dashboard sends `check: true`; scripts that only store a key keep the old behaviour.
fn wants_check(body: &Value) -> bool {
    body.get("check").and_then(Value::as_bool).unwrap_or(false)
}

fn refused_reply(provider: &str) -> Response {
    json_response(
        200,
        json!({"ok": false, "refused": true,
            "error": format!("{provider} refused this key, so it was not saved. Copy it again from your {provider} account.")}),
    )
}

fn index_of(body: &Value, len: usize) -> Result<usize, &'static str> {
    let i = body
        .get("index")
        .and_then(Value::as_i64)
        .ok_or("index required")?;
    usize::try_from(i)
        .ok()
        .filter(|i| *i < len)
        .ok_or("index out of range")
}

fn upstream_payload(st: &AppState) -> Value {
    let endpoints = st.breaker.as_dict()["endpoints"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let total = endpoints.len();
    let healthy = endpoints
        .iter()
        .filter(|endpoint| endpoint["healthy"] == json!(true))
        .count();
    let status = if total == 0 {
        "unknown"
    } else if healthy == total {
        "ok"
    } else if healthy == 0 {
        "down"
    } else {
        "degraded"
    };
    json!({"status": status, "healthy": healthy, "total": total, "endpoints": endpoints})
}

async fn status(State(st): State<Arc<AppState>>) -> Response {
    let (live, total) = st.pool.count_live();
    json_response(
        200,
        json!({"running": st.running.load(Ordering::Relaxed), "port": st.port, "keys": total,
            "total_keys": st.providers.total_keys(),
            "providers": st.providers.summaries(),
            "cooldowns": total - live.min(total), "upstream": upstream_payload(&st),
            "keys_file_differs": crate::keycheck::state_differs(&st),
            "capacity": st.capacity_json()}),
    )
}

async fn stats(State(st): State<Arc<AppState>>) -> Response {
    let views = st.pool.key_views();
    let (live, total) = st.pool.count_live();
    json_response(
        200,
        json!({
            "requests": st.requests.load(Ordering::Relaxed),
            "rotations": st.pool.rotations(),
            "success": st.success.load(Ordering::Relaxed),
            "active_index": st.pool.active_index(),
            "cooldowns": total - live.min(total),
            "total_rpm": views.iter().map(|v| v.rpm).sum::<usize>(),
            "healthy": live,
            "in_flight": views.iter().map(|v| v.in_flight).sum::<u32>(),
            "aggregate_rpm_ceiling": views.iter().map(|v| v.rpm_ceiling.unwrap_or(28)).sum::<usize>(),
            "capacity": st.capacity_json(),
        }),
    )
}

async fn keys(State(st): State<Arc<AppState>>) -> Response {
    json_response(200, json!({"keys": masked(&st.pool.keys())}))
}

async fn keys_reveal(State(st): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let keys = st.pool.keys();
    match index_of(&body, keys.len()) {
        Ok(i) => json_response(200, json!({"ok": true, "key": keys[i]})),
        Err(e) => json_response(200, json!({"ok": false, "error": e})),
    }
}

async fn keys_add(State(st): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let key = body
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    if key.is_empty() {
        return json_response(200, json!({"ok": false, "error": "key required"}));
    }
    let mut verdict = Verdict::Unknown;
    if wants_check(&body)
        && !st.pool.keys().contains(&key)
        && let Some(base) = st.breaker.candidates_or_all().first()
    {
        verdict = key_probe::check(&st.up.client, base, &key, true).await;
        if verdict == Verdict::Refused {
            return refused_reply("NVIDIA");
        }
    }
    // Read after the check: another key may have been added while the provider answered.
    let mut keys = st.pool.keys();
    if keys.contains(&key) {
        return json_response(200, json!({"ok": false, "error": "key already in pool"}));
    }
    keys.push(key);
    st.pool.set_keys(keys.clone());
    if !save_keys(&st, &keys) {
        return json_response(200, json!({"ok": false, "error": "could not save keys"}));
    }
    json_response(
        200,
        json!({"ok": true, "checked": verdict == Verdict::Accepted, "keys": masked(&keys)}),
    )
}

async fn keys_remove(State(st): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let mut keys = st.pool.keys();
    match index_of(&body, keys.len()) {
        Err(e) => json_response(200, json!({"ok": false, "error": e})),
        Ok(i) => {
            keys.remove(i);
            st.pool.set_keys(keys.clone());
            if !save_keys(&st, &keys) {
                return json_response(200, json!({"ok": false, "error": "could not save keys"}));
            }
            json_response(200, json!({"ok": true, "keys": masked(&keys)}))
        }
    }
}

fn key_stats_map(pool: &crate::pool::NativePool) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    for v in pool.key_views() {
        map.insert(
            v.index.to_string(),
            json!({
                "requests": v.requests, "success": v.success, "failed": v.failed,
                "last_served_model": v.last_served_model,
                "cooldown": if v.cooldown_remaining_s > 0.0 { (v.cooldown_remaining_s * 10.0).round() / 10.0 } else { 0.0 },
                "cooldown_reason": if v.cooldown_remaining_s > 0.0 { v.cooldown_reason.clone() } else { String::new() },
                "rpm": v.rpm, "rpm_ceiling": v.rpm_ceiling.unwrap_or(28),
                "is_valid": !v.invalid, "in_flight": v.in_flight, "consecutive_failures": v.failures,
            }),
        );
    }
    map
}

async fn keys_stats(State(st): State<Arc<AppState>>) -> Response {
    json_response(
        200,
        json!({"active_index": st.pool.active_index(), "key_stats": key_stats_map(&st.pool)}),
    )
}

async fn providers(State(st): State<Arc<AppState>>) -> Response {
    let list: Vec<Value> = st
        .providers
        .all()
        .iter()
        .map(|runtime| {
            let mut row = runtime.summary();
            if let Some(obj) = row.as_object_mut() {
                obj.insert("keys_masked".into(), json!(masked(&runtime.pool.keys())));
                obj.insert(
                    "key_stats".into(),
                    Value::Object(key_stats_map(&runtime.pool)),
                );
                obj.insert("active_index".into(), json!(runtime.pool.active_index()));
            }
            row
        })
        .collect();
    let (live, total) = st.providers.total_live();
    json_response(
        200,
        json!({
            "providers": list,
            "total_keys": st.providers.total_keys(),
            "live_keys": live,
            "healthy_keys": total,
        }),
    )
}

fn provider_target(body: &Value) -> Option<crate::providers::ProviderId> {
    let raw = body.get("provider").and_then(Value::as_str)?.trim();
    crate::providers::ProviderId::from_token(raw)
}

async fn provider_keys_add(State(st): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let Some(provider) = provider_target(&body) else {
        return json_response(200, json!({"ok": false, "error": "unknown provider"}));
    };
    if provider == crate::providers::ProviderId::Nim {
        return json_response(
            200,
            json!({"ok": false, "error": "use /api/keys/add for NVIDIA NIM keys"}),
        );
    }
    let Some(runtime) = st.providers.get(provider) else {
        return json_response(200, json!({"ok": false, "error": "unknown provider"}));
    };
    let key = body
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    if key.is_empty() {
        return json_response(200, json!({"ok": false, "error": "key required"}));
    }
    let mut verdict = Verdict::Unknown;
    if wants_check(&body) && !runtime.pool.keys().contains(&key) {
        verdict = key_probe::check(&st.up.client, &runtime.base_url, &key, false).await;
        if verdict == Verdict::Refused {
            return refused_reply(provider.label());
        }
    }
    let mut keys = runtime.pool.keys();
    if keys.contains(&key) {
        return json_response(200, json!({"ok": false, "error": "key already in pool"}));
    }
    keys.push(key);
    runtime.pool.set_keys(keys.clone());
    if ov_config_core::provider_keys::save_provider_keys(&st.config_dir, provider.id(), &keys)
        .is_err()
    {
        let mut old = keys;
        old.pop();
        runtime.pool.set_keys(old);
        return json_response(
            200,
            json!({"ok": false, "error": "could not save provider keys"}),
        );
    }
    json_response(
        200,
        json!({"ok": true, "checked": verdict == Verdict::Accepted, "provider": provider.id(),
            "keys": masked(&keys)}),
    )
}

async fn provider_keys_remove(
    State(st): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Response {
    let Some(provider) = provider_target(&body) else {
        return json_response(200, json!({"ok": false, "error": "unknown provider"}));
    };
    if provider == crate::providers::ProviderId::Nim {
        return json_response(
            200,
            json!({"ok": false, "error": "use /api/keys/remove for NVIDIA NIM keys"}),
        );
    }
    let Some(runtime) = st.providers.get(provider) else {
        return json_response(200, json!({"ok": false, "error": "unknown provider"}));
    };
    let mut keys = runtime.pool.keys();
    match index_of(&body, keys.len()) {
        Err(e) => json_response(200, json!({"ok": false, "error": e})),
        Ok(i) => {
            keys.remove(i);
            runtime.pool.set_keys(keys.clone());
            if ov_config_core::provider_keys::save_provider_keys(
                &st.config_dir,
                provider.id(),
                &keys,
            )
            .is_err()
            {
                return json_response(
                    200,
                    json!({"ok": false, "error": "could not save provider keys"}),
                );
            }
            json_response(
                200,
                json!({"ok": true, "provider": provider.id(), "keys": masked(&keys)}),
            )
        }
    }
}

async fn model_get(State(st): State<Arc<AppState>>) -> Response {
    let m = st
        .active_model
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default();
    json_response(200, json!({"model": m}))
}

async fn model_set(State(st): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let Some(raw) = body.get("model").map(|m| m.as_str()).unwrap_or(Some("")) else {
        return json_response(200, json!({"ok": false, "error": "model must be a string"}));
    };
    let m = raw.trim();
    if !m.is_empty() && !is_valid_model_id(m) {
        return json_response(200, json!({"ok": false, "error": "invalid model id"}));
    }
    if let Ok(mut a) = st.active_model.lock() {
        *a = m.to_string();
    }
    config::ensure_private_dir(&st.config_dir);
    let _ = config::write_private(&st.config_dir.join("active_model"), m);
    json_response(200, json!({"ok": true, "model": m}))
}

async fn presets_get(State(st): State<Arc<AppState>>) -> Response {
    let list: Vec<String> = std::fs::read_to_string(st.config_dir.join("presets.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default();
    json_response(200, json!({"presets": list}))
}

async fn presets_set(State(st): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let Some(raw) = body.get("presets").and_then(Value::as_array) else {
        return json_response(200, json!({"ok": false, "error": "presets must be a list"}));
    };
    let ok: Vec<String> = raw
        .iter()
        .filter_map(|m| {
            m.as_str()
                .filter(|s| is_valid_model_id(s))
                .map(str::to_string)
        })
        .collect();
    if ok.len() != raw.len() {
        return json_response(
            200,
            json!({"ok": false, "error": "invalid model id in presets"}),
        );
    }
    config::ensure_private_dir(&st.config_dir);
    let text = serde_json::to_string_pretty(&ok).unwrap_or_else(|_| "[]".into());
    let _ = config::write_private(&st.config_dir.join("presets.json"), &text);
    json_response(200, json!({"ok": true}))
}

async fn model_health(State(st): State<Arc<AppState>>) -> Response {
    let mut map: serde_json::Map<String, Value> = st.pool.model_health().into_iter().collect();
    for runtime in st.providers.all() {
        if runtime.id != crate::providers::ProviderId::Nim {
            for (model, row) in runtime.pool.model_health() {
                map.insert(model, row);
            }
        }
    }
    json_response(200, Value::Object(map))
}

/// Bundled provider logos, family to URL, for clients that list models
/// outside the `/v1/models` payload.
async fn logos_index() -> Response {
    let map: serde_json::Map<String, Value> = crate::logos::catalog()
        .into_iter()
        .map(|(family, url)| (family.to_string(), Value::String(url)))
        .collect();
    let mut out = serde_json::Map::new();
    out.insert("logos".to_string(), Value::Object(map));
    json_response(200, Value::Object(out))
}

/// Same catalog as `/api/logos`, served from the public logo path so that
/// other origin sidecars (the Team board runs on another port) can read it.
/// Only file names are exposed: the images themselves are public on loopback.
async fn logos_catalog_json() -> Response {
    let map: serde_json::Map<String, Value> = crate::logos::catalog()
        .into_iter()
        .map(|(family, url)| (family.to_string(), Value::String(url)))
        .collect();
    let body = serde_json::to_string(&Value::Object(map)).unwrap_or_else(|_| "{}".into());
    Response::builder()
        .status(200)
        .header("content-type", "application/json")
        .header("access-control-allow-origin", "*")
        .body(body.into())
        .unwrap_or_else(|_| Response::new("{}".into()))
}

/// Antigravity model list scope: favorites only, or the full catalog.
async fn cloudcode_scope_get(State(st): State<Arc<AppState>>) -> Response {
    let only = std::fs::read_to_string(st.config_dir.join("cloudcode_scope.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("only_favorites").and_then(Value::as_bool))
        .unwrap_or(false);
    json_response(200, json!({"only_favorites": only}))
}

async fn cloudcode_scope_set(State(st): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let only = body
        .get("only_favorites")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    config::ensure_private_dir(&st.config_dir);
    let text = serde_json::to_string_pretty(&json!({"only_favorites": only}))
        .unwrap_or_else(|_| "{}".into());
    let _ = config::write_private(&st.config_dir.join("cloudcode_scope.json"), &text);
    json_response(200, json!({"ok": true, "only_favorites": only}))
}

async fn stop(State(st): State<Arc<AppState>>) -> Response {
    st.running.store(false, Ordering::Relaxed);
    json_response(200, json!({"ok": true, "status": "stopped"}))
}

async fn start(State(st): State<Arc<AppState>>) -> Response {
    st.running.store(true, Ordering::Relaxed);
    json_response(200, json!({"ok": true, "status": "running"}))
}

/// The foreground owner polls `restart_requested`; the dashboard only asks.
async fn restart(State(st): State<Arc<AppState>>) -> Response {
    if !st.owner_present.load(Ordering::Relaxed) {
        return json_response(
            409,
            json!({"ok": false, "error": "restart requires the foreground process owner"}),
        );
    }
    st.restart_requested.store(true, Ordering::Relaxed);
    json_response(200, json!({"ok": true, "restarting": true}))
}

fn active(st: &AppState) -> String {
    st.active_model
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default()
}

/// `GET` of one of the three `model_options.json` settings (`webui.py:253-345`).
fn setting_get(st: &AppState, key: &str, field: &str, default: &str) -> Response {
    let model = active(st);
    let opts = crate::model_options::load(&st.config_dir);
    let (value, inherited) = crate::model_options::read_setting(&opts, &model, key, default);
    json_response(
        200,
        json!({"model": model, field: value, "inherited": inherited}),
    )
}

#[allow(clippy::too_many_arguments)]
/// `POST`: validates the value, writes `model_options.json`, logs the change.
fn setting_set(
    st: &AppState,
    body: &Bytes,
    key: &str,
    field: &str,
    default: &str,
    allowed: &[&str],
    auto_value: &str,
    message: &str,
) -> Response {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let value = v.get(field).and_then(Value::as_str).unwrap_or(default);
    if !allowed.contains(&value) {
        return json_response(200, json!({"ok": false, "error": message}));
    }
    let model = v
        .get("model")
        .and_then(Value::as_str)
        .map_or_else(|| active(st), str::to_string);
    if crate::model_options::write_setting(&st.config_dir, &model, key, value, auto_value).is_err()
    {
        return json_response(
            200,
            json!({"ok": false, "error": "could not save model_options.json"}),
        );
    }
    let scope = if model.is_empty() {
        "all models"
    } else {
        &model
    };
    st.log(&format!("◆ {key}={value} for {scope}"));
    let opts = crate::model_options::load(&st.config_dir);
    let (effective, _) = crate::model_options::read_setting(&opts, &model, key, default);
    json_response(200, json!({"ok": true, "model": model, field: effective}))
}

async fn thinking_get(State(st): State<Arc<AppState>>) -> Response {
    setting_get(&st, "thinking", "mode", "auto")
}

async fn thinking_set(State(st): State<Arc<AppState>>, body: Bytes) -> Response {
    setting_set(
        &st,
        &body,
        "thinking",
        "mode",
        "auto",
        &["auto", "on", "off"],
        "auto",
        "mode must be auto, on or off",
    )
}

async fn effort_get(State(st): State<Arc<AppState>>) -> Response {
    setting_get(&st, "reasoning_effort", "effort", "auto")
}

async fn effort_set(State(st): State<Arc<AppState>>, body: Bytes) -> Response {
    setting_set(
        &st,
        &body,
        "reasoning_effort",
        "effort",
        "auto",
        &["auto", "low", "medium", "high", "max"],
        "auto",
        "effort must be auto, low, medium, high or max",
    )
}

async fn fallback_get(State(st): State<Arc<AppState>>) -> Response {
    setting_get(&st, "fallback", "fallback", "off")
}

async fn fallback_set(State(st): State<Arc<AppState>>, body: Bytes) -> Response {
    setting_set(
        &st,
        &body,
        "fallback",
        "fallback",
        "off",
        &["off", "on", "auto"],
        "auto",
        "fallback must be off, on or auto",
    )
}

/// Live log stream: history first, then new events; a heartbeat comment every 2 s.
async fn logs_stream(State(st): State<Arc<AppState>>) -> Response {
    let body = Body::from_stream(stream::unfold(
        (st, 0u64, true),
        |(st, last, first)| async move {
            if !first {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            let events = st.logs.since(last);
            let last = events.last().map_or(last, |e| e.id);
            let mut out = String::new();
            for e in &events {
                out.push_str(&format!(
                    "data: {}\n\n",
                    json!({"id": e.id, "msg": e.msg, "timestamp": e.timestamp})
                ));
            }
            if events.is_empty() {
                out.push_str(": heartbeat\n\n");
            }
            Some((
                Ok::<Bytes, std::io::Error>(Bytes::from(out)),
                (st, last, false),
            ))
        },
    ));
    let mut r = Response::new(body);
    r.headers_mut().insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    r.headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-cache"));
    r
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/",
            get(|| async { asset(INDEX, "text/html; charset=utf-8") }),
        )
        .route("/styles.css", get(|| async { asset(STYLES, "text/css") }))
        .route(
            "/main.js",
            get(|| async { asset(MAIN_JS, "text/javascript") }),
        )
        .route("/logo.png", get(|| async { asset(LOGO, "image/png") }))
        .route("/logos/{file}", get(crate::logos::serve))
        .route("/logos/catalog.json", get(logos_catalog_json))
        .route(
            "/favicon.ico",
            get(|| async { asset(FAVICON, "image/x-icon") }),
        )
        .route("/api/status", get(status))
        .route("/api/stats", get(stats))
        .route("/api/keys", get(keys))
        .route("/api/keys/reveal", post(keys_reveal))
        .route("/api/keys/add", post(keys_add))
        .route("/api/keys/remove", post(keys_remove))
        .route("/api/keys/stats", get(keys_stats))
        .route("/api/model", get(model_get).post(model_set))
        .route("/api/presets", get(presets_get).post(presets_set))
        .route(
            "/api/cloudcode-scope",
            get(cloudcode_scope_get).post(cloudcode_scope_set),
        )
        .route("/api/logos", get(logos_index))
        .route("/api/model-health", get(model_health))
        .route("/api/providers", get(providers))
        .route("/api/provider-keys/add", post(provider_keys_add))
        .route("/api/provider-keys/remove", post(provider_keys_remove))
        .route("/api/stop", post(stop))
        .route("/api/start", post(start))
        .route("/api/restart", post(restart))
        .route("/api/thinking", get(thinking_get).post(thinking_set))
        .route("/api/reasoning-effort", get(effort_get).post(effort_set))
        .route("/api/fallback", get(fallback_get).post(fallback_set))
        .route("/api/test-model", post(crate::prober::test_model))
        .route("/api/validate-model", post(crate::prober::validate_model))
        .route("/api/logs/stream", get(logs_stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_payload_reports_breaker_state_honestly() {
        let dir = tempfile::tempdir().unwrap();
        let st = crate::app::build_with(dir.path(), 1919, false, dir.path().join("data"))
            .unwrap()
            .state;
        assert_eq!(upstream_payload(&st)["status"], json!("ok"));
        st.breaker
            .mark_failure("https://integrate.api.nvidia.com/v1/chat/completions");
        let down = upstream_payload(&st);
        assert_eq!(down["status"], json!("down"));
        assert_eq!(down["healthy"], json!(0));
        assert_eq!(down["total"], json!(1));
    }

    #[test]
    fn model_id_rule_matches_config_py() {
        assert!(is_valid_model_id("nvidia/nemotron-3.5-bolt-e4b"));
        assert!(!is_valid_model_id(""));
        assert!(!is_valid_model_id("/leading"));
        assert!(!is_valid_model_id("has space"));
        assert!(!is_valid_model_id(&"a".repeat(129)));
        assert!(is_valid_model_id(&"a".repeat(128)));
    }

    #[test]
    fn index_validation() {
        assert_eq!(index_of(&json!({"index": 1}), 2), Ok(1));
        assert_eq!(index_of(&json!({"index": 2}), 2), Err("index out of range"));
        assert_eq!(
            index_of(&json!({"index": -1}), 2),
            Err("index out of range")
        );
        assert_eq!(index_of(&json!({}), 2), Err("index required"));
    }
}

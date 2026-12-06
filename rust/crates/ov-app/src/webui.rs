//! Dashboard routes: the static bundle (embedded at compile time) and the `/api/*`
//! surface of `webui.py` that does not need model options or a live probe.
//!
//! Not ported yet: `/api/thinking`, `/api/reasoning-effort`, `/api/fallback` (they
//! need `model_options.json`) and `/api/test-model` (needs the prober). The first
//! three answer with their defaults on GET and a clear error on POST.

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
use crate::proxy::json_response;

const INDEX: &[u8] = include_bytes!("../../../../openvidia/web/index.html");
const STYLES: &[u8] = include_bytes!("../../../../openvidia/web/styles.css");
const MAIN_JS: &[u8] = include_bytes!("../../../../openvidia/web/main.js");
const LOGO: &[u8] = include_bytes!("../../../../openvidia/web/logo.png");
const FAVICON: &[u8] = include_bytes!("../../../../openvidia/web/favicon.ico");

fn asset(bytes: &'static [u8], mime: &'static str) -> Response {
    let mut r = Response::new(Body::from(bytes));
    r.headers_mut()
        .insert("content-type", HeaderValue::from_static(mime));
    r
}

/// `^[A-Za-z0-9][A-Za-z0-9._/-]{0,127}$`
pub fn is_valid_model_id(s: &str) -> bool {
    let mut it = s.chars();
    matches!(it.next(), Some(c) if c.is_ascii_alphanumeric())
        && s.chars().count() <= 128
        && it.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
}

fn masked(keys: &[String]) -> Vec<String> {
    keys.iter().map(|k| mask_key(k)).collect()
}

fn save_keys(st: &AppState, keys: &[String]) -> bool {
    config::ensure_private_dir(&st.config_dir);
    let text = serde_json::to_string_pretty(keys).unwrap_or_else(|_| "[]".into());
    config::write_private(&st.config_dir.join("keys.json"), &text).is_ok()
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

async fn status(State(st): State<Arc<AppState>>) -> Response {
    let (live, total) = st.pool.count_live();
    json_response(
        200,
        json!({"running": st.running.load(Ordering::Relaxed), "port": st.port, "keys": total,
            "cooldowns": total - live.min(total), "upstream": {}}),
    )
}

async fn stats(State(st): State<Arc<AppState>>) -> Response {
    let views = st.pool.key_views();
    let (live, total) = st.pool.count_live();
    json_response(
        200,
        json!({
            "requests": st.requests.load(Ordering::Relaxed),
            "rotations": 0,
            "success": st.success.load(Ordering::Relaxed),
            "active_index": 0,
            "cooldowns": total - live.min(total),
            "total_rpm": views.iter().map(|v| v.rpm).sum::<usize>(),
            "healthy": live,
            "in_flight": views.iter().map(|v| v.in_flight).sum::<u32>(),
            "aggregate_rpm_ceiling": views.iter().map(|v| v.rpm_ceiling.unwrap_or(28)).sum::<usize>(),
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
    let mut keys = st.pool.keys();
    if keys.contains(&key) {
        return json_response(200, json!({"ok": false, "error": "key already in pool"}));
    }
    keys.push(key);
    st.pool.set_keys(keys.clone());
    if !save_keys(&st, &keys) {
        return json_response(200, json!({"ok": false, "error": "could not save keys"}));
    }
    json_response(200, json!({"ok": true, "keys": masked(&keys)}))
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

async fn keys_stats(State(st): State<Arc<AppState>>) -> Response {
    let mut map = serde_json::Map::new();
    for v in st.pool.key_views() {
        map.insert(
            v.index.to_string(),
            json!({
                "requests": v.requests, "success": v.success, "failed": v.failed,
                "cooldown": if v.cooldown_remaining_s > 0.0 { (v.cooldown_remaining_s * 10.0).round() / 10.0 } else { 0.0 },
                "cooldown_reason": if v.cooldown_remaining_s > 0.0 { v.cooldown_reason.clone() } else { String::new() },
                "rpm": v.rpm, "rpm_ceiling": v.rpm_ceiling.unwrap_or(28),
                "is_valid": true, "in_flight": v.in_flight, "consecutive_failures": v.failures,
            }),
        );
    }
    json_response(200, json!({"active_index": 0, "key_stats": map}))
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
    let mut map = serde_json::Map::new();
    for (m, requests, success) in st.pool.model_stats() {
        map.insert(
            m.clone(),
            json!({"requests": requests, "success": success, "median_ttft_s": st.pool.model_ttft_p50(&m),
                "circuit_open": st.pool.is_model_circuit_open(&m)}),
        );
    }
    json_response(200, Value::Object(map))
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

async fn not_available() -> Response {
    json_response(
        200,
        json!({"ok": false, "error": "not available in this build"}),
    )
}

async fn thinking_default(State(st): State<Arc<AppState>>) -> Response {
    let m = st
        .active_model
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default();
    json_response(200, json!({"model": m, "mode": "auto", "inherited": true}))
}

async fn effort_default(State(st): State<Arc<AppState>>) -> Response {
    let m = st
        .active_model
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default();
    json_response(
        200,
        json!({"model": m, "effort": "auto", "inherited": true}),
    )
}

async fn fallback_default(State(st): State<Arc<AppState>>) -> Response {
    let m = st
        .active_model
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default();
    json_response(
        200,
        json!({"model": m, "fallback": "off", "inherited": true}),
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
        .route("/api/model-health", get(model_health))
        .route("/api/stop", post(stop))
        .route("/api/start", post(start))
        .route("/api/restart", post(restart))
        .route("/api/thinking", get(thinking_default).post(not_available))
        .route(
            "/api/reasoning-effort",
            get(effort_default).post(not_available),
        )
        .route("/api/fallback", get(fallback_default).post(not_available))
        .route("/api/test-model", post(not_available))
        .route("/api/logs/stream", get(logs_stream))
}

#[cfg(test)]
mod tests {
    use super::*;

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

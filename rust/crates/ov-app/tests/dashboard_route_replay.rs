//! Dashboard route replay: token, origin, keys, model, presets, settings,
//! health, lifecycle and the log stream. Derived from `tests/test_security.py`,
//! `tests/test_lifecycle.py` and the route contract in `webui.py`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use ov_app::app::{Built, build_with};
use ov_http::breaker::BreakerState;
use ov_rotation::engine::{KeyPool, ModelResult};
use serde_json::{Value, json};
use tower::ServiceExt;

const KEY_A: &str = "nvapi-aaaaaaaaaaaaaaaaaaaa";
const KEY_B: &str = "nvapi-bbbbbbbbbbbbbbbbbbbb";

struct Env {
    _dir: tempfile::TempDir,
    _data: tempfile::TempDir,
    built: Built,
    token: String,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("keys.json"),
        json!([KEY_A, KEY_B]).to_string(),
    )
    .unwrap();
    let built = build_with(dir.path(), 1919, false, data.path().to_path_buf()).unwrap();
    let token = std::fs::read_to_string(built.token_path.clone()).unwrap();
    Env {
        _dir: dir,
        _data: data,
        built,
        token: token.trim().to_string(),
    }
}

struct Call<'a> {
    app: &'a Router,
    method: &'a str,
    uri: &'a str,
    token: Option<&'a str>,
    origin: Option<&'a str>,
    host: Option<&'a str>,
    body: &'a str,
}

impl<'a> Call<'a> {
    fn new(app: &'a Router, method: &'a str, uri: &'a str) -> Self {
        Self {
            app,
            method,
            uri,
            token: None,
            origin: None,
            host: None,
            body: "",
        }
    }

    fn token(mut self, token: &'a str) -> Self {
        self.token = Some(token);
        self
    }

    fn origin(mut self, origin: &'a str) -> Self {
        self.origin = Some(origin);
        self
    }

    fn host(mut self, host: &'a str) -> Self {
        self.host = Some(host);
        self
    }

    fn body(mut self, body: &'a str) -> Self {
        self.body = body;
        self
    }

    async fn send(self) -> (u16, String) {
        let mut b = Request::builder()
            .method(self.method)
            .uri(self.uri)
            .header("host", self.host.unwrap_or("localhost:1919"));
        if let Some(t) = self.token {
            b = b.header("x-openvidia-token", t);
        }
        if let Some(o) = self.origin {
            b = b.header("origin", o);
        }
        if !self.body.is_empty() {
            b = b.header("content-type", "application/json");
        }
        let resp = self
            .app
            .clone()
            .oneshot(b.body(Body::from(self.body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn json(self) -> (u16, Value) {
        let (status, body) = self.send().await;
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }
}

fn get<'a>(e: &'a Env, uri: &'a str) -> Call<'a> {
    Call::new(&e.built.router, "GET", uri).token(&e.token)
}

fn post<'a>(e: &'a Env, uri: &'a str, body: &'a str) -> Call<'a> {
    Call::new(&e.built.router, "POST", uri)
        .token(&e.token)
        .body(body)
}

// test_security.py: the token gate, the origin and host checks, the query token.
#[tokio::test]
async fn token_origin_and_host_are_enforced() {
    let e = env();
    assert_eq!(
        Call::new(&e.built.router, "GET", "/api/status")
            .send()
            .await
            .0,
        401
    );
    assert_eq!(
        Call::new(&e.built.router, "GET", "/api/status")
            .token("wrong")
            .send()
            .await
            .0,
        401
    );
    assert_eq!(get(&e, "/api/status").send().await.0, 200);
    assert_eq!(
        get(&e, "/api/status")
            .origin("http://evil.example")
            .send()
            .await
            .0,
        403
    );
    assert_eq!(
        get(&e, "/api/status").host("evil.example").send().await.0,
        403
    );
    let query = format!("/api/status?token={}", e.token);
    assert_eq!(
        Call::new(&e.built.router, "GET", &query).send().await.0,
        200
    );
    // The proxy routes stay open; the page is public and never carries the token.
    let (status, page) = Call::new(&e.built.router, "GET", "/").send().await;
    assert_eq!(status, 200);
    assert!(!page.contains(&e.token));
    assert!(page.contains("<html"));
}

#[tokio::test]
async fn removed_and_guarded_edges_stay_closed() {
    let e = env();
    // test_security.py: POST /api/keys (full overwrite) is gone.
    let (status, _) = Call::new(&e.built.router, "POST", "/api/keys")
        .token(&e.token)
        .body(r#"{"keys":["attacker-key"]}"#)
        .send()
        .await;
    assert_eq!(status, 405);
    let keys = std::fs::read_to_string(e.built.state.config_dir.join("keys.json")).unwrap();
    assert!(!keys.contains("attacker-key"));

    // The dashboard origin and origin-less clients (curl, CLIs) are allowed.
    assert_eq!(
        get(&e, "/api/keys")
            .origin("http://localhost:1919")
            .send()
            .await
            .0,
        200
    );
    assert_eq!(get(&e, "/api/keys").send().await.0, 200);

    // Destructive routes reject a foreign origin before doing anything.
    for path in [
        "/api/keys/remove",
        "/api/keys/add",
        "/api/keys/reveal",
        "/api/restart",
    ] {
        let (status, _) = post(&e, path, r#"{"index":0}"#)
            .origin("https://evil.example")
            .send()
            .await;
        assert_eq!(status, 403, "{path}");
    }

    // Lifecycle and ops routes need the token even with a localhost host.
    for path in ["/api/stop", "/api/start", "/api/restart"] {
        let (status, _) = Call::new(&e.built.router, "POST", path)
            .host("localhost:1919")
            .send()
            .await;
        assert_eq!(status, 401, "{path}");
    }
    for path in ["/ops/keys", "/ops/health"] {
        let (status, _) = Call::new(&e.built.router, "GET", path)
            .host("localhost:1919")
            .send()
            .await;
        assert_eq!(status, 401, "{path}");
        assert_eq!(get(&e, path).send().await.0, 200, "{path}");
    }

    // CORS never answers the wildcard, even for the dashboard's own origin.
    let resp = e
        .built
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/keys")
                .header("host", "localhost:1919")
                .header("x-openvidia-token", &e.token)
                .header("origin", "http://localhost:1919")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_ne!(
        resp.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
}

#[tokio::test]
async fn static_assets_are_served_with_their_types() {
    let e = env();
    for (uri, kind) in [
        ("/main.js", "javascript"),
        ("/styles.css", "css"),
        ("/logo.png", "png"),
        ("/favicon.ico", "icon"),
    ] {
        let resp = e
            .built
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("host", "localhost:1919")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{uri}");
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(content_type.contains(kind), "{uri}: {content_type}");
    }
}

// test_security.py: masked on the list, cleartext only one at a time on reveal.
#[tokio::test]
async fn keys_are_masked_revealed_and_edited() {
    let e = env();
    let (_, body) = get(&e, "/api/keys").json().await;
    assert_eq!(body["keys"][0], json!("nvapi…aaaa"));
    assert!(!body.to_string().contains(KEY_A));

    let (_, reveal) = post(&e, "/api/keys/reveal", r#"{"index":1}"#).json().await;
    assert_eq!(reveal, json!({"ok": true, "key": KEY_B}));
    for bad in [
        r#"{}"#,
        r#"{"index":"1"}"#,
        r#"{"index":99}"#,
        r#"{"index":-1}"#,
    ] {
        let (_, out) = post(&e, "/api/keys/reveal", bad).json().await;
        assert_eq!(out["ok"], json!(false), "{bad}");
    }

    let (_, dup) = post(&e, "/api/keys/add", &json!({"key": KEY_A}).to_string())
        .json()
        .await;
    assert_eq!(dup["error"], json!("key already in pool"));
    let (_, empty) = post(&e, "/api/keys/add", r#"{"key":"  "}"#).json().await;
    assert_eq!(empty["error"], json!("key required"));
    let (_, added) = post(
        &e,
        "/api/keys/add",
        r#"{"key":"nvapi-cccccccccccccccccccc"}"#,
    )
    .json()
    .await;
    assert_eq!(added["ok"], json!(true));
    assert_eq!(added["keys"].as_array().map(Vec::len), Some(3));
    let (_, removed) = post(&e, "/api/keys/remove", r#"{"index":1}"#).json().await;
    assert_eq!(removed["keys"].as_array().map(Vec::len), Some(2));
    assert!(
        std::fs::read_to_string(e.built.state.config_dir.join("keys.json"))
            .unwrap()
            .contains("nvapi-cccccccccccccccccccc")
    );
}

#[tokio::test]
async fn model_and_presets_round_trip_and_validate() {
    let e = env();
    let (_, bad) = post(&e, "/api/model", r#"{"model":"bad id <x>"}"#)
        .json()
        .await;
    assert_eq!(bad["error"], json!("invalid model id"));
    let (_, ok) = post(&e, "/api/model", r#"{"model":"vendor/current"}"#)
        .json()
        .await;
    assert_eq!(ok["ok"], json!(true));
    let (_, got) = get(&e, "/api/model").json().await;
    assert_eq!(got["model"], json!("vendor/current"));
    assert_eq!(
        std::fs::read_to_string(e.built.state.config_dir.join("active_model")).unwrap(),
        "vendor/current"
    );

    let (_, markup) = post(&e, "/api/presets", r#"{"presets":["<script>"]}"#)
        .json()
        .await;
    assert_eq!(markup["ok"], json!(false));
    let (_, saved) = post(
        &e,
        "/api/presets",
        r#"{"presets":["vendor/one","vendor/two"]}"#,
    )
    .json()
    .await;
    assert_eq!(saved["ok"], json!(true));
    let (_, list) = get(&e, "/api/presets").json().await;
    assert_eq!(list["presets"], json!(["vendor/one", "vendor/two"]));
}

#[tokio::test]
async fn thinking_effort_and_fallback_follow_the_active_model() {
    let e = env();
    let _ = post(&e, "/api/model", r#"{"model":"vendor/current"}"#)
        .send()
        .await;

    let (_, t0) = get(&e, "/api/thinking").json().await;
    assert_eq!(t0["mode"], json!("auto"));
    assert_eq!(t0["inherited"], json!(true));
    let (_, bad) = post(&e, "/api/thinking", r#"{"mode":"sometimes"}"#)
        .json()
        .await;
    assert_eq!(bad["ok"], json!(false));
    let (_, set) = post(&e, "/api/thinking", r#"{"mode":"off"}"#).json().await;
    assert_eq!(set["ok"], json!(true));
    let (_, t1) = get(&e, "/api/thinking").json().await;
    assert_eq!(t1["mode"], json!("off"));
    assert_eq!(t1["inherited"], json!(false));
    let (_, back) = post(&e, "/api/thinking", r#"{"mode":"auto"}"#).json().await;
    assert_eq!(back["ok"], json!(true));
    let (_, t2) = get(&e, "/api/thinking").json().await;
    assert_eq!(t2["mode"], json!("auto"));
    assert_eq!(t2["inherited"], json!(true));

    let (_, f0) = get(&e, "/api/fallback").json().await;
    assert_eq!(f0["fallback"], json!("off"));
    let (_, fset) = post(&e, "/api/fallback", r#"{"fallback":"on"}"#)
        .json()
        .await;
    assert_eq!(fset["ok"], json!(true));
    let (_, f1) = get(&e, "/api/fallback").json().await;
    assert_eq!(f1["fallback"], json!("on"));

    let (_, eset) = post(&e, "/api/reasoning-effort", r#"{"effort":"low"}"#)
        .json()
        .await;
    assert_eq!(eset["ok"], json!(true));
    let (_, e1) = get(&e, "/api/reasoning-effort").json().await;
    assert_eq!(e1["effort"], json!("low"));
    assert_eq!(e1["inherited"], json!(false));

    let (_, max) = post(&e, "/api/reasoning-effort", r#"{"effort":"max"}"#)
        .json()
        .await;
    assert_eq!(max["ok"], json!(true));
    let (_, e2) = get(&e, "/api/reasoning-effort").json().await;
    assert_eq!(e2["effort"], json!("max"));

    let (_, kimi_default) = post(
        &e,
        "/api/reasoning-effort",
        r#"{"model":"moonshotai/kimi-k3.1-pro","effort":"auto"}"#,
    )
    .json()
    .await;
    assert_eq!(kimi_default["ok"], json!(true));
    assert_eq!(kimi_default["effort"], json!("max"));
}

#[tokio::test]
async fn health_stats_and_lifecycle_track_the_pool() {
    let e = env();
    let (_, status) = get(&e, "/api/status").json().await;
    assert_eq!(status["running"], json!(true));
    assert_eq!(status["keys"], json!(2));
    let (_, stats) = get(&e, "/api/stats").json().await;
    assert_eq!(stats["healthy"], json!(2));
    assert_eq!(stats["in_flight"], json!(0));
    assert_eq!(stats["rotations"], json!(0));
    assert_eq!(stats["active_index"], Value::Null);

    // The measured values change together: one request moved from one key to
    // another, and the last served model belongs to the second key.
    e.built.state.pool.record_request(KEY_A);
    e.built.state.pool.record_rotation();
    e.built.state.pool.record_request(KEY_B);
    e.built
        .state
        .pool
        .record_key_model_result(KEY_B, "vendor/current", true, Some(0.2));
    let (_, stats) = get(&e, "/api/stats").json().await;
    assert_eq!(stats["rotations"], json!(1));
    assert_eq!(stats["active_index"], json!(1));
    let (_, keys) = get(&e, "/api/keys/stats").json().await;
    assert_eq!(keys["active_index"], json!(1));
    assert_eq!(
        keys["key_stats"]["1"]["last_served_model"],
        json!("vendor/current")
    );

    // Upstream health is the endpoint breaker's real state, not an empty object.
    let (_, status) = get(&e, "/api/status").json().await;
    assert_eq!(status["upstream"]["status"], json!("ok"));
    assert_eq!(status["upstream"]["healthy"], json!(1));
    assert_eq!(status["upstream"]["endpoints"][0]["healthy"], json!(true));
    e.built
        .state
        .breaker
        .mark_failure("https://integrate.api.nvidia.com/v1/chat/completions");
    let (_, status) = get(&e, "/api/status").json().await;
    assert_eq!(status["upstream"]["status"], json!("down"));
    assert_eq!(status["upstream"]["healthy"], json!(0));
    assert_eq!(status["upstream"]["endpoints"][0]["healthy"], json!(false));
    assert_eq!(
        e.built
            .state
            .breaker
            .state("https://integrate.api.nvidia.com/v1/"),
        Some(BreakerState::Open)
    );

    e.built.state.pool.record_model_result(
        "vendor/failing",
        ModelResult {
            status: 503,
            ..ModelResult::default()
        },
    );
    let (_, health) = get(&e, "/api/model-health").json().await;
    assert_eq!(health["vendor/failing"]["gateway_timeouts"], json!(1));

    let (_, stopped) = post(&e, "/api/stop", "").json().await;
    assert_eq!(stopped["status"], json!("stopped"));
    assert_eq!(get(&e, "/ready").send().await.0, 503);
    let (_, started) = post(&e, "/api/start", "").json().await;
    assert_eq!(started["status"], json!("running"));
    assert_eq!(get(&e, "/ready").send().await.0, 200);
}

#[tokio::test]
async fn probes_refuse_bad_input_without_touching_the_network() {
    let e = env();
    assert_eq!(
        post(&e, "/api/test-model", r#"{"model":"bad id"}"#)
            .send()
            .await
            .0,
        400
    );
    assert_eq!(
        post(&e, "/api/validate-model", r#"{"model":"bad"}"#)
            .send()
            .await
            .0,
        400
    );
    let guard = e.built.state.probe_lock.try_lock().unwrap();
    assert_eq!(
        post(&e, "/api/validate-model", r#"{"model":"vendor/current"}"#)
            .send()
            .await
            .0,
        409
    );
    drop(guard);
}

// The stream starts with the history or a heartbeat, then keeps the connection.
#[tokio::test]
async fn the_log_stream_starts_immediately() {
    let e = env();
    let resp = e
        .built
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/logs/stream")
                .header("host", "localhost:1919")
                .header("x-openvidia-token", e.token.clone())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    let mut body = resp.into_body();
    let frame = tokio::time::timeout(std::time::Duration::from_secs(1), body.frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let data = frame.into_data().unwrap_or_default();
    let text = String::from_utf8_lossy(&data);
    assert!(
        text.starts_with(": heartbeat") || text.starts_with("data: "),
        "{text}"
    );
}

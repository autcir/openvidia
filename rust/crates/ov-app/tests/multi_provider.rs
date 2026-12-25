//! Multi-provider replay: prefixed routing, per-provider pools and catalogs,
//! merged `/v1/models`, provider ops endpoints and explicit cross-provider
//! failover. Upstreams are wiremock servers; every directory is temporary.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request};
use http_body_util::BodyExt;
use ov_app::app::{Built, build_with_catalog};
use ov_app::catalog::BuildCatalog;
use ov_app::providers::ProviderId;
use ov_rotation::engine::{KeyPool, ModelResult};
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Env {
    _dir: tempfile::TempDir,
    _data: tempfile::TempDir,
    built: Built,
    token: String,
    nim: MockServer,
    tkr: MockServer,
    opr: MockServer,
}

async fn env(nim_keys: &str, provider_keys: Value) -> Env {
    let nim = MockServer::start().await;
    let tkr = MockServer::start().await;
    let opr = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keys.json"), nim_keys).unwrap();
    std::fs::write(
        dir.path().join("provider-keys.json"),
        provider_keys.to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("endpoints.json"),
        json!({"endpoints": [format!("{}/v1", nim.uri())]}).to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("provider-endpoints.json"),
        json!({
            "tokenrouter": format!("{}/v1", tkr.uri()),
            "openrouter": format!("{}/v1", opr.uri()),
        })
        .to_string(),
    )
    .unwrap();
    let dir_path = dir.path().to_path_buf();
    let catalog = BuildCatalog::offline(&dir_path);
    let built =
        build_with_catalog(&dir_path, 1919, false, data.path().to_path_buf(), catalog).unwrap();
    let token = std::fs::read_to_string(&built.token_path)
        .unwrap()
        .trim()
        .to_string();
    Env {
        _dir: dir,
        _data: data,
        built,
        token,
        nim,
        tkr,
        opr,
    }
}

fn chat_ok(model: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "model": model,
        "choices": [{"index": 0, "finish_reason": "stop",
                     "message": {"role": "assistant", "content": "hello"}}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}
    }))
}

async fn post(app: &Router, uri: &str, body: Value, strict: bool) -> (u16, HeaderMap, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "localhost:1919")
        .header("content-type", "application/json");
    if strict {
        builder = builder.header("x-openvidia-strict-model", "1");
    }
    let req = builder.body(Body::from(body.to_string())).unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, value)
}

async fn get_guarded(app: &Router, uri: &str, token: &str) -> (u16, Value) {
    let req = Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", "localhost:1919")
        .header(ov_app::guard::TOKEN_HEADER, token)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn post_guarded(app: &Router, uri: &str, token: &str, body: Value) -> (u16, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "localhost:1919")
        .header("content-type", "application/json")
        .header(ov_app::guard::TOKEN_HEADER, token)
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get_models(app: &Router) -> (u16, Value) {
    let req = Request::builder()
        .method("GET")
        .uri("/v1/models")
        .header("host", "localhost:1919")
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn ids(body: &Value) -> Vec<String> {
    body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn prefixed_chat_uses_the_provider_pool_and_strips_only_the_prefix() {
    let e = env(
        r#"["nvapi-test-key"]"#,
        json!({"tokenrouter": ["tkr-key-secret"]}),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer tkr-key-secret"))
        .and(body_partial_json(json!({
            "model": "deepseek/deepseek-v4.1-flash-1214-free"
        })))
        .respond_with(chat_ok("deepseek/deepseek-v4.1-flash-1214"))
        .mount(&e.tkr)
        .await;
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({
            "model": "on-tkr/deepseek/deepseek-v4.1-flash-1214-free",
            "messages": [{"role": "user", "content": "hi"}]
        }),
        false,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        headers
            .get("x-openvidia-provider")
            .and_then(|v| v.to_str().ok()),
        Some("tokenrouter")
    );
    assert_eq!(
        headers
            .get("x-openvidia-served-model")
            .and_then(|v| v.to_str().ok()),
        Some("on-tkr/deepseek/deepseek-v4.1-flash-1214-free")
    );
    assert!(
        e.nim
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}

#[tokio::test]
async fn on_nim_prefix_is_a_nim_alias_and_sends_the_bare_model() {
    let e = env(r#"["nvapi-test-key"]"#, json!({})).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer nvapi-test-key"))
        .and(body_partial_json(json!({"model": "vendor/nim"})))
        .respond_with(chat_ok("vendor/nim"))
        .mount(&e.nim)
        .await;
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({
            "model": "on-nim/vendor/nim",
            "messages": [{"role": "user", "content": "hi"}]
        }),
        false,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        headers
            .get("x-openvidia-provider")
            .and_then(|v| v.to_str().ok()),
        Some("nim")
    );
    assert_eq!(
        headers
            .get("x-openvidia-served-model")
            .and_then(|v| v.to_str().ok()),
        Some("on-nim/vendor/nim")
    );
}

#[tokio::test]
async fn provider_streaming_chat_relays_sse() {
    let e = env(r#"["nvapi-test-key"]"#, json!({"tokenrouter": ["k"]})).await;
    let stream = concat!(
        "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hel\"}}]}\n\n",
        "data: [DONE]\n\n"
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(stream),
        )
        .mount(&e.tkr)
        .await;
    let req = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "localhost:1919")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "model": "on-tkr/deepseek/deepseek-v4.1-flash-1214-free",
                "stream": true,
                "messages": [{"role": "user", "content": "hi"}]
            })
            .to_string(),
        ))
        .unwrap();
    let resp = e.built.router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()
            .get("x-openvidia-provider")
            .and_then(|v| v.to_str().ok()),
        Some("tokenrouter")
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("hel"), "{text}");
    assert!(text.contains("[DONE]"), "{text}");
}

#[tokio::test]
async fn explicit_prefix_never_swaps_without_configured_failover() {
    let e = env(r#"["nvapi-test-key"]"#, json!({"tokenrouter": ["k"]})).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(404).set_body_string("not served"))
        .mount(&e.tkr)
        .await;
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({
            "model": "on-tkr/missing/model",
            "messages": [{"role": "user", "content": "hi"}]
        }),
        false,
    )
    .await;
    assert_eq!(status, 404, "{body}");
    assert!(headers.get("x-openvidia-failover").is_none());
    assert!(
        e.nim
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}

#[tokio::test]
async fn configured_cross_provider_failover_is_visible_and_strict_blocks_it() {
    let e = env(r#"["nvapi-test-key"]"#, json!({"tokenrouter": ["tkr-key"]})).await;
    std::fs::write(
        e.built.state.config_dir.join("provider-failover.json"),
        json!({
            "on-nim/vendor/dead": ["on-tkr/deepseek/deepseek-v4.1-flash-1214-free"]
        })
        .to_string(),
    )
    .unwrap();
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(404).set_body_string("not found"))
        .mount(&e.nim)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(chat_ok("deepseek/deepseek-v4.1-flash-1214"))
        .mount(&e.tkr)
        .await;
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({
            "model": "on-nim/vendor/dead",
            "messages": [{"role": "user", "content": "hi"}]
        }),
        false,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        headers
            .get("x-openvidia-provider")
            .and_then(|v| v.to_str().ok()),
        Some("tokenrouter")
    );
    assert_eq!(
        headers
            .get("x-openvidia-served-model")
            .and_then(|v| v.to_str().ok()),
        Some("on-tkr/deepseek/deepseek-v4.1-flash-1214-free")
    );
    assert_eq!(
        headers
            .get("x-openvidia-failover")
            .and_then(|v| v.to_str().ok()),
        Some(
            "on-nim/vendor/dead -> on-tkr/deepseek/deepseek-v4.1-flash-1214-free; motivo=not-served"
        )
    );
    let log = std::fs::read_to_string(e.built.state.data_dir.join("failover.jsonl")).unwrap();
    assert!(log.contains("on-tkr/deepseek/deepseek-v4.1-flash-1214-free"));

    let tkr_calls = e.tkr.received_requests().await.unwrap_or_default().len();
    let (status, _, _) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({
            "model": "on-nim/vendor/dead",
            "messages": [{"role": "user", "content": "hi"}]
        }),
        true,
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(
        e.tkr.received_requests().await.unwrap_or_default().len(),
        tkr_calls,
        "strict model requests must not fail over"
    );
}

#[tokio::test]
async fn merged_models_catalog_lists_legacy_nim_and_prefixed_providers() {
    let e = env(
        r#"["nvapi-test-key"]"#,
        json!({"tokenrouter": ["tkr-key"], "openrouter": ["opr-key"]}),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [{"id": "vendor/nim", "owned_by": "nvidia"}]
        })))
        .mount(&e.nim)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                {"id": "deepseek/deepseek-v4.1-flash-1214-free", "owned_by": "custom"},
                {"id": "paid/model", "owned_by": "custom"}
            ]
        })))
        .mount(&e.tkr)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                {
                    "id": "nvidia/nemotron-3.5-super-vl:free",
                    "name": "Nemotron",
                    "pricing": {"prompt": "0", "completion": "0"}
                },
                {
                    "id": "paid/model",
                    "pricing": {"prompt": "0.0001", "completion": "0.0002"}
                }
            ]
        })))
        .mount(&e.opr)
        .await;
    // A provider health row and prefixed validation evidence annotate the merged row.
    let tkr_id = "on-tkr/deepseek/deepseek-v4.1-flash-1214-free";
    e.built
        .state
        .providers
        .get(ProviderId::TokenRouter)
        .unwrap()
        .pool
        .record_model_result(
            tkr_id,
            ModelResult {
                status: 503,
                ..ModelResult::default()
            },
        );
    let evidence = json!({"schema_version": 1, "models": {tkr_id: {
        "status": "passed",
        "tested_at": ov_probe::clock::iso_utc(ov_probe::clock::now()),
        "expires_at": ov_probe::clock::iso_utc(ov_probe::clock::now() + 3600.0),
        "stream": true, "tool_call": true, "tool_result": true, "opencode": false
    }}});
    std::fs::write(
        e.built.state.config_dir.join("model-validation.json"),
        evidence.to_string(),
    )
    .unwrap();

    let (status, body) = get_models(&e.built.router).await;
    assert_eq!(status, 200, "{body}");
    let got = ids(&body);
    assert_eq!(
        got,
        vec![
            "openvidia".to_string(),
            "vendor/nim".to_string(),
            "on-opr/nvidia/nemotron-3.5-super-vl:free".to_string(),
            "on-tkr/deepseek/deepseek-v4.1-flash-1214-free".to_string(),
        ]
    );
    assert_eq!(body["models"][0], body["data"][0]);
    let opr = &body["data"][2];
    assert_eq!(opr["provider"], json!("openrouter"));
    assert_eq!(opr["free"], json!(true));
    assert_eq!(opr["display_name"], json!("Nemotron"));
    let tkr = &body["data"][3];
    assert_eq!(tkr["provider"], json!("tokenrouter"));
    assert_eq!(tkr["health"]["requests"], json!(1));
    assert_eq!(tkr["validation"]["status"], json!("passed"));
    assert_eq!(body["providers"].as_array().unwrap().len(), 4);

    // Provider catalogs are cached: only the NIM upstream is asked again.
    let opr_before = e
        .opr
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|req| req.method == "GET")
        .count();
    let tkr_before = e
        .tkr
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|req| req.method == "GET")
        .count();
    let (status, _) = get_models(&e.built.router).await;
    assert_eq!(status, 200);
    let opr_after = e
        .opr
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|req| req.method == "GET")
        .count();
    let tkr_after = e
        .tkr
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|req| req.method == "GET")
        .count();
    assert_eq!(opr_after, opr_before);
    assert_eq!(tkr_after, tkr_before);
}

#[tokio::test]
async fn models_works_with_only_prefixed_provider_keys() {
    let e = env("[]", json!({"tokenrouter": ["tkr-key"]})).await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": "deepseek/deepseek-v4.1-flash-1214-free"}]
        })))
        .mount(&e.tkr)
        .await;
    let (status, body) = get_models(&e.built.router).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        ids(&body),
        vec![
            "openvidia".to_string(),
            "on-tkr/deepseek/deepseek-v4.1-flash-1214-free".to_string()
        ]
    );
    assert!(
        e.nim
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .all(|r| r.method != "GET" || r.url.path() != "/v1/models")
    );
    let ready = Request::builder()
        .method("GET")
        .uri("/ready")
        .header("host", "localhost:1919")
        .body(Body::empty())
        .unwrap();
    let resp = e.built.router.clone().oneshot(ready).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
}

#[tokio::test]
async fn provider_ops_routes_and_key_crud_mask_secrets() {
    let e = env(
        r#"["nvapi-test-key"]"#,
        json!({"tokenrouter": ["tkr-key-secret"]}),
    )
    .await;
    let (status, providers) = get_guarded(&e.built.router, "/ops/providers", &e.token).await;
    assert_eq!(status, 200, "{providers}");
    let list = providers["providers"].as_array().unwrap();
    assert_eq!(list.len(), 4);
    let tkr = list
        .iter()
        .find(|p| p["id"] == json!("tokenrouter"))
        .unwrap();
    assert_eq!(tkr["prefix"], json!("on-tkr"));
    assert_eq!(tkr["keys"], json!(1));

    let (status, keys) = get_guarded(&e.built.router, "/ops/keys?provider=on-tkr", &e.token).await;
    assert_eq!(status, 200, "{keys}");
    assert_eq!(keys["provider"], json!("tokenrouter"));
    assert_eq!(keys["n_keys"], json!(1));
    assert_eq!(keys["keys"].as_array().unwrap().len(), 1);
    assert!(!keys.to_string().contains("tkr-key-secret"));

    let (status, dash) = get_guarded(&e.built.router, "/api/providers", &e.token).await;
    assert_eq!(status, 200, "{dash}");
    let tkr = dash["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!("tokenrouter"))
        .unwrap();
    assert_eq!(tkr["keys_masked"].as_array().unwrap().len(), 1);
    assert!(!dash.to_string().contains("tkr-key-secret"));
    assert!(!dash.to_string().contains("nvapi-test-key"));

    let fake_key = format!("{}-{}", "or", "test-value-1");
    let (status, added) = post_guarded(
        &e.built.router,
        "/api/provider-keys/add",
        &e.token,
        json!({"provider": "on-opr", "key": fake_key}),
    )
    .await;
    assert_eq!(status, 200, "{added}");
    assert_eq!(added["ok"], json!(true));
    assert_eq!(added["provider"], json!("openrouter"));
    assert!(!added.to_string().contains(&fake_key));
    let disk =
        std::fs::read_to_string(e.built.state.config_dir.join("provider-keys.json")).unwrap();
    assert!(disk.contains(&fake_key));
    let (_, dash) = get_guarded(&e.built.router, "/api/providers", &e.token).await;
    let opr = dash["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!("openrouter"))
        .unwrap();
    assert_eq!(opr["keys_masked"].as_array().unwrap().len(), 1);

    let (_, removed) = post_guarded(
        &e.built.router,
        "/api/provider-keys/remove",
        &e.token,
        json!({"provider": "on-opr", "index": 0}),
    )
    .await;
    assert_eq!(removed["ok"], json!(true));
    assert_eq!(removed["keys"], json!([]));
    let disk =
        std::fs::read_to_string(e.built.state.config_dir.join("provider-keys.json")).unwrap();
    assert!(!disk.contains(&fake_key));
}

/// 25 Dec: an invented key was saved and shown as live. NVIDIA lists its models to any key, so only a
/// refused chat tells.
#[tokio::test]
async fn the_dashboard_does_not_save_a_key_the_provider_refuses() {
    let e = env("[]", json!({})).await;
    let models = json!({"data": [
        {"id": "nvidia/nvclip"}, {"id": "a/one"}, {"id": "a/two"}, {"id": "a/retired"}
    ]});
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(models))
        .mount(&e.nim)
        .await;
    Mock::given(method("POST"))
        .and(header("authorization", "Bearer nvapi-good"))
        .and(body_partial_json(json!({"model": "a/two"})))
        .respond_with(chat_ok("a/two"))
        .mount(&e.nim)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"model": "a/retired"})))
        .respond_with(ResponseTemplate::new(404))
        .mount(&e.nim)
        .await;
    // Also what a good key gets from a model closed to its account.
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&e.nim)
        .await;
    let add = |key: &'static str| {
        post_guarded(
            &e.built.router,
            "/api/keys/add",
            &e.token,
            json!({"key": key, "check": true}),
        )
    };
    let (_, bad) = add("nvapi-invented").await;
    assert_eq!(bad["ok"], json!(false), "{bad}");
    assert_eq!(bad["refused"], json!(true));
    assert_eq!(e.built.state.pool.key_count(), 0);
    let (_, good) = add("nvapi-good").await;
    assert_eq!(good["ok"], json!(true), "{good}");
    assert_eq!(good["checked"], json!(true));
    assert_eq!(e.built.state.pool.key_count(), 1);
}

#[tokio::test]
async fn a_provider_that_says_nothing_useful_does_not_block_a_key() {
    let e = env("[]", json!({})).await;
    let add = |provider: &'static str, key: &'static str| {
        post_guarded(
            &e.built.router,
            "/api/provider-keys/add",
            &e.token,
            json!({"provider": provider, "key": key, "check": true}),
        )
    };
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&e.opr)
        .await;
    let (_, refused) = add("openrouter", "or-invented").await;
    assert_eq!(refused["refused"], json!(true), "{refused}");
    // TokenRouter answers 404 to everything here: no verdict, so the key is kept and marked.
    let (_, unknown) = add("tokenrouter", "tkr-maybe").await;
    assert_eq!(unknown["ok"], json!(true), "{unknown}");
    assert_eq!(unknown["checked"], json!(false));
}

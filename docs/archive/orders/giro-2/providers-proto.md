---
modello: auto
tipo: file
file:
  - rust/crates/ov-app/tests/multi_provider_protocol.rs
leggi:
  - rust/crates/ov-app/tests/multi_provider.rs
---
GOAL: protocol bridge tests for prefixed provider models on `/v1/messages` and `/v1/responses`.

1. Create `rust/crates/ov-app/tests/multi_provider_protocol.rs` with exactly this content:

```rust
//! Protocol bridges (`/v1/messages`, `/v1/responses`) on a prefixed provider:
//! the model keeps the prefix only at the client boundary, the upstream body
//! receives the bare model and no NVIDIA-specific option is injected.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use ov_app::app::{Built, build_with_catalog};
use ov_app::catalog::BuildCatalog;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request as MockRequest, ResponseTemplate};

const MODEL: &str = "on-tkr/deepseek/deepseek-v4.1-flash-1214-free";
const UPSTREAM: &str = "deepseek/deepseek-v4.1-flash-1214-free";

struct Env {
    _dir: tempfile::TempDir,
    _data: tempfile::TempDir,
    built: Built,
    provider: MockServer,
}

fn chat_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "model": "deepseek/deepseek-v4.1-flash-1214",
        "choices": [{"index": 0, "finish_reason": "stop",
                     "message": {"role": "assistant", "content": "hello"}}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}
    }))
}

async fn env() -> Env {
    let provider = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keys.json"), r#"["nvapi-test-key"]"#).unwrap();
    std::fs::write(
        dir.path().join("provider-keys.json"),
        json!({"tokenrouter": ["tkr-key"]}).to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("provider-endpoints.json"),
        json!({"tokenrouter": format!("{}/v1", provider.uri())}).to_string(),
    )
    .unwrap();
    // A global NIM option that must not be injected into a prefixed provider body.
    std::fs::write(
        dir.path().join("model_options.json"),
        r#"{"thinking":"on"}"#,
    )
    .unwrap();
    let dir_path = dir.path().to_path_buf();
    let catalog = BuildCatalog::offline(&dir_path);
    let built =
        build_with_catalog(&dir_path, 1919, false, data.path().to_path_buf(), catalog).unwrap();
    Env {
        _dir: dir,
        _data: data,
        built,
        provider,
    }
}

async fn post(app: &axum::Router, uri: &str, body: Value) -> (u16, axum::http::HeaderMap, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "localhost:1919")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn last_body(requests: &[MockRequest]) -> Value {
    let last = requests.last().unwrap();
    serde_json::from_slice(&last.body).unwrap()
}

#[tokio::test]
async fn messages_routes_a_prefixed_model_to_its_provider_untouched() {
    let e = env().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(chat_ok())
        .mount(&e.provider)
        .await;
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/messages",
        json!({
            "model": MODEL,
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}]
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["type"], json!("message"));
    assert_eq!(body["model"], json!(MODEL));
    assert_eq!(
        headers
            .get("x-openvidia-provider")
            .and_then(|v| v.to_str().ok()),
        Some("tokenrouter")
    );
    let requests = e.provider.received_requests().await.unwrap_or_default();
    let upstream = last_body(&requests);
    assert_eq!(upstream["model"], json!(UPSTREAM));
    assert!(upstream.get("chat_template_kwargs").is_none(), "{upstream}");
}

#[tokio::test]
async fn responses_routes_a_prefixed_model_to_its_provider_untouched() {
    let e = env().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(chat_ok())
        .mount(&e.provider)
        .await;
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/responses",
        json!({"model": MODEL, "input": "hi"}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["model"], json!(MODEL));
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
        Some(MODEL)
    );
    let requests = e.provider.received_requests().await.unwrap_or_default();
    let upstream = last_body(&requests);
    assert_eq!(upstream["model"], json!(UPSTREAM));
    assert!(upstream.get("chat_template_kwargs").is_none(), "{upstream}");
}
```

2. Do nothing else.

CHECK:
- only `rust/crates/ov-app/tests/multi_provider_protocol.rs` is new
- both tests assert the upstream body receives the bare model and no `chat_template_kwargs`

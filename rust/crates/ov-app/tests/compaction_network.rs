//! Network compaction through the whole stack: an oversized history is summarised by an
//! upstream call (`compaction.py:766-905`) and the real request carries the summary.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use ov_app::app::build_with;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MODEL: &str = "thinkingmachines/inkling-2-small";

fn chat(content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "c1", "object": "chat.completion", "model": MODEL,
        "choices": [{"index": 0, "finish_reason": "stop",
                     "message": {"role": "assistant", "content": content}}]
    }))
}

async fn setup(
    compaction: Value,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    MockServer,
    axum::Router,
) {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keys.json"), r#"["nvapi-test-key-1"]"#).unwrap();
    std::fs::write(dir.path().join("active_model"), MODEL).unwrap();
    std::fs::write(dir.path().join("compaction.json"), compaction.to_string()).unwrap();
    std::fs::write(
        dir.path().join("endpoints.json"),
        json!({"endpoints": [format!("{}/v1", server.uri())]}).to_string(),
    )
    .unwrap();
    let built = build_with(dir.path(), 1919, false, data.path().to_path_buf()).unwrap();
    (dir, data, server, built.router)
}

async fn post(app: &axum::Router, body: Value) -> (u16, Value) {
    let req = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "localhost:1919")
        .header("content-type", "application/json")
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

fn long_history() -> Vec<Value> {
    (0..12)
        .map(|i| {
            json!({"role": if i % 2 == 0 { "user" } else { "assistant" },
                   "content": format!("turn {i} {}", "lorem ipsum ".repeat(120))})
        })
        .collect()
}

#[tokio::test]
async fn an_oversized_history_is_summarised_upstream() {
    let (_d, _data, server, app) = setup(json!({
        "budget_tokens": 2000, "reserved_tokens": 100, "inline_deadline": 20
    }))
    .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("conversation history compressor"))
        .respond_with(chat("SUMMARY-OF-EARLIER-TURNS"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("Previous conversation summary"))
        .respond_with(chat("final answer"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("history was not compacted"))
        .mount(&server)
        .await;
    let (status, body) = post(&app, json!({"model": MODEL, "messages": long_history()})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["choices"][0]["message"]["content"],
        json!("final answer")
    );
    let seen = server.received_requests().await.unwrap();
    assert_eq!(seen.len(), 2, "one summary call, one real call");
    let last = String::from_utf8_lossy(&seen[1].body).to_string();
    assert!(last.contains("SUMMARY-OF-EARLIER-TURNS"));
}

// compaction.py:787 — a history under the budget is forwarded untouched, no summary call.
#[tokio::test]
async fn a_short_history_is_untouched() {
    let (_d, _data, server, app) = setup(json!({})).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(chat("ok"))
        .mount(&server)
        .await;
    let msgs: Vec<Value> = (0..6)
        .map(|i| json!({"role": "user", "content": format!("m{i}")}))
        .collect();
    let (status, _) = post(&app, json!({"model": MODEL, "messages": msgs})).await;
    assert_eq!(status, 200);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

// compaction.py:831-840 — when the summary model is retired (404) the user's model is tried once.
#[tokio::test]
async fn a_retired_summary_model_falls_back_to_the_user_model() {
    let (_d, _data, server, app) = setup(json!({
        "budget_tokens": 2000, "reserved_tokens": 100, "inline_deadline": 20,
        "summary_model": "retired/model"
    }))
    .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("retired/model"))
        .respond_with(ResponseTemplate::new(404).set_body_string("not found"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("conversation history compressor"))
        .respond_with(chat("SUMMARY-FROM-USER-MODEL"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(chat("final"))
        .mount(&server)
        .await;
    let (status, _) = post(&app, json!({"model": MODEL, "messages": long_history()})).await;
    assert_eq!(status, 200);
    let seen = server.received_requests().await.unwrap();
    let last = String::from_utf8_lossy(&seen.last().unwrap().body).to_string();
    assert!(last.contains("SUMMARY-FROM-USER-MODEL"));
}

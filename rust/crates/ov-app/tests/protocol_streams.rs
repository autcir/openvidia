//! Route-level SSE replay for the three clients: chat pass-through, Anthropic
//! Messages translation and Responses translation. Upstream is wiremock with a
//! canned SSE body; fragmentation itself is covered by `ov-protocol::sse` tests.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use ov_app::app::{Built, build_with};
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Env {
    _dir: tempfile::TempDir,
    _data: tempfile::TempDir,
    data_path: std::path::PathBuf,
    built: Built,
    _server: MockServer,
}

async fn env(sse: &'static str) -> Env {
    let server = MockServer::start().await;
    // Every chat stream must ask for the usage chunk, so tokens/s is measurable.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(
            json!({"stream": true, "stream_options": {"include_usage": true}}),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keys.json"), r#"["nvapi-test-key-1"]"#).unwrap();
    std::fs::write(
        dir.path().join("endpoints.json"),
        json!({"endpoints": [format!("{}/v1", server.uri())]}).to_string(),
    )
    .unwrap();
    let data_path = data.path().to_path_buf();
    let built = build_with(dir.path(), 1919, false, data.path().to_path_buf()).unwrap();
    Env {
        _dir: dir,
        _data: data,
        data_path,
        built,
        _server: server,
    }
}

async fn post(app: &Router, uri: &str, body: Value) -> (u16, String) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "localhost:1919")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

fn proof_file(dir: &std::path::Path, model: &str, vision: bool) {
    let now = ov_probe::clock::now();
    let doc = json!({
        "schema_version": 1,
        "models": {model: {
            "checked_at": now as u64, "vision": vision,
        }},
    });
    std::fs::write(dir.join("model-proof.json"), doc.to_string()).unwrap();
}

fn has_image(payload: &Value) -> bool {
    payload["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("content").and_then(Value::as_array))
        .flatten()
        .any(|p| p.get("type").and_then(Value::as_str) == Some("image_url"))
}

async fn image_route(uri: &str, body: Value, vision: bool) -> (u16, bool) {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keys.json"), r#"["nvapi-test-key-1"]"#).unwrap();
    std::fs::write(
        dir.path().join("endpoints.json"),
        json!({"endpoints": [format!("{}/v1", server.uri())]}).to_string(),
    )
    .unwrap();
    std::fs::write(dir.path().join("active_model"), "vendor/vision").unwrap();
    proof_file(dir.path(), "vendor/vision", vision);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({"model": "vendor/vision"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-1", "object": "chat.completion", "model": "vendor/vision",
            "choices": [{"index": 0, "finish_reason": "stop",
                         "message": {"role": "assistant", "content": "ok"}}],
        })))
        .mount(&server)
        .await;
    let built = build_with(dir.path(), 1919, false, data.path().to_path_buf()).unwrap();
    let (status, _) = post(&built.router, uri, body).await;
    let requests = server.received_requests().await.unwrap_or_default();
    let parsed: Vec<Value> = requests
        .iter()
        .filter_map(|r| serde_json::from_slice(&r.body).ok())
        .collect();
    (status, parsed.iter().any(has_image))
}

// Images are forwarded only with a fresh vision proof, on both protocol paths.
#[tokio::test]
async fn messages_forwards_images_only_with_fresh_vision_proof() {
    let body = json!({"model": "vendor/vision", "max_tokens": 16, "messages": [{"role": "user",
        "content": [{"type": "text", "text": "what is this?"},
                    {"type": "image", "source": {"type": "base64",
                     "media_type": "image/png", "data": "AAAA"}}]}]});
    assert_eq!(
        image_route("/v1/messages", body.clone(), true).await,
        (200, true)
    );
    assert_eq!(image_route("/v1/messages", body, false).await, (200, false));
}

#[tokio::test]
async fn responses_forwards_images_only_with_fresh_vision_proof() {
    let body = json!({"model": "vendor/vision", "input": [{"type": "message", "role": "user",
        "content": [{"type": "input_text", "text": "what is this?"},
                    {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}]}]});
    assert_eq!(
        image_route("/v1/responses", body.clone(), true).await,
        (200, true)
    );
    assert_eq!(
        image_route("/v1/responses", body, false).await,
        (200, false)
    );
}

static TEXT_SSE: &str = concat!(
    "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n"
);

// The chat route is a pass-through: same frames, same order, `[DONE]` kept.
#[tokio::test]
async fn chat_stream_preserves_order_and_the_terminator() {
    let e = env(TEXT_SSE).await;
    let (status, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({"model": "vendor/m", "stream": true,
               "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(status, 200);
    let hel = body.find("\"Hel\"").unwrap();
    let lo = body.find("\"lo\"").unwrap();
    assert!(hel < lo, "{body}");
    assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
}

const USAGE_SSE: &str = concat!(
    "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":7,\"total_tokens\":10}}\n\n",
    "data: [DONE]\n\n"
);

// The stream must request the final usage chunk: without it the traffic store has
// no completion_tokens and the dashboard shows no tokens/s.
#[tokio::test]
async fn chat_stream_requests_usage_and_records_tokens() {
    let e = env(USAGE_SSE).await;
    let (status, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({"model": "vendor/m", "stream": true,
               "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let text = std::fs::read_to_string(e.data_path.join("traffic.jsonl")).unwrap();
    let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(last["completion_tokens"], 7, "{last}");
    assert_eq!(last["outcome"], "complete", "{last}");
    assert!(last["ttft_s"].as_f64().is_some(), "{last}");
}

fn events(body: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for block in body.split("\n\n") {
        let mut name = None;
        let mut data = None;
        for line in block.lines() {
            if let Some(n) = line.strip_prefix("event: ") {
                name = Some(n.to_string());
            } else if let Some(d) = line.strip_prefix("data: ") {
                data = serde_json::from_str::<Value>(d).ok();
            }
        }
        if let (Some(n), Some(d)) = (name, data) {
            out.push((n, d));
        }
    }
    out
}

static TOOL_SSE: &str = concat!(
    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"chatcmpl-tool-1\",\"function\":{\"name\":\"Bash\",\"arguments\":\"\"}}]}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"cmd\\\":\\\"ls\\\"}\"}}]}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
    "data: [DONE]\n\n"
);

// test_anthropic_stream.py: one message_delta with `tool_use`, one message_stop,
// one block_stop per block, block zero is the tool.
#[tokio::test]
async fn messages_translate_tool_stream_without_overwriting_the_stop_reason() {
    let e = env(TOOL_SSE).await;
    let (status, body) = post(
        &e.built.router,
        "/v1/messages",
        json!({"model": "vendor/m", "max_tokens": 64, "stream": true,
               "messages": [{"role": "user", "content": "list files"}]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let events = events(&body);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.first(), Some(&"message_start"), "{names:?}");
    assert_eq!(names.last(), Some(&"message_stop"), "{names:?}");
    let deltas: Vec<&Value> = events
        .iter()
        .filter(|(n, _)| n == "message_delta")
        .map(|(_, d)| d)
        .collect();
    assert_eq!(deltas.len(), 1, "{names:?}");
    assert_eq!(deltas[0]["delta"]["stop_reason"], json!("tool_use"));
    assert_eq!(names.iter().filter(|n| **n == "message_stop").count(), 1);
    let starts: Vec<&Value> = events
        .iter()
        .filter(|(n, _)| n == "content_block_start")
        .map(|(_, d)| d)
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["index"], json!(0));
    assert_eq!(starts[0]["content_block"]["type"], json!("tool_use"));
    let stops: Vec<i64> = events
        .iter()
        .filter(|(n, _)| n == "content_block_stop")
        .filter_map(|(_, d)| d["index"].as_i64())
        .collect();
    assert_eq!(stops, vec![0]);
    assert!(!body.contains("[DONE]"), "{body}");
}

// The Responses shim closes the same stream with response.completed, once.
#[tokio::test]
async fn responses_translate_text_stream_and_complete_once() {
    let e = env(TEXT_SSE).await;
    let (status, body) = post(
        &e.built.router,
        "/v1/responses",
        json!({"model": "vendor/m", "input": "hi", "stream": true}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let events = events(&body);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.first(), Some(&"response.created"), "{names:?}");
    assert_eq!(names.last(), Some(&"response.completed"), "{names:?}");
    assert_eq!(
        names.iter().filter(|n| **n == "response.completed").count(),
        1
    );
    assert!(
        body.contains("Hel") && body.contains("lo"),
        "text deltas missing: {body}"
    );
    assert!(!body.contains("[DONE]"), "{body}");
}

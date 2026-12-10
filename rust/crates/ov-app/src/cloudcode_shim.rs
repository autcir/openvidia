//! Antigravity "Cloud Code" routes (`/v1internal:*`).
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::stream;
use ov_protocol::cloudcode::{self, CloudModel};
use ov_protocol::cloudcode_request::{gemini_to_openai, unwrap_envelope};
use ov_protocol::cloudcode_response::{StreamState, openai_to_gemini, sse_event, wrap_response};
use ov_protocol::sse::{FrameSplitter, keepalive_until};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::forward::{AppState, MAX_BODY_BYTES, Request};
use crate::proxy::json_response;
use crate::upstream::OpenedBody;

pub async fn load_code_assist() -> Response {
    Json(cloudcode::load_code_assist()).into_response()
}

pub async fn onboard_user() -> Response {
    Json(cloudcode::onboard_user()).into_response()
}

pub async fn list_experiments() -> Response {
    Json(cloudcode::list_experiments()).into_response()
}

/// Minimal `FetchUserInfoResponse` (fields `userSettings`, `userTags`, `regionCode`).
pub async fn fetch_user_info() -> Response {
    Json(json!({"userSettings": {}, "regionCode": "US"})).into_response()
}

/// Any other `/v1internal:<method>`: an empty message is a valid answer for every response type.
pub async fn other_method() -> Response {
    Json(json!({})).into_response()
}

pub async fn retrieve_user_quota_summary() -> Response {
    Json(cloudcode::retrieve_user_quota_summary()).into_response()
}

/// Models come from the same source as `GET /v1/models` (live catalog, no hard-coded list).
pub async fn fetch_available_models(State(st): State<Arc<AppState>>) -> Response {
    let resp = crate::proxy::models(State(st)).await;
    if !resp.status().is_success() {
        return resp;
    }
    let bytes = to_bytes(resp.into_body(), 4 << 20)
        .await
        .unwrap_or_default();
    let list: Vec<CloudModel> = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .map(|id| CloudModel {
            id: id.to_string(),
            display_name: id.to_string(),
            context_window: 65536,
            max_output: 8192,
        })
        .collect();
    Json(cloudcode::fetch_available_models(&list)).into_response()
}

// ── /v1internal:generateContent ─────────────────────────────────────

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

fn choose_model(st: &AppState, envelope_model: &str) -> String {
    if envelope_model != "openvidia"
        && envelope_model.contains('/')
        && ov_probe::validation::is_valid_model_id(envelope_model)
    {
        return envelope_model.to_string();
    }
    st.default_model()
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
    let Some((envelope_model, inner)) = unwrap_envelope(&parsed) else {
        return json_response(400, json!({"error": "invalid envelope"}));
    };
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
    let Some((envelope_model, inner)) = unwrap_envelope(&parsed) else {
        return json_response(400, json!({"error": "invalid envelope"}));
    };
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
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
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
}

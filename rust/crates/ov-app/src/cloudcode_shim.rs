//! Antigravity "Cloud Code" routes (`/v1internal:*`).
use std::sync::Arc;

use axum::{
    Json,
    body::to_bytes,
    extract::State,
    response::{IntoResponse, Response},
};
use ov_protocol::cloudcode::{self, CloudModel};
use serde_json::Value;

use crate::forward::AppState;

pub async fn load_code_assist() -> Response {
    Json(cloudcode::load_code_assist()).into_response()
}

pub async fn onboard_user() -> Response {
    Json(cloudcode::onboard_user()).into_response()
}

pub async fn list_experiments() -> Response {
    Json(cloudcode::list_experiments()).into_response()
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
    }

    #[tokio::test]
    async fn fetch_available_models_without_keys_answers_503() {
        let (_d, app) = test_app("[]");
        let (s, _body) = call(&app, "/v1internal:fetchAvailableModels").await;
        assert_eq!(s, 503);
    }
}

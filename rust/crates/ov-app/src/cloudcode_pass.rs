//! Pass-through of Antigravity's Cloud Code traffic to Google. What is not one of our models keeps coming from the
//! real service (account, tier, experiments, plugins, marketplace, other models); only our models are added or answered.
use std::sync::OnceLock;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use serde_json::{Value, json};

const DEFAULT_UPSTREAM: &str = "https://daily-cloudcode-pa.googleapis.com";
const MAX_BODY: usize = 64 << 20;

/// Headers that must not be copied between hops. `accept-encoding` is replaced by `identity` so the body can be read.
const HOP_BY_HOP: &[&str] = &[
    "host",
    "content-length",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "accept-encoding",
];

pub fn upstream_base() -> String {
    std::env::var("OPENVIDIA_CLOUDCODE_UPSTREAM")
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| v.starts_with("https://") || v.starts_with("http://"))
        .unwrap_or_else(|| DEFAULT_UPSTREAM.to_string())
}

/// The app signs in with a Google account: its requests carry `Authorization`. Without it there is nobody to ask.
pub fn has_auth(headers: &HeaderMap) -> bool {
    headers.contains_key("authorization")
}

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(900))
            .build()
            .unwrap_or_default()
    })
}

/// Sends the request to Google as the app made it (same path, query, headers and body).
pub async fn send(
    method: &Method,
    path_and_query: &str,
    headers: &HeaderMap,
    body: Bytes,
) -> Result<reqwest::Response, reqwest::Error> {
    let mut request = client().request(
        method.clone(),
        format!("{}{}", upstream_base(), path_and_query),
    );
    for (name, value) in headers {
        if !HOP_BY_HOP.contains(&name.as_str()) {
            request = request.header(name.clone(), value.clone());
        }
    }
    request = request.header("accept-encoding", "identity");
    if !body.is_empty() {
        request = request.body(body);
    }
    request.send().await
}

/// The upstream answer as it is, streamed (generation answers are server-sent events).
pub fn relay(reply: reqwest::Response) -> Response {
    let status = StatusCode::from_u16(reply.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut out_headers = HeaderMap::new();
    for (name, value) in reply.headers() {
        if !HOP_BY_HOP.contains(&name.as_str()) {
            out_headers.append(name.clone(), value.clone());
        }
    }
    let body = Body::from_stream(stream::unfold(reply, |mut reply| async move {
        match reply.chunk().await {
            Ok(Some(bytes)) => Some((Ok::<Bytes, std::io::Error>(bytes), reply)),
            _ => None,
        }
    }));
    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.headers_mut() = out_headers;
    response
}

/// Upstream JSON body when the answer is a success; `None` on any failure.
pub async fn json_ok(
    method: &Method,
    path_and_query: &str,
    headers: &HeaderMap,
    body: Bytes,
) -> Option<Value> {
    let reply = send(method, path_and_query, headers, body).await.ok()?;
    if !reply.status().is_success() {
        return None;
    }
    serde_json::from_slice(&reply.bytes().await.ok()?).ok()
}

/// Any `/v1internal...` path we do not answer ourselves goes to Google; without an account, an empty message.
pub async fn forward_any(request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !has_auth(&parts.headers) {
        return axum::Json(json!({})).into_response();
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_BODY).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "payload too large").into_response();
    };
    let target = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_string(), ToString::to_string);
    match send(&parts.method, &target, &parts.headers, bytes).await {
        Ok(reply) => relay(reply),
        Err(_) => (StatusCode::BAD_GATEWAY, "Cloud Code upstream unreachable").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_is_detected_from_the_header() {
        let mut headers = HeaderMap::new();
        assert!(!has_auth(&headers));
        headers.insert("authorization", "Bearer x".parse().unwrap());
        assert!(has_auth(&headers));
    }

    #[test]
    fn upstream_defaults_to_the_daily_endpoint() {
        assert!(upstream_base().starts_with("https://"));
    }
}

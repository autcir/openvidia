//! Control-plane guard: port of `LocalOnlyMiddleware` (`proxy_app.py:322`).
//! `/api` and `/ops` need the control token plus a loopback Origin/Host;
//! `/v1/*` stays open on purpose.

use axum::Json;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

pub const GUARDED_PREFIXES: [&str; 2] = ["/api", "/ops"];
pub const TOKEN_HEADER: &str = "x-openvidia-token";

#[derive(Clone)]
pub struct Guard {
    token: String,
    port: u16,
    token_path_hint: String,
}

impl std::fmt::Debug for Guard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Guard")
            .field("port", &self.port)
            .field("token", &"<hidden>")
            .finish()
    }
}

#[derive(Debug, PartialEq)]
pub struct Denied {
    pub status: u16,
    pub body: Value,
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// First `token=` value of a query string, decoded.
pub fn query_token(query: Option<&str>) -> Option<String> {
    query?
        .split('&')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| *k == "token")
        .map(|(_, v)| percent_decode(v))
}

impl Guard {
    pub fn new(token: &str, port: u16, token_path_hint: &str) -> Self {
        Self {
            token: token.to_string(),
            port,
            token_path_hint: token_path_hint.to_string(),
        }
    }

    fn origins(&self) -> Vec<String> {
        ["localhost", "127.0.0.1", "[::1]"]
            .iter()
            .map(|h| format!("http://{h}:{}", self.port))
            .collect()
    }

    fn host_ok(&self, host: &str) -> bool {
        let host = host.to_lowercase();
        if matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]") {
            return true;
        }
        ["localhost", "127.0.0.1", "[::1]"]
            .iter()
            .any(|h| host == format!("{h}:{}", self.port))
    }

    pub fn is_guarded(path: &str) -> bool {
        GUARDED_PREFIXES.iter().any(|p| path.starts_with(p))
    }

    /// Port of `dispatch`: `Ok` lets the request through.
    pub fn check(
        &self,
        path: &str,
        origin: Option<&str>,
        host: Option<&str>,
        header_token: Option<&str>,
        query: Option<&str>,
    ) -> Result<(), Denied> {
        if !Self::is_guarded(path) {
            return Ok(());
        }
        if let Some(o) = origin {
            if !self.origins().iter().any(|a| a == o) {
                return Err(Denied {
                    status: 403,
                    body: json!({"error": "cross-origin request denied"}),
                });
            }
        }
        if let Some(h) = host.filter(|h| !h.is_empty()) {
            if !self.host_ok(h) {
                return Err(Denied {
                    status: 403,
                    body: json!({"error": "invalid host header"}),
                });
            }
        }
        let supplied = header_token
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .or_else(|| query_token(query))
            .unwrap_or_default();
        if !bool::from(supplied.as_bytes().ct_eq(self.token.as_bytes())) {
            return Err(Denied {
                status: 401,
                body: json!({
                    "error": "control plane requires a token",
                    "hint": format!("send it as {TOKEN_HEADER} or ?token=; it lives in {}", self.token_path_hint),
                }),
            });
        }
        Ok(())
    }
}

/// The parts of a request the guard looks at, copied so nothing borrowed from
/// the request is held across an `.await` (a `Request` is `Send` but not `Sync`).
struct Seen {
    path: String,
    origin: Option<String>,
    host: Option<String>,
    token: Option<String>,
    query: Option<String>,
}

fn seen(req: &Request) -> Seen {
    let h = |name: &str| {
        req.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    Seen {
        path: req.uri().path().to_string(),
        origin: h("origin"),
        host: h("host"),
        token: h(TOKEN_HEADER),
        query: req.uri().query().map(str::to_string),
    }
}

/// axum middleware: `from_fn_with_state(guard, guard_middleware)`.
pub async fn guard_middleware(State(guard): State<Guard>, req: Request, next: Next) -> Response {
    let s = seen(&req);
    let verdict = guard.check(
        &s.path,
        s.origin.as_deref(),
        s.host.as_deref(),
        s.token.as_deref(),
        s.query.as_deref(),
    );
    match verdict {
        Ok(()) => next.run(req).await,
        Err(d) => {
            let status = StatusCode::from_u16(d.status).unwrap_or(StatusCode::FORBIDDEN);
            (status, Json(d.body)).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use axum::middleware::from_fn_with_state;
    use axum::routing::get;
    use tower::ServiceExt;

    const TOKEN: &str = "s3cret-token-value";

    fn guard() -> Guard {
        Guard::new(TOKEN, 1919, "~/.config/openvidia/control_token")
    }

    #[test]
    fn open_paths_need_nothing() {
        assert!(
            guard()
                .check(
                    "/v1/models",
                    Some("http://evil.example"),
                    Some("evil.example"),
                    None,
                    None
                )
                .is_ok()
        );
        assert!(guard().check("/health", None, None, None, None).is_ok());
    }

    #[test]
    fn guarded_paths_need_the_token() {
        let g = guard();
        let d = g
            .check("/api/keys", None, Some("localhost:1919"), None, None)
            .unwrap_err();
        assert_eq!(d.status, 401);
        assert!(
            g.check("/api/keys", None, Some("localhost:1919"), Some(TOKEN), None)
                .is_ok()
        );
        assert!(
            g.check(
                "/ops/stop",
                None,
                None,
                None,
                Some("a=1&token=s3cret-token-value")
            )
            .is_ok()
        );
        assert_eq!(
            g.check("/api/x", None, None, Some("wrong"), None)
                .unwrap_err()
                .status,
            401
        );
    }

    #[test]
    fn browser_checks_come_before_the_token() {
        let g = guard();
        let d = g
            .check(
                "/api/keys",
                Some("http://evil.example"),
                None,
                Some(TOKEN),
                None,
            )
            .unwrap_err();
        assert_eq!(
            d,
            Denied {
                status: 403,
                body: json!({"error": "cross-origin request denied"})
            }
        );
        let d = g
            .check("/ops/x", None, Some("evil.example"), Some(TOKEN), None)
            .unwrap_err();
        assert_eq!(d.body, json!({"error": "invalid host header"}));
        assert!(
            g.check(
                "/api/k",
                Some("http://[::1]:1919"),
                Some("[::1]:1919"),
                Some(TOKEN),
                None
            )
            .is_ok()
        );
    }

    #[test]
    fn query_token_is_percent_decoded() {
        assert_eq!(
            query_token(Some("token=a%2Bb+c")),
            Some("a+b c".to_string())
        );
        assert_eq!(query_token(Some("x=1")), None);
        assert_eq!(query_token(None), None);
    }

    #[test]
    fn debug_hides_the_token() {
        assert!(!format!("{:?}", guard()).contains(TOKEN));
    }

    #[tokio::test]
    async fn middleware_guards_api_and_leaves_v1_open() {
        let app = Router::new()
            .route("/api/ping", get(|| async { "pong" }))
            .route("/v1/models", get(|| async { "models" }))
            .layer(from_fn_with_state(guard(), guard_middleware));
        let call = |path: &str, token: Option<&str>| {
            let mut b = HttpRequest::builder()
                .uri(path)
                .header("host", "localhost:1919");
            if let Some(t) = token {
                b = b.header(TOKEN_HEADER, t);
            }
            app.clone().oneshot(b.body(Body::empty()).unwrap())
        };
        assert_eq!(call("/api/ping", None).await.unwrap().status(), 401);
        assert_eq!(call("/api/ping", Some(TOKEN)).await.unwrap().status(), 200);
        assert_eq!(call("/v1/models", None).await.unwrap().status(), 200);
    }
}

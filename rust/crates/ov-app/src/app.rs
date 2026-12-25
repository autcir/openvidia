//! Assembly of a running proxy: configuration, key pool, upstream client, state, router.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

use axum::Router;
use ov_http::breaker::EndpointBreaker;
use ov_http::client::{ClientConfig, Upstream};

use crate::config;
use crate::embeddings::EmbeddingCache;
use crate::forward::AppState;
use crate::guard::Guard;
use crate::logbuf::LogBuffer;
use crate::pool::NativePool;
use crate::proxy::core_router;
use crate::routing;

pub const DEFAULT_PORT: u16 = 1919;
/// Where the routing file is read from (assumed: next to the other configuration files).
pub const ROUTING_FILE: &str = "instradamento.json";

pub struct Built {
    pub state: Arc<AppState>,
    pub router: Router,
    pub token_path: PathBuf,
}

/// Build the state and router from a configuration directory. Never writes client
/// configuration; only creates the directory and the control token when missing.
pub fn build(dir: &Path, port: u16, echo_logs: bool) -> Result<Built, String> {
    build_with(dir, port, echo_logs, config::data_dir())
}

/// [`build`] with an explicit data directory (the failover log), so tests stay isolated.
pub fn build_with(
    dir: &Path,
    port: u16,
    echo_logs: bool,
    data_dir: PathBuf,
) -> Result<Built, String> {
    build_with_catalog(
        dir,
        port,
        echo_logs,
        data_dir,
        crate::catalog::BuildCatalog::new(dir),
    )
}

/// [`build_with`] with an explicit Build catalog, so replay tests never leave the host.
pub fn build_with_catalog(
    dir: &Path,
    port: u16,
    echo_logs: bool,
    data_dir: PathBuf,
    catalog: crate::catalog::BuildCatalog,
) -> Result<Built, String> {
    use crate::provider_registry::{ProviderRegistry, ProviderRuntime, load_keys_for_provider};
    use crate::providers::ProviderId;

    config::ensure_private_dir(dir);
    let keys = config::load_keys(dir);
    let token = config::control_token(dir)
        .map_err(|e| format!("cannot read or create the control token: {e}"))?;
    let timeouts = config::timeouts(dir);
    let client_cfg = ClientConfig {
        connect: std::time::Duration::from_secs_f64(timeouts.connect),
        read: std::time::Duration::from_secs_f64(timeouts.read),
        http2: config::http2_enabled(),
        outbound_proxy: config::outbound_proxy(dir),
    };
    let up =
        Upstream::new(&client_cfg).map_err(|e| format!("cannot build the upstream client: {e}"))?;
    let logs = Arc::new(LogBuffer::default());
    let json_logs =
        crate::logbuf::json_format(std::env::var("OPENVIDIA_LOG_FORMAT").ok().as_deref());
    let make_log = || -> Box<dyn Fn(&str) + Send + Sync> {
        let sink = logs.clone();
        Box::new(move |line| {
            crate::logbuf::emit(&sink, line, echo_logs, json_logs);
        })
    };
    let pool = Arc::new(NativePool::new(keys, make_log()));
    let routing = std::fs::read_to_string(dir.join(ROUTING_FILE))
        .map(|t| routing::parse(&t))
        .unwrap_or_default();
    let endpoints = config::upstream_endpoints(dir);
    let nim_breaker = Arc::new(EndpointBreaker::new(&endpoints));
    let nim_base = endpoints
        .first()
        .cloned()
        .unwrap_or_else(|| format!("{}/", config::UPSTREAM_BASE.trim_end_matches('/')));
    let env = |name: &str| std::env::var(name).ok();
    let provider_endpoints = crate::providers::load_provider_endpoints(dir, &env);
    let mut runtimes = vec![Arc::new(ProviderRuntime::new(
        ProviderId::Nim,
        pool.clone(),
        nim_breaker.clone(),
        nim_base,
    ))];
    for id in ProviderId::all()
        .iter()
        .copied()
        .filter(|id| *id != ProviderId::Nim)
    {
        let keys = load_keys_for_provider(dir, id, &env);
        let base = provider_endpoints
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("{}/", id.default_base_url().trim_end_matches('/')));
        let runtime_pool = Arc::new(NativePool::new(keys, make_log()));
        let breaker = Arc::new(EndpointBreaker::new(std::slice::from_ref(&base)));
        runtimes.push(Arc::new(ProviderRuntime::new(
            id,
            runtime_pool,
            breaker,
            base,
        )));
    }
    let providers = Arc::new(ProviderRegistry::new(runtimes));
    let traffic = Arc::new(crate::traffic::TrafficStore::load(&data_dir));
    let state = Arc::new(AppState {
        pool,
        up,
        breaker: nim_breaker,
        providers,
        emb: Mutex::new(EmbeddingCache::new(
            1000,
            std::time::Duration::from_secs(300),
        )),
        config_dir: dir.to_path_buf(),
        data_dir,
        port,
        active_model: Mutex::new(config::load_active_model(dir)),
        routing: Mutex::new(routing),
        traffic,
        running: AtomicBool::new(true),
        requests: AtomicU64::new(0),
        success: AtomicU64::new(0),
        logs,
        echo_logs,
        json_logs,
        live: Mutex::new(ov_probe::live::LiveCatalog::new()),
        catalog: Arc::new(catalog),
        probe_lock: tokio::sync::Mutex::new(()),
        compactor: crate::compact::Compactor::default(),
        restart_requested: AtomicBool::new(false),
        owner_present: AtomicBool::new(false),
        max_in_flight: crate::forward::max_in_flight(
            std::env::var("OPENVIDIA_MAX_IN_FLIGHT").ok().as_deref(),
        ),
        in_flight: Arc::new(AtomicU64::new(0)),
        load_cap: crate::forward::LoadCap::from_env(),
        first_word_ms: AtomicU64::new(crate::forward::FIRST_WORD_DEFAULT_MS),
    });
    let token_path = config::control_token_path(dir);
    let guard = Guard::new(&token, port, &token_path.display().to_string());
    let router = core_router(state.clone(), guard);
    Ok(Built {
        state,
        router,
        token_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn call(
        app: &Router,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &str,
    ) -> (u16, String) {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "localhost:1919");
        if let Some(t) = token {
            b = b.header("x-openvidia-token", t);
        }
        if !body.is_empty() {
            b = b.header("content-type", "application/json");
        }
        let resp = app
            .clone()
            .oneshot(b.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    fn built(keys: &str) -> (tempfile::TempDir, Built, String) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("keys.json"), keys).unwrap();
        // Keep traffic.jsonl and the failover log inside the test directory: `build`
        // would write them to the user's real data directory.
        let b = build_with(d.path(), 1919, false, d.path().join("data")).unwrap();
        let token = config::control_token(d.path()).unwrap();
        (d, b, token)
    }

    #[tokio::test]
    async fn health_ready_and_guarded_routes() {
        let (_d, b, token) = built(r#"["k1","k2"]"#);
        let (s, body) = call(&b.router, "GET", "/health", None, "").await;
        assert_eq!(s, 200);
        assert!(body.contains("\"keys\":2"));
        assert_eq!(call(&b.router, "GET", "/ready", None, "").await.0, 200);
        assert_eq!(call(&b.router, "GET", "/api/status", None, "").await.0, 401);
        let (s, body) = call(&b.router, "GET", "/api/keys", Some(&token), "").await;
        assert_eq!(s, 200);
        assert!(body.contains("k1") && !body.contains(&token));
        assert_eq!(call(&b.router, "GET", "/", None, "").await.0, 200);
    }

    #[tokio::test]
    async fn no_keys_means_not_ready_and_a_503_for_requests() {
        let (_d, b, _t) = built("[]");
        assert_eq!(call(&b.router, "GET", "/ready", None, "").await.0, 503);
        let (s, body) = call(
            &b.router,
            "POST",
            "/v1/chat/completions",
            None,
            r#"{"model":"a/b","messages":[]}"#,
        )
        .await;
        assert_eq!(s, 503);
        assert!(body.contains("no valid keys available"));
    }

    #[tokio::test]
    async fn alias_without_a_selected_model_is_a_400() {
        let (_d, b, _t) = built(r#"["k"]"#);
        let (s, body) = call(
            &b.router,
            "POST",
            "/v1/chat/completions",
            None,
            r#"{"model":"openvidia"}"#,
        )
        .await;
        assert_eq!(s, 400);
        assert!(body.contains("no model selected"));
    }

    #[tokio::test]
    async fn dashboard_can_add_and_remove_keys_and_persists_them() {
        let (d, b, token) = built("[]");
        let (_, body) = call(
            &b.router,
            "POST",
            "/api/keys/add",
            Some(&token),
            r#"{"key":"nvapi-abcdefghijklmnop"}"#,
        )
        .await;
        assert!(body.contains("\"ok\":true"));
        assert!(
            !body.contains("abcdefghijklmnop"),
            "only masked keys come back"
        );
        assert!(
            std::fs::read_to_string(d.path().join("keys.json"))
                .unwrap()
                .contains("abcdefghijklmnop")
        );
        let (_, dup) = call(
            &b.router,
            "POST",
            "/api/keys/add",
            Some(&token),
            r#"{"key":"nvapi-abcdefghijklmnop"}"#,
        )
        .await;
        assert!(dup.contains("already in pool"));
        let (_, rm) = call(
            &b.router,
            "POST",
            "/api/keys/remove",
            Some(&token),
            r#"{"index":0}"#,
        )
        .await;
        assert!(rm.contains("\"keys\":[]"));
    }

    #[tokio::test]
    async fn model_selection_round_trips_and_validates() {
        let (d, b, token) = built("[]");
        let (_, bad) = call(
            &b.router,
            "POST",
            "/api/model",
            Some(&token),
            r#"{"model":"bad id"}"#,
        )
        .await;
        assert!(bad.contains("invalid model id"));
        let (_, ok) = call(
            &b.router,
            "POST",
            "/api/model",
            Some(&token),
            r#"{"model":"a/b"}"#,
        )
        .await;
        assert!(ok.contains("\"ok\":true"));
        assert_eq!(
            std::fs::read_to_string(d.path().join("active_model")).unwrap(),
            "a/b"
        );
        let (_, got) = call(&b.router, "GET", "/api/model", Some(&token), "").await;
        assert!(got.contains("a/b"));
    }

    #[tokio::test]
    async fn restart_needs_the_process_owner() {
        let (_d, b, token) = built("[]");
        assert_eq!(
            call(&b.router, "POST", "/api/restart", Some(&token), "")
                .await
                .0,
            409
        );
        b.state
            .owner_present
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            call(&b.router, "POST", "/api/restart", Some(&token), "")
                .await
                .0,
            200
        );
        assert!(
            b.state
                .restart_requested
                .load(std::sync::atomic::Ordering::Relaxed)
        );
    }

    #[tokio::test]
    async fn status_reports_a_keys_file_that_differs_from_memory() {
        let (d, b, token) = built(r#"["k1","k2"]"#);
        let (_, ok) = call(&b.router, "GET", "/api/status", Some(&token), "").await;
        assert!(ok.contains("\"keys_file_differs\":false"), "{ok}");
        std::fs::write(d.path().join("keys.json"), r#"["k1"]"#).unwrap();
        let (_, cut) = call(&b.router, "GET", "/api/status", Some(&token), "").await;
        assert!(cut.contains("\"keys_file_differs\":true"), "{cut}");
    }

    // The retired active model is replaced and written back (`activemodel.rs`).
    #[tokio::test]
    async fn retired_active_model_is_moved_and_persisted() {
        use ov_rotation::engine::{KeyPool, ModelResult};
        let d = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("keys.json"), r#"["k"]"#).unwrap();
        std::fs::write(d.path().join("active_model"), "old/dead").unwrap();
        std::fs::write(d.path().join("presets.json"), r#"["new/alive"]"#).unwrap();
        let b = build_with(d.path(), 1919, false, data.path().to_path_buf()).unwrap();
        for _ in 0..3 {
            b.state.pool.record_model_result(
                "old/dead",
                ModelResult {
                    status: 410,
                    ..ModelResult::default()
                },
            );
        }
        let new = crate::activemodel::repair_once(&b.state, false).await;
        assert_eq!(new.as_deref(), Some("new/alive"));
        assert_eq!(config::load_active_model(d.path()), "new/alive");
        assert_eq!(b.state.default_model(), "new/alive");
    }
}

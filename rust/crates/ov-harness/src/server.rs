//! Harness HTTP API and the embedded OpenVidia bridge.
//!
//! The API is loopback only and protected by the same control token as the
//! proxy (`/api/*` and `/ops/*`). `serve` starts the multi-provider engine and
//! its proxy listener in the same process, then continuously snapshots its
//! providers and free model catalog into the harness state for native clients.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxPath, State};
use axum::http::{StatusCode, header};
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use ov_app::guard::{Guard, guard_middleware};
use serde_json::{Value, json};

use crate::runtime::{HarnessRuntime, validate_project};
use crate::select::{ModelCandidate, candidate_from_catalog_row};
use crate::state::{ProjectSnapshot, ProviderRow, Worker};

fn ok<T: serde::Serialize>(value: T) -> Response {
    (StatusCode::OK, Json(value)).into_response()
}

fn fail(status: u16, message: impl Into<String>) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
    (status, Json(json!({"ok": false, "error": message.into()}))).into_response()
}

fn internal(error: String) -> Response {
    fail(500, error)
}

async fn health(State(runtime): State<Arc<HarnessRuntime>>) -> Response {
    let state = runtime.snapshot();
    ok(json!({
        "service": "openvidia-harness",
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "active_project": state.active_project().map(|p| p.id.clone()),
        "projects": state.projects.len(),
        "rounds": state.active_project().map(|p| p.rounds.len()).unwrap_or(0),
        "orders": state.active_project().map(ProjectSnapshot::order_count).unwrap_or(0),
        "workers": state.workers.len(),
        "active_workers": state.active_workers(),
        "bridge": state.bridge.as_ref().map(|b| json!({
            "url": b.url,
            "proxy_port": b.proxy_port,
            "api_port": b.api_port,
            "providers": b.providers.len(),
            "models": b.models.len(),
        })),
    }))
}

async fn state(State(runtime): State<Arc<HarnessRuntime>>) -> Response {
    ok(runtime.snapshot())
}

async fn register_project(
    State(runtime): State<Arc<HarnessRuntime>>,
    Json(body): Json<Value>,
) -> Response {
    let Some(root) = body
        .get("root")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
    else {
        return fail(400, "root is required");
    };
    match runtime.register_project(Path::new(root.trim())) {
        Ok(project) => ok(project),
        Err(error) => fail(400, error),
    }
}

async fn rescan(State(runtime): State<Arc<HarnessRuntime>>) -> Response {
    match runtime.rescan() {
        Ok(projects) => ok(json!({"ok": true, "projects": projects})),
        Err(error) => internal(error),
    }
}

async fn orders_validate(
    State(runtime): State<Arc<HarnessRuntime>>,
    Json(body): Json<Value>,
) -> Response {
    let root = body
        .get("root")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            runtime
                .snapshot()
                .active_project()
                .map(|project| PathBuf::from(&project.root))
        });
    let Some(root) = root else {
        return fail(400, "root is required when no project is registered");
    };
    match validate_project(&root) {
        Ok(report) => ok(report),
        Err(error) => fail(400, error),
    }
}

async fn plan_worker(
    State(runtime): State<Arc<HarnessRuntime>>,
    Json(body): Json<Value>,
) -> Response {
    let round = body
        .get("round")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let role = body.get("role").and_then(Value::as_str).unwrap_or_default();
    if round.trim().is_empty() || role.trim().is_empty() {
        return fail(400, "round and role are required");
    }
    let project = body.get("project").and_then(Value::as_str);
    let model = body.get("model").and_then(Value::as_str);
    match runtime.plan_worker(project, round, role, model) {
        Ok(worker) => ok(worker),
        Err(error) => fail(400, error),
    }
}

#[derive(serde::Deserialize)]
struct StartRequest {
    program: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    cwd: Option<String>,
}

async fn start_worker(
    State(runtime): State<Arc<HarnessRuntime>>,
    AxPath(id): AxPath<String>,
    Json(body): Json<StartRequest>,
) -> Response {
    let cwd = body.cwd.as_deref().map(Path::new);
    match runtime.start_worker(&id, &body.program, &body.args, cwd) {
        Ok(worker) => ok(worker),
        Err(error) => fail(400, error),
    }
}

async fn stop_worker(
    State(runtime): State<Arc<HarnessRuntime>>,
    AxPath(id): AxPath<String>,
) -> Response {
    match runtime.stop_worker(&id) {
        Ok(worker) => ok(worker),
        Err(error) => fail(404, error),
    }
}

async fn gate(
    State(runtime): State<Arc<HarnessRuntime>>,
    AxPath(id): AxPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let Some(copy) = body
        .get("copy")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    else {
        return fail(400, "copy is required");
    };
    let repo = body
        .get("repo")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(copy);
    match runtime.run_gate(&id, Path::new(copy), Path::new(repo)) {
        Ok(report) => ok(report),
        Err(error) => fail(400, error),
    }
}

async fn worker_log(
    State(runtime): State<Arc<HarnessRuntime>>,
    AxPath(id): AxPath<String>,
) -> Response {
    match runtime.read_log(&id, 64 * 1024) {
        Ok(text) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            text,
        )
            .into_response(),
        Err(error) => fail(404, error),
    }
}

/// Build the loopback harness API router. The guard needs the actual bound
/// port, so tests and `serve` create it after binding or with the fixed port.
pub fn router(runtime: Arc<HarnessRuntime>, token: &str, port: u16, token_hint: &str) -> Router {
    let guard = Guard::new(token, port, token_hint);
    Router::new()
        .route("/health", get(health))
        .route("/api/state", get(state))
        .route("/api/projects", post(register_project))
        .route("/api/projects/rescan", post(rescan))
        .route("/api/orders/validate", post(orders_validate))
        .route("/api/workers/plan", post(plan_worker))
        .route("/api/workers/{id}/start", post(start_worker))
        .route("/api/workers/{id}/stop", post(stop_worker))
        .route("/api/workers/{id}/gate", post(gate))
        .route("/api/workers/{id}/log", get(worker_log))
        .with_state(runtime)
        .layer(from_fn_with_state(guard, guard_middleware))
}

/// Map the proxy `/api/providers` and `/v1/models` payloads plus the bench
/// cache into the compact snapshot stored in the harness state.
pub fn bridge_snapshot(
    providers_body: &Value,
    models_body: &Value,
    bench_body: &Value,
) -> (Vec<ProviderRow>, Vec<ModelCandidate>) {
    let mut providers = Vec::new();
    for row in providers_body
        .get("providers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        let endpoints = row
            .get("endpoints")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        providers.push(ProviderRow {
            id: id.to_string(),
            prefix: row
                .get("prefix")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            label: row
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_string(),
            keys: row.get("keys").and_then(Value::as_u64).unwrap_or(0) as usize,
            live_keys: row.get("live_keys").and_then(Value::as_u64).unwrap_or(0) as usize,
            catalog_models: row
                .pointer("/catalog/models")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            healthy_endpoints: row
                .get("healthy_endpoints")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            total_endpoints: endpoints,
            catalog_error: row
                .pointer("/catalog/error")
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }
    let mut quality = std::collections::HashMap::new();
    for row in bench_body
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(model), Some(score)) = (
            row.get("model").and_then(Value::as_str),
            row.get("quality").and_then(Value::as_f64),
        ) {
            quality.insert(model.to_string(), score);
        }
    }
    let mut models: Vec<ModelCandidate> = models_body
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(candidate_from_catalog_row)
        .filter(|candidate| candidate.free)
        .collect();
    for model in &mut models {
        if let Some(score) = quality.get(&model.id) {
            model.quality = Some(*score);
        }
    }
    (providers, models)
}

/// One refresh from the live proxy bridge to the persisted harness state.
pub async fn refresh_bridge(
    runtime: &HarnessRuntime,
    client: &reqwest::Client,
    bridge_url: &str,
    token: &str,
    proxy_port: u16,
    api_port: u16,
) -> Result<(), String> {
    let providers_response = client
        .get(format!("{bridge_url}/api/providers"))
        .header("X-OpenVidia-Token", token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let providers_bytes = providers_response
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    let providers: Value = serde_json::from_slice(&providers_bytes).map_err(|e| e.to_string())?;
    let models_response = client
        .get(format!("{bridge_url}/v1/models"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let models_bytes = models_response.bytes().await.map_err(|e| e.to_string())?;
    let models: Value = serde_json::from_slice(&models_bytes).map_err(|e| e.to_string())?;
    let home = ov_config_core::paths::home_dir();
    let (banco, ranking) = ov_app::bench::default_paths(&home);
    let bench = ov_app::bench::load(&banco, &ranking, ov_app::bench::now_s());
    let (providers, models) = bridge_snapshot(&providers, &models, &bench);
    runtime.set_bridge(bridge_url, proxy_port, api_port, providers, models)
}

fn spawn_bridge_refresh(
    runtime: Arc<HarnessRuntime>,
    bridge_url: String,
    token: String,
    proxy_port: u16,
    api_port: u16,
) {
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        // Wait briefly for the embedded proxy listener to accept requests.
        tokio::time::sleep(Duration::from_millis(200)).await;
        loop {
            if let Err(error) =
                refresh_bridge(&runtime, &client, &bridge_url, &token, proxy_port, api_port).await
            {
                eprintln!("harness bridge refresh: {error}");
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

#[derive(Clone, Debug)]
pub struct ServeOptions {
    pub root: Option<PathBuf>,
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub proxy_port: u16,
    pub api_port: u16,
}

/// Run the headless harness: embedded OpenVidia bridge + harness HTTP API.
pub async fn serve(options: ServeOptions) -> Result<(), String> {
    let runtime = Arc::new(HarnessRuntime::open(&options.state_dir)?);
    if let Some(root) = &options.root {
        runtime.register_project(root)?;
    }
    let built = ov_app::app::build(&options.config_dir, options.proxy_port, true)?;
    let proxy = ov_app::server::start(options.proxy_port, built.router.clone()).await?;
    let proxy_port = proxy.port;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", options.api_port))
        .await
        .map_err(|error| format!("harness API failed to bind: {error}"))?;
    let api_port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let token = ov_app::config::control_token(&options.config_dir)
        .map_err(|error| format!("cannot read or create the control token: {error}"))?;
    let token_hint = ov_app::config::control_token_path(&options.config_dir)
        .display()
        .to_string();
    let app = router(runtime.clone(), &token, api_port, &token_hint);
    let bridge_url = format!("http://127.0.0.1:{proxy_port}");
    spawn_bridge_refresh(
        runtime.clone(),
        bridge_url.clone(),
        token.clone(),
        proxy_port,
        api_port,
    );
    eprintln!("openvidia-harness listening on http://127.0.0.1:{api_port} (token: {token_hint})");
    eprintln!("embedded OpenVidia bridge on {bridge_url}/v1");
    let shutdown = async {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let mut term = signal(SignalKind::terminate()).ok();
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = async {
                    if let Some(sig) = term.as_mut() {
                        sig.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|error| error.to_string())?;
    proxy.shutdown(Duration::from_secs(5)).await;
    Ok(())
}

pub fn worker_summary(worker: &Worker) -> Value {
    json!({
        "id": worker.id,
        "project": worker.project,
        "round": worker.round,
        "role": worker.role,
        "model": worker.model,
        "status": worker.status.label(),
        "pid": worker.pid,
        "exit_code": worker.exit_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    struct Api {
        _state: tempfile::TempDir,
        app: Router,
        token: String,
    }

    fn api() -> Api {
        let state = tempfile::tempdir().unwrap();
        let runtime = Arc::new(HarnessRuntime::open(state.path()).unwrap());
        let token = "harness-test-token".to_string();
        let app = router(runtime, &token, 1918, "~/.config/openvidia/control_token");
        Api {
            _state: state,
            app,
            token,
        }
    }

    async fn call(
        app: &Router,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "localhost:1918");
        if let Some(token) = token {
            builder = builder.header("x-openvidia-token", token);
        }
        let body = if let Some(body) = body {
            builder = builder.header("content-type", "application/json");
            Body::from(body.to_string())
        } else {
            Body::empty()
        };
        let resp = app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[test]
    fn snapshot_maps_providers_models_and_bench_quality() {
        let providers = json!({"providers": [{
            "id": "openrouter", "prefix": "on-opr", "label": "OpenRouter",
            "keys": 4, "live_keys": 4, "healthy_endpoints": 1,
            "endpoints": [{"healthy": true}], "catalog": {"models": 12, "error": null}
        }]});
        let models = json!({"data": [
            {"id": "on-opr/nvidia/nemotron:free", "provider": "openrouter", "free": true},
            {"id": "on-opr/paid/model", "provider": "openrouter", "free": false},
            {"id": "openvidia"}
        ]});
        let bench = json!({"models": [{"model": "on-opr/nvidia/nemotron:free", "quality": 0.9}]});
        let (providers, models) = bridge_snapshot(&providers, &models, &bench);
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].catalog_models, 12);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].quality, Some(0.9));
    }

    #[tokio::test]
    async fn api_requires_token_and_scans_plans_workers() {
        let api = api();
        let (status, _) = call(&api.app, "GET", "/health", None, None).await;
        assert_eq!(status, 200);
        let (status, _) = call(&api.app, "GET", "/api/state", None, None).await;
        assert_eq!(status, 401);
        let (status, _) = call(&api.app, "GET", "/api/state", Some(&api.token), None).await;
        assert_eq!(status, 200);

        let project = tempfile::tempdir().unwrap();
        let round = project.path().join("docs/squadra/giro-1");
        std::fs::create_dir_all(&round).unwrap();
        std::fs::write(
            round.join("alpha.md"),
            "---\nmodello: auto\ntipo: file\nfile:\n  - src/a.rs\n---\nGOAL: do it\n\n1. Exactly this.\n\nCHECK:\n- file exists\n",
        )
        .unwrap();
        let root = project.path().to_string_lossy().into_owned();
        let (status, registered) = call(
            &api.app,
            "POST",
            "/api/projects",
            Some(&api.token),
            Some(json!({"root": root})),
        )
        .await;
        assert_eq!(status, 200, "{registered}");
        let (status, validation) = call(
            &api.app,
            "POST",
            "/api/orders/validate",
            Some(&api.token),
            Some(json!({"root": root})),
        )
        .await;
        assert_eq!(status, 200, "{validation}");
        assert_eq!(validation["ok"], json!(true));
        assert_eq!(validation["orders"], json!(1));
        let (status, worker) = call(
            &api.app,
            "POST",
            "/api/workers/plan",
            Some(&api.token),
            Some(json!({"round": "giro-1", "role": "alpha", "model": "on-nim/test"})),
        )
        .await;
        assert_eq!(status, 200, "{worker}");
        let id = worker["id"].as_str().unwrap();
        assert_eq!(worker["status"], json!("queued"));
        let (status, started) = call(
            &api.app,
            "POST",
            &format!("/api/workers/{id}/start"),
            Some(&api.token),
            Some(json!({"program": "sh", "args": ["-c", "echo api-worker"]})),
        )
        .await;
        assert_eq!(status, 200, "{started}");
        assert_eq!(started["status"], json!("running"));
    }
}

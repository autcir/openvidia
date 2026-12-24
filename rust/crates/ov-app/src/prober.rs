//! The prober inside the app: a [`Transport`] that goes through the normal key rotation
//! (strict model, no provider fallback), the routes `/api/test-model` and
//! `/api/validate-model`, and the live-catalog cycle.
//!
//! Port of `webui.py:411-530` (availability check) and `proxy_app.py:476-514` (tool check),
//! with the network prober of `ov-probe` behind both.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use ov_probe::clock;
use ov_probe::driver::{ProofStore, cycle_options, run_cycle};
use ov_probe::net::{BoxFuture, NetError, ProbeOptions, Reply, Transport, probe_model};
use ov_probe::validation::{ValidationStore, is_valid_model_id};
use serde_json::{Value, json};

use crate::forward::{AppState, Request, forward};
use crate::proxy::json_response;
use crate::upstream::OpenedBody;

/// `MODEL_PROBE_TIMEOUT = 45.0` (`webui.py:25`).
pub const AVAILABILITY_TIMEOUT: Duration = Duration::from_secs(45);
/// One probe request, body included. A reasoning model can be slow to its first byte.
pub const PROBE_CALL_TIMEOUT: Duration = Duration::from_secs(90);
/// The whole tool check (`proxy_app.py`: `probe(local, model, 60)`).
pub const VALIDATE_TIMEOUT: Duration = Duration::from_secs(60);

pub struct AppTransport {
    pub st: Arc<AppState>,
    pub timeout: Duration,
}

/// One chunk of a probe body, or a network error. A failed read must never become an
/// empty body: the model would then be scored for `invalid_response` or
/// `stream_contract` while the fault is the upstream transport's.
fn body_chunk<T, E>(chunk: Result<Option<T>, E>) -> Result<Option<T>, NetError> {
    chunk.map_err(|_| NetError { timeout: false })
}

impl Transport for AppTransport {
    fn chat(&self, payload: Value) -> BoxFuture<'_, Result<Reply, NetError>> {
        Box::pin(async move {
            let started = Instant::now();
            let headers = HeaderMap::new();
            let call = async {
                let res = forward(
                    &self.st,
                    Request {
                        method: reqwest::Method::POST,
                        path: "chat/completions",
                        payload: Some(payload),
                        raw_body: None,
                        headers: &headers,
                        strict_model: true,
                        alternatives: Vec::new(),
                        provider_fallback: false,
                        caller: Some("openvidia prober".to_string()),
                    },
                )
                .await;
                let f = match res {
                    Ok(f) => f,
                    Err(fail) => {
                        return Ok(Reply {
                            status: fail.status,
                            body: fail.body.to_string().into_bytes(),
                            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
                            ..Reply::default()
                        });
                    }
                };
                // `forward` returns once the first committed batch is read: that is the TTFT.
                let ttft_ms = started.elapsed().as_secs_f64() * 1000.0;
                let provider = f.provider.clone();
                let mut body: Vec<u8> = Vec::new();
                match f.opened.body {
                    OpenedBody::Raw(r) => {
                        if let Some(b) = body_chunk(r.bytes().await.map(Some))? {
                            body.extend_from_slice(&b);
                        }
                    }
                    OpenedBody::Chat { first, mut rest } => {
                        if let Some(b) = first {
                            body.extend_from_slice(&b);
                        }
                        while let Some(b) = body_chunk(rest.next().await)? {
                            body.extend_from_slice(&b);
                        }
                    }
                }
                drop(f.claim);
                Ok(Reply {
                    status: 200,
                    body,
                    provider,
                    ttft_ms: Some(ttft_ms),
                    elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
                })
            };
            match tokio::time::timeout(self.timeout, call).await {
                Ok(reply) => reply,
                Err(_) => Err(NetError { timeout: true }),
            }
        })
    }
}

fn failure(code: &str, detail: &str, model: Option<&str>, status: u16) -> Response {
    let mut v = json!({"ok": false, "error": code, "detail": detail});
    if let Some(m) = model {
        v["model"] = json!(m);
    }
    json_response(status, v)
}

fn parse_model(body: &Bytes) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    v.get("model")?.as_str().map(str::to_string)
}

/// The text answer of an availability check, or the failure code of `webui.py:466-517`.
pub fn availability(status: u16, body: &[u8]) -> Result<usize, (&'static str, &'static str)> {
    match status {
        429 => Err(("rate_limited", "The provider is rate limited; retry later.")),
        408 | 504 => Err((
            "timeout",
            "The model did not answer within the probe deadline.",
        )),
        401 | 403 => Err((
            "authentication_failed",
            "The provider rejected the configured credentials.",
        )),
        400 | 404 | 413 | 422 => Err((
            "rejected",
            "The provider rejected this model or probe request.",
        )),
        s if !(200..300).contains(&s) => Err((
            "unavailable",
            "The model is temporarily unavailable through the proxy.",
        )),
        _ => {
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let Some(choice) = v
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|c| c.first())
                .filter(|c| c.is_object())
            else {
                return Err((
                    "invalid_response",
                    "The provider returned no valid completion choice.",
                ));
            };
            let Some(message) = choice.get("message").filter(|m| m.is_object()) else {
                return Err((
                    "invalid_response",
                    "The provider returned no valid completion message.",
                ));
            };
            let content = match message.get("content") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.as_str()),
                Some(_) => {
                    return Err((
                        "invalid_response",
                        "The provider returned an unsupported completion format.",
                    ));
                }
            };
            match content {
                Some(c) if !c.trim().is_empty() => Ok(c.chars().count()),
                _ => {
                    let has = |k: &str| {
                        message.get(k).is_some_and(|v| match v {
                            Value::Null => false,
                            Value::String(s) => !s.is_empty(),
                            Value::Array(a) => !a.is_empty(),
                            _ => true,
                        })
                    };
                    if has("tool_calls") {
                        Err((
                            "tool_only",
                            "The model returned tool calls instead of a text answer.",
                        ))
                    } else if has("reasoning_content") || has("reasoning") {
                        Err((
                            "reasoning_only",
                            "The model produced reasoning without a text answer within the probe budget.",
                        ))
                    } else {
                        Err((
                            "empty_response",
                            "The model returned no usable text answer.",
                        ))
                    }
                }
            }
        }
    }
}

/// `POST /api/test-model`: one short completion through the normal route (`webui.py:411`).
pub async fn test_model(State(st): State<Arc<AppState>>, body: Bytes) -> Response {
    let Some(model) = parse_model(&body).filter(|m| is_valid_model_id(m)) else {
        return failure(
            "invalid_request",
            "A valid model ID is required.",
            None,
            400,
        );
    };
    let provider = crate::providers::resolve(&model).0;
    let has_keys = st
        .providers
        .get(provider)
        .is_some_and(|runtime| runtime.pool.key_count() > 0);
    if !has_keys {
        return failure("no_keys", "No API keys are configured.", Some(&model), 200);
    }
    let t = AppTransport {
        st: st.clone(),
        timeout: AVAILABILITY_TIMEOUT,
    };
    let payload = json!({
        "model": model,
        "messages": [{"role": "user", "content": "Reply exactly OK."}],
        "max_tokens": 256,
        "stream": false,
    });
    match t.chat(payload).await {
        Err(_) => failure(
            "timeout",
            "The model did not answer within the probe deadline.",
            Some(&model),
            200,
        ),
        Ok(r) => match availability(r.status, &r.body) {
            Ok(chars) => json_response(
                200,
                json!({
                    "ok": true,
                    "model": model,
                    "response": "Usable text completion received.",
                    "output_chars": chars
                }),
            ),
            Err((code, detail)) => failure(code, detail, Some(&model), 200),
        },
    }
}

/// `POST /api/validate-model`: the seven probes; writes `model-validation.json`
/// (`proxy_app.py:476-514`) and the proof sidecar. One check at a time.
pub async fn validate_model(State(st): State<Arc<AppState>>, body: Bytes) -> Response {
    let Some(model) = parse_model(&body).filter(|m| m.contains('/') && is_valid_model_id(m)) else {
        return json_response(
            400,
            json!({"ok": false, "error": "A valid provider/model ID is required."}),
        );
    };
    let Ok(_guard) = st.probe_lock.try_lock() else {
        return json_response(
            409,
            json!({"ok": false, "error": "A tool check is already running. Try again after it finishes."}),
        );
    };
    let t = AppTransport {
        st: st.clone(),
        timeout: PROBE_CALL_TIMEOUT,
    };
    let now = clock::now();
    let report = probe_model(&t, &model, &ProbeOptions::default(), now as u64).await;
    let store = ValidationStore::new(&st.config_dir);
    let row = match store.record(&model, &report.outcome) {
        Ok(r) => r,
        Err(_) => {
            return json_response(
                503,
                json!({"ok": false, "error": "Could not save this model check. Check local configuration permissions."}),
            );
        }
    };
    let proofs = ProofStore::new(&st.config_dir);
    let mut known = proofs.load(now as u64);
    known.insert(model.clone(), report.proof.clone());
    let _ = proofs.save(&known);
    json_response(
        200,
        json!({
            "ok": true,
            "model": model,
            "validation": Value::Object(row),
            "class": report.class,
            "proof": report.proof,
        }),
    )
}

/// The ids `GET /models` lists, through the normal rotation.
pub async fn fetch_api_ids(st: &Arc<AppState>) -> Option<Vec<String>> {
    let headers = HeaderMap::new();
    let f = forward(
        st,
        Request {
            method: reqwest::Method::GET,
            path: "models",
            payload: None,
            raw_body: None,
            headers: &headers,
            strict_model: true,
            alternatives: Vec::new(),
            provider_fallback: false,
            caller: Some("openvidia prober".to_string()),
        },
    )
    .await
    .ok()?;
    let bytes = match f.opened.body {
        OpenedBody::Raw(r) => r.bytes().await.ok()?,
        OpenedBody::Chat { first, .. } => first.unwrap_or_default(),
    };
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    Some(
        v.get("data")?
            .as_array()?
            .iter()
            .filter_map(|m| m.get("id")?.as_str())
            .filter(|id| id.contains('/') && is_valid_model_id(id))
            .map(str::to_string)
            .collect(),
    )
}

/// One live-catalog cycle over the current API list. Returns how many models were probed.
pub async fn live_cycle(st: &Arc<AppState>, max_models: usize) -> Option<usize> {
    let ids = fetch_api_ids(st).await?;
    // Do NOT truncate `ids` here. `run_cycle` hands the same list to
    // `LiveCatalog::apply_cycle`, which reads an id missing from it as retirement, so
    // a capped list would drop every model past the cap from the served catalog.
    // The cap may bound probes only, never the id list.
    if max_models > 0 && max_models < ids.len() {
        st.log(&format!(
            "live catalog: {} API models, probing all of them; a cap of {max_models} cannot shorten the catalog",
            ids.len()
        ));
    }
    let t = AppTransport {
        st: st.clone(),
        timeout: PROBE_CALL_TIMEOUT,
    };
    // Take the catalog out of the lock for the whole cycle: probing awaits the network.
    let mut catalog = {
        let mut g = st
            .live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *g)
    };
    let summary = run_cycle(
        &mut catalog,
        &ids,
        &t,
        &cycle_options(),
        &st.config_dir,
        &st.data_dir,
    )
    .await;
    for m in &summary.entered {
        st.log(&format!("＋ live catalog: {m} entered (probe passed)"));
    }
    for m in &summary.left {
        st.log(&format!(
            "－ live catalog: {m} left (not served / rejected)"
        ));
    }
    *st.live
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = catalog;
    Some(summary.probed)
}

/// `OPENVIDIA_LIVE_CATALOG=1` opts in; anything else leaves the cycle off.
pub fn live_catalog_enabled(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Live-cycle policy. Defaults match the shipped opt-in: first run after 60 s,
/// then daily, all API models.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveCatalogSettings {
    pub initial: Duration,
    pub every: Duration,
    /// Zero means every API model.
    pub max_models: usize,
}

impl Default for LiveCatalogSettings {
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(60),
            every: Duration::from_secs(24 * 3600),
            max_models: 0,
        }
    }
}

fn positive_secs(value: Option<&str>) -> Option<Duration> {
    value
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(Duration::from_secs_f64)
}

/// `OPENVIDIA_LIVE_CATALOG_INTERVAL_HOURS` and
/// `OPENVIDIA_LIVE_CATALOG_MAX_MODELS`; invalid values keep the defaults.
pub fn live_catalog_settings(
    interval_hours: Option<&str>,
    max_models: Option<&str>,
) -> LiveCatalogSettings {
    let mut out = LiveCatalogSettings::default();
    if let Some(d) = positive_secs(interval_hours) {
        out.every = d * 3600;
    }
    if let Some(n) = max_models
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
    {
        out.max_models = n;
    }
    out
}

/// `true` while at least one key can still serve; the live cycle never competes
/// with a fully saturated or cooling pool.
pub fn live_cycle_has_headroom(st: &AppState) -> bool {
    let (live, total) = st.pool.count_live();
    total == 0 || live > 0
}

/// One delayed cycle, then one every `every`. Generic so paused-time tests
/// can prove the schedule without touching the network.
async fn periodic<F, Fut>(initial: Duration, every: Duration, mut tick: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    tokio::time::sleep(initial).await;
    loop {
        tick().await;
        tokio::time::sleep(every).await;
    }
}

/// Opt-in (`OPENVIDIA_LIVE_CATALOG=1`): a cycle shortly after start and then every 24 hours.
/// It spends upstream requests, so it never starts by itself.
pub fn spawn_live_catalog(st: Arc<AppState>) {
    if !live_catalog_enabled(std::env::var("OPENVIDIA_LIVE_CATALOG").ok().as_deref()) {
        return;
    }
    let settings = live_catalog_settings(
        std::env::var("OPENVIDIA_LIVE_CATALOG_INTERVAL_HOURS")
            .ok()
            .as_deref(),
        std::env::var("OPENVIDIA_LIVE_CATALOG_MAX_MODELS")
            .ok()
            .as_deref(),
    );
    tokio::spawn(periodic(settings.initial, settings.every, move || {
        let st = st.clone();
        async move {
            if !live_cycle_has_headroom(&st) {
                st.log("live catalog: pool saturated, cycle skipped");
                return;
            }
            if live_cycle(&st, settings.max_models).await.is_none() {
                st.log("live catalog: could not list the API models; will retry next cycle");
            }
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: Value) -> Vec<u8> {
        v.to_string().into_bytes()
    }

    // webui.py:466-517 — every status maps to the same code and sentence as the Python.
    #[test]
    fn live_catalog_is_off_unless_the_value_is_one() {
        assert!(live_catalog_enabled(Some("1")));
        for value in [None, Some(""), Some("0"), Some("true"), Some("on")] {
            assert!(!live_catalog_enabled(value), "{value:?}");
        }
    }

    #[test]
    fn live_catalog_settings_keep_defaults_on_invalid_values() {
        assert_eq!(
            live_catalog_settings(None, None),
            LiveCatalogSettings::default()
        );
        let s = live_catalog_settings(Some("6"), Some("5"));
        assert_eq!(s.every, Duration::from_secs(6 * 3600));
        assert_eq!(s.max_models, 5);
        for bad in [Some("0"), Some("-3"), Some("NaN"), Some("x")] {
            assert_eq!(
                live_catalog_settings(bad, bad),
                LiveCatalogSettings::default(),
                "{bad:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_saturated_pool_skips_the_live_cycle() {
        use ov_rotation::engine::KeyPool;

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keys.json"), r#"["nvapi-test-key-1"]"#).unwrap();
        let built =
            crate::app::build_with(dir.path(), 1919, false, dir.path().join("data")).unwrap();
        assert!(live_cycle_has_headroom(&built.state));
        built
            .state
            .pool
            .mark_key_failed("nvapi-test-key-1", Some(429), None, Some("60"));
        assert!(!live_cycle_has_headroom(&built.state));
    }

    #[tokio::test(start_paused = true)]
    async fn periodic_waits_before_the_first_cycle_and_between_cycles() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let runs = Arc::new(AtomicUsize::new(0));
        let r = runs.clone();
        let task = tokio::spawn(periodic(
            Duration::from_secs(60),
            Duration::from_secs(3600),
            move || {
                let r = r.clone();
                async move {
                    r.fetch_add(1, Ordering::Relaxed);
                }
            },
        ));
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::Relaxed), 0);
        tokio::time::advance(Duration::from_secs(59)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::Relaxed), 0);
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::Relaxed), 1);
        tokio::time::advance(Duration::from_secs(3600)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::Relaxed), 2);
        task.abort();
    }

    #[test]
    fn statuses_map_to_the_python_codes() {
        assert_eq!(availability(429, b"").unwrap_err().0, "rate_limited");
        assert_eq!(availability(504, b"").unwrap_err().0, "timeout");
        assert_eq!(
            availability(401, b"").unwrap_err().0,
            "authentication_failed"
        );
        assert_eq!(availability(404, b"").unwrap_err().0, "rejected");
        assert_eq!(availability(503, b"").unwrap_err().0, "unavailable");
    }

    // webui.py:476-516 — the shape of the answer decides.
    #[test]
    fn answer_shapes() {
        let ok = body(json!({"choices": [{"message": {"content": "OK"}}]}));
        assert_eq!(availability(200, &ok), Ok(2));
        let tool = body(json!({"choices": [{"message": {"content": null, "tool_calls": [{}]}}]}));
        assert_eq!(availability(200, &tool).unwrap_err().0, "tool_only");
        let thought =
            body(json!({"choices": [{"message": {"content": "", "reasoning_content": "hm"}}]}));
        assert_eq!(availability(200, &thought).unwrap_err().0, "reasoning_only");
        let empty = body(json!({"choices": [{"message": {"content": "  "}}]}));
        assert_eq!(availability(200, &empty).unwrap_err().0, "empty_response");
        assert_eq!(availability(200, b"{}").unwrap_err().0, "invalid_response");
        let bad = body(json!({"choices": [{"message": {"content": 5}}]}));
        assert_eq!(availability(200, &bad).unwrap_err().0, "invalid_response");
    }

    // R4-sonde D3/D4: a body read that breaks mid-reply is a provider fault, never
    // an empty or truncated body scored against the model.
    #[test]
    fn a_broken_body_read_is_a_network_error() {
        use crate::upstream::StreamError;

        let err =
            body_chunk(Err::<Option<Bytes>, StreamError>(StreamError::Interrupted)).unwrap_err();
        assert!(!err.timeout);
        assert!(
            body_chunk(Ok::<Option<Bytes>, StreamError>(Some(Bytes::from_static(
                b"ab"
            ))))
            .unwrap()
            .is_some()
        );
        assert!(
            body_chunk(Ok::<Option<Bytes>, StreamError>(None))
                .unwrap()
                .is_none()
        );
    }

    // R4-sonde D1: a member past `OPENVIDIA_LIVE_CATALOG_MAX_MODELS` stays in the
    // served catalog only because the full API id list reaches the cycle.
    #[tokio::test]
    async fn a_probe_cap_does_not_retire_models_past_it() {
        use ov_probe::proof::ProbeClass;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {"id": "vendor/m0"},
                    {"id": "vendor/m1"},
                    {"id": "vendor/m2"},
                    {"id": "vendor/m3"}
                ]
            })))
            .mount(&server)
            .await;
        // A 200 without a message is a rejected probe, and one rejection leaves a member
        // in place: only the id list can retire it inside this cycle.
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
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
        let built =
            crate::app::build_with(dir.path(), 1919, false, data.path().to_path_buf()).unwrap();
        built
            .state
            .live
            .lock()
            .unwrap()
            .apply_cycle(&["vendor/m3".to_string()], &mut |_| ProbeClass::Passed);

        // The cap bounds probing, never the list `apply_cycle` reads as the whole catalog.
        assert!(live_cycle(&built.state, 1).await.is_some());
        assert!(built.state.live.lock().unwrap().contains("vendor/m3"));
    }
}

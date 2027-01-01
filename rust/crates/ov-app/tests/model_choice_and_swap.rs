//! Defects measured live on 2026-12-07: the model named by the client was ignored on
//! `/v1/messages` and `/v1/responses`, and an end-of-life model (410) or an open circuit
//! never swapped to a model that works. Upstream is a wiremock server; every directory is
//! a temporary one.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use ov_app::activemodel;
use ov_app::app::{Built, build_with};
use ov_app::traffic::{Outcome, TrafficSample};
use ov_rotation::engine::{KeyPool, ModelResult};
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const DEAD: &str = "deepseek-ai/deepseek-v4-flash";
const ALIVE: &str = "thinkingmachines/inkling-2-small";
const LIGHTNING: &str = "nvidia/nemotron-3.5-lightning-30b-a3b";
const KIMI: &str = "moonshotai/kimi-k3.1-pro";

struct Env {
    _dir: tempfile::TempDir,
    _data: tempfile::TempDir,
    data_path: std::path::PathBuf,
    built: Built,
    server: MockServer,
}

async fn env(active: &str, options: Option<Value>, presets: Value) -> Env {
    env_full(active, options, presets, None).await
}

async fn env_with_routing(routing: Value) -> Env {
    env_full(ALIVE, None, json!([]), Some(routing)).await
}

async fn env_full(
    active: &str,
    options: Option<Value>,
    presets: Value,
    routing: Option<Value>,
) -> Env {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keys.json"), r#"["nvapi-test-key-1"]"#).unwrap();
    std::fs::write(dir.path().join("active_model"), active).unwrap();
    std::fs::write(dir.path().join("presets.json"), presets.to_string()).unwrap();
    std::fs::write(
        dir.path().join("endpoints.json"),
        json!({"endpoints": [format!("{}/v1", server.uri())]}).to_string(),
    )
    .unwrap();
    if let Some(o) = options {
        std::fs::write(dir.path().join("model_options.json"), o.to_string()).unwrap();
    }
    if let Some(r) = routing {
        std::fs::write(dir.path().join("instradamento.json"), r.to_string()).unwrap();
    }
    // Without it the routes read the bench of whoever runs the tests.
    std::fs::write(dir.path().join("banco.json"), "{}").unwrap();
    let data_path = data.path().to_path_buf();
    let built = build_with(dir.path(), 1919, false, data_path.clone()).unwrap();
    Env {
        _dir: dir,
        _data: data,
        data_path,
        built,
        server,
    }
}

fn chat_ok(model: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "model": model,
        "choices": [{"index": 0, "finish_reason": "stop",
                     "message": {"role": "assistant", "content": "hello"}}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}
    }))
}

async fn post(app: &Router, uri: &str, body: Value) -> (u16, axum::http::HeaderMap, Value) {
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
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, value)
}

async fn mount_model(server: &MockServer, model: &str, template: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({"model": model})))
        .respond_with(template)
        .mount(server)
        .await;
}

async fn get_guarded(app: &Router, uri: &str, token: &str) -> (u16, Value) {
    let req = Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", "localhost:1919")
        .header(ov_app::guard::TOKEN_HEADER, token)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn served_traffic_is_measured_and_exposed_without_prompts() {
    let e = env(ALIVE, None, json!([])).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let (status, _, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({"model": ALIVE, "messages": [{"role": "user", "content": "zebra-prompt-9f3"}]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let token = std::fs::read_to_string(&e.built.token_path).unwrap();
    let (status, traffic) = get_guarded(&e.built.router, "/ops/traffic", token.trim()).await;
    assert_eq!(status, 200, "{traffic}");
    let row = &traffic["models"][0];
    assert_eq!(row["model"], ALIVE);
    assert_eq!(row["samples"], 1);
    assert_eq!(row["complete"], 1);
    assert_eq!(row["completion_tokens"], 1);
    assert!(
        !traffic.to_string().contains("zebra-prompt-9f3"),
        "no prompt content in metrics"
    );
}

// Defect 1. `/v1/messages` with an explicit NVIDIA model runs on that model, not on the
// (retired) active one.
#[tokio::test]
async fn messages_uses_the_model_in_the_request() {
    let e = env(DEAD, None, json!([])).await;
    mount_model(
        &e.server,
        DEAD,
        ResponseTemplate::new(410).set_body_string("end of life"),
    )
    .await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let (status, _, body) = post(
        &e.built.router,
        "/v1/messages",
        json!({"model": ALIVE, "max_tokens": 16,
               "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["type"], json!("message"));
}

// Defect 1, Codex side.
#[tokio::test]
async fn responses_uses_the_model_in_the_request() {
    let e = env(DEAD, None, json!([])).await;
    mount_model(
        &e.server,
        DEAD,
        ResponseTemplate::new(410).set_body_string("end of life"),
    )
    .await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/responses",
        json!({"model": ALIVE, "input": "hi"}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        headers
            .get("x-openvidia-served-model")
            .unwrap()
            .to_str()
            .unwrap(),
        ALIVE
    );
}

// A client alias (`claude-*`, `gpt-*`, `openvidia`) has no provider prefix and still means
// "the model the user selected" (`anthropic_shim.py:195-198`).
#[tokio::test]
async fn client_aliases_still_use_the_active_model() {
    let e = env(ALIVE, None, json!([])).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let (status, _, body) = post(
        &e.built.router,
        "/v1/messages",
        json!({"model": "claude-sonnet-4-5", "max_tokens": 16,
               "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
}

fn automatic_routes() -> Value {
    json!({"rotte": {
        "classificazione:facile:breve": [{"agente": "", "modello": LIGHTNING}],
        "codice:medio:breve": [{"agente": "", "modello": ALIVE}],
        "ragionamento:difficile:breve": [{"agente": "", "modello": KIMI}]
    }})
}

#[tokio::test]
async fn aliases_are_routed_from_the_request_content_on_every_protocol() {
    let cases = [
        (
            "/v1/chat/completions",
            json!({"model": "openvidia", "messages": [{"role": "user", "content": "Classifica questo testo come positivo, negativo o neutro: servizio gentile. Rispondi solo con l'etichetta."}]}),
            LIGHTNING,
        ),
        (
            "/v1/messages",
            json!({"model": "claude-sonnet-4-5", "max_tokens": 16, "messages": [{"role": "user", "content": "Classifica questo testo come positivo, negativo o neutro: servizio gentile. Rispondi solo con l'etichetta."}]}),
            LIGHTNING,
        ),
        (
            "/v1/responses",
            json!({"model": "gpt-5", "input": "Scrivi una funzione Python chiamata somma che accetta a e b."}),
            ALIVE,
        ),
        (
            "/v1/chat/completions",
            json!({"model": "openvidia", "messages": [{"role": "user", "content": "Analizza e dimostra con attenzione perché questa architettura distribuita è sicura."}]}),
            KIMI,
        ),
    ];
    for (uri, body, expected) in cases {
        let e = env_with_routing(automatic_routes()).await;
        mount_model(&e.server, expected, chat_ok(expected)).await;
        let requested = body["model"].clone();
        let (status, _, out) = post(&e.built.router, uri, body).await;
        assert_eq!(status, 200, "{uri}: {out}");
        let text = std::fs::read_to_string(e.data_path.join("traffic.jsonl")).unwrap();
        let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(last["requested_model"], requested, "{uri}");
        assert_eq!(last["served_model"], json!(expected), "{uri}");
    }
}

#[tokio::test]
async fn explicit_models_bypass_only_automatic_classification() {
    let e = env_with_routing(automatic_routes()).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let (status, _, out) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({"model": ALIVE, "messages": [{"role": "user", "content": "Classifica questo testo come positivo o negativo. Rispondi solo con l'etichetta."}]}),
    )
    .await;
    assert_eq!(status, 200, "{out}");
}

// Defect 2. An open circuit with `fallback: auto` swaps to a model of an equal class
// (`proxy_app.py:845-880`), names the swap in the headers and logs it.
#[tokio::test]
async fn open_circuit_swaps_to_a_working_model() {
    let opts = json!({"fallback": "auto", "model_classes": {DEAD: "strong", ALIVE: "strong"}});
    let e = env(DEAD, Some(opts), json!([ALIVE])).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    for _ in 0..3 {
        e.built.state.pool.record_model_result(
            DEAD,
            ModelResult {
                status: 410,
                ..ModelResult::default()
            },
        );
    }
    assert!(e.built.state.pool.is_model_circuit_open(DEAD));
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({"model": DEAD, "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        headers
            .get("x-openvidia-served-model")
            .unwrap()
            .to_str()
            .unwrap(),
        ALIVE
    );
    assert_eq!(
        headers
            .get("x-openvidia-failover")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("{DEAD} -> {ALIVE}; motivo=circuit")
    );
    let log = std::fs::read_to_string(e.data_path.join("failover.jsonl")).unwrap();
    assert!(log.contains(ALIVE) && log.contains("circuit"));
}

// Defect 2, the exact reported case: the retired model answers 410 "end of life" until its
// circuit opens, then the next request is served by the working model.
#[tokio::test]
async fn end_of_life_410_ends_in_a_swap() {
    let opts = json!({"fallback": "auto", "model_classes": {DEAD: "strong", ALIVE: "strong"}});
    let e = env(DEAD, Some(opts), json!([ALIVE])).await;
    mount_model(
        &e.server,
        DEAD,
        ResponseTemplate::new(410).set_body_json(json!({"detail": "end of life"})),
    )
    .await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let mut served = None;
    for _ in 0..8 {
        let (status, headers, _) = post(
            &e.built.router,
            "/v1/chat/completions",
            json!({"model": DEAD, "messages": [{"role": "user", "content": "hi"}]}),
        )
        .await;
        if status == 200 {
            served = headers
                .get("x-openvidia-served-model")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            break;
        }
        assert_ne!(status, 200);
    }
    assert_eq!(
        served.as_deref(),
        Some(ALIVE),
        "the 410 model must be swapped out"
    );
}

// Protocol paths fall back to a configured provider before any output, and name
// the provider in the header; their streaming forms never replay.
#[tokio::test]
async fn protocol_paths_try_the_configured_provider() {
    for uri in ["/v1/messages", "/v1/responses"] {
        let e = env(ALIVE, None, json!([])).await;
        mount_model(
            &e.server,
            ALIVE,
            ResponseTemplate::new(429).set_body_json(json!({"detail": "rate"})),
        )
        .await;
        let provider = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(chat_ok("fallback/model"))
            .mount(&provider)
            .await;
        std::fs::write(
            e.built.state.config_dir.join("providers.json"),
            json!([{"name": "other", "base_url": format!("{}/v1", provider.uri()),
                    "api_key_env": "PATH", "models": {"fallback/model": ALIVE}}])
            .to_string(),
        )
        .unwrap();
        let body = if uri == "/v1/messages" {
            json!({"model": ALIVE, "max_tokens": 16,
                   "messages": [{"role": "user", "content": "hi"}]})
        } else {
            json!({"model": ALIVE, "input": "hi"})
        };
        let (status, headers, out) = post(&e.built.router, uri, body).await;
        assert_eq!(status, 200, "{uri}: {out}");
        assert_eq!(
            headers
                .get("x-openvidia-provider")
                .and_then(|v| v.to_str().ok()),
            Some("other"),
            "{uri}"
        );
    }
}

// `fallback: off` (the shipped default) keeps the honest 503 with Retry-After
// (`failover.py:168-177`; the strict header is covered by `swap.rs` unit tests).
#[tokio::test]
async fn swap_is_refused_when_off() {
    let e = env(DEAD, None, json!([ALIVE])).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    for _ in 0..3 {
        e.built.state.pool.record_model_result(
            DEAD,
            ModelResult {
                status: 410,
                ..ModelResult::default()
            },
        );
    }
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({"model": DEAD, "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(status, 503);
    assert!(headers.get("retry-after").is_some());
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("fallback disabled")
    );
}

// 13 Dec, the measured case: `moonshotai/kimi-k3.1-pro` answered 404 ("404 page not found")
// to 15.9k requests in one hour while `stepfun-ai/step-5-preview`, the configured
// `fallback_to` target, was healthy. A 404 is not a bad request: the provider does not
// serve the model right now, so the configured fallback has to answer instead.
#[tokio::test]
async fn a_404_reaches_the_configured_fallback() {
    const TARGET: &str = "stepfun-ai/step-5-preview";
    let opts = json!({
        "fallback": "on",
        "per_model": {KIMI: {"fallback_to": [TARGET]}},
    });
    let e = env(KIMI, Some(opts), json!([KIMI])).await;
    mount_model(
        &e.server,
        KIMI,
        ResponseTemplate::new(404).set_body_string("404 page not found"),
    )
    .await;
    mount_model(&e.server, TARGET, chat_ok(TARGET)).await;
    let (status, headers, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({"model": KIMI, "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        headers
            .get("x-openvidia-served-model")
            .unwrap()
            .to_str()
            .unwrap(),
        TARGET
    );
    assert_eq!(
        headers
            .get("x-openvidia-failover")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("{KIMI} -> {TARGET}; motivo=not-served")
    );
    let log = std::fs::read_to_string(e.data_path.join("failover.jsonl")).unwrap();
    assert!(log.contains("not-served"), "{log}");
}

// Without a configured fallback the client still gets the 404, never a silent swap.
#[tokio::test]
async fn a_404_without_a_fallback_is_returned_as_is() {
    let opts = json!({"fallback": "off"});
    let e = env(KIMI, Some(opts), json!([KIMI])).await;
    mount_model(
        &e.server,
        KIMI,
        ResponseTemplate::new(404).set_body_string("404 page not found"),
    )
    .await;
    let (status, _, body) = post(
        &e.built.router,
        "/v1/chat/completions",
        json!({"model": KIMI, "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(status, 404, "{body}");
}

// 25 Dec, the measured case: the active model was withdrawn with a 404, not with a 410, so the
// alias `openvidia` answered 404 for as long as nobody opened the dashboard.
#[tokio::test]
async fn an_active_model_withdrawn_with_a_404_is_replaced() {
    let e = env(KIMI, None, json!([KIMI, ALIVE])).await;
    mount_model(
        &e.server,
        KIMI,
        ResponseTemplate::new(404).set_body_string("Not found for account"),
    )
    .await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": "hi"}]});
    for _ in 0..2 {
        let (status, _, _) = post(&e.built.router, "/v1/chat/completions", ask.clone()).await;
        assert_eq!(status, 404);
    }
    // Two answers can be a mistake of the provider: the choice of the user stays.
    assert_eq!(activemodel::repair_once(&e.built.state, false).await, None);
    post(&e.built.router, "/v1/chat/completions", ask.clone()).await;
    let new = activemodel::repair_once(&e.built.state, false).await;
    assert_eq!(new.as_deref(), Some(ALIVE));
    let (status, _, body) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["model"], ALIVE);
}

fn failed(model: &str) -> TrafficSample {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    TrafficSample {
        ts,
        requested_model: model.into(),
        served_model: model.into(),
        provider: None,
        ttft_s: None,
        total_s: 90.0,
        completion_tokens: None,
        outcome: Outcome::HttpError,
        status: Some(504),
        client: None,
        client_addr: None,
        reason: None,
    }
}

const HARD: &str = "Analizza e dimostra la sicurezza di questa architettura.";

// 2026-12-23: both models of the hard routes had not answered for days, their circuits were closed
// again after two minutes, and every hard request waited for the whole timeout.
#[tokio::test]
async fn a_route_skips_a_model_that_only_failed_lately() {
    let route = |models: &[&str]| {
        let entries: Vec<Value> = models.iter().map(|m| json!({"modello": m})).collect();
        json!({"rotte": {"ragionamento:difficile:breve": entries}})
    };
    let e = env_with_routing(route(&[KIMI, LIGHTNING])).await;
    mount_model(&e.server, KIMI, chat_ok(KIMI)).await;
    mount_model(&e.server, LIGHTNING, chat_ok(LIGHTNING)).await;
    for _ in 0..5 {
        e.built.state.traffic.record(failed(KIMI));
    }
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": HARD}]});
    let (status, headers, body) = post(&e.built.router, "/v1/chat/completions", ask.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers["x-openvidia-served-model"], LIGHTNING);

    // The table is read again: with only the silent model the answer is an immediate 503.
    std::fs::write(
        e._dir.path().join("instradamento.json"),
        route(&[KIMI]).to_string(),
    )
    .unwrap();
    let (status, headers, _) = post(&e.built.router, "/v1/chat/completions", ask.clone()).await;
    assert_eq!(status, 503);
    assert!(headers.contains_key("retry-after"));

    // A half-written table changes nothing.
    std::fs::write(e._dir.path().join("instradamento.json"), "{\"rotte\": {").unwrap();
    let (status, _, _) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 503);
}

fn hard_route(models: &[&str]) -> Value {
    let entries: Vec<Value> = models.iter().map(|m| json!({"modello": m})).collect();
    json!({"rotte": {"ragionamento:difficile:breve": entries}})
}

fn write_bench(e: &Env, scores: &[(&str, f64)]) {
    let timed: Vec<_> = scores.iter().map(|(m, score)| (*m, *score, 100)).collect();
    write_timed_bench(e, &timed);
}

fn write_timed_bench(e: &Env, scores: &[(&str, f64, u32)]) {
    let models: serde_json::Map<String, Value> = scores
        .iter()
        .map(|(m, score, seconds)| {
            let hard = json!({"ruoli": {"difficile": {"punteggio": score, "secondi": seconds, "dettaglio": {"a": "8/8", "b": "8/8", "c": "6/8"}}}});
            (format!("openvidia/{m}"), hard)
        })
        .collect();
    std::fs::write(
        e._dir.path().join("banco.json"),
        json!({"modelli": models}).to_string(),
    )
    .unwrap();
}

async fn asked_times(e: &Env, model: &str) -> usize {
    let requests = e.server.received_requests().await.unwrap();
    requests
        .iter()
        .filter(|r| {
            serde_json::from_slice::<Value>(&r.body).is_ok_and(|body| body["model"] == model)
        })
        .count()
}

// 2026-12-24: the first model of the hard routes disappeared from the provider and the next ones
// were silent. Every hard question paid for all of them and came back with an error.
#[tokio::test]
async fn a_hard_question_reaches_a_model_as_good_as_the_missing_ones() {
    let gone = || ResponseTemplate::new(404).set_body_string("Not found for account");
    let e = env_with_routing(hard_route(&[KIMI, DEAD])).await;
    write_bench(&e, &[(KIMI, 0.75), (LIGHTNING, 0.4), (ALIVE, 1.0)]);
    mount_model(&e.server, KIMI, gone()).await;
    mount_model(&e.server, DEAD, gone()).await;
    mount_model(&e.server, LIGHTNING, chat_ok(LIGHTNING)).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": HARD}]});
    let (status, headers, body) = post(&e.built.router, "/v1/chat/completions", ask.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers["x-openvidia-served-model"], ALIVE);
    assert_eq!(
        headers["x-openvidia-failover"],
        format!("{KIMI} -> {ALIVE}; motivo=not-served")
    );

    // The missing models rest: the next question goes straight to the one that answers.
    let (status, headers, _) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 200);
    assert_eq!(headers["x-openvidia-served-model"], ALIVE);
    assert_eq!(asked_times(&e, KIMI).await, 1);
    assert_eq!(asked_times(&e, DEAD).await, 1);
    assert_eq!(asked_times(&e, LIGHTNING).await, 0, "a weaker model");
}

// 2026-12-24: every replacement was good enough. The slowest ones came first and used up the question.
#[tokio::test]
async fn among_good_enough_models_the_quickest_at_hard_tasks_answers() {
    let e = env_with_routing(hard_route(&[KIMI])).await;
    let bench = [
        (KIMI, 0.75, 98),
        (DEAD, 1.0, 1801),
        (ALIVE, 0.775, 178),
        (LIGHTNING, 0.4, 9),
    ];
    write_timed_bench(&e, &bench);
    let gone = ResponseTemplate::new(404).set_body_string("Not found for account");
    mount_model(&e.server, KIMI, gone).await;
    for model in [DEAD, ALIVE, LIGHTNING] {
        mount_model(&e.server, model, chat_ok(model)).await;
    }
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": HARD}]});
    let (status, headers, body) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers["x-openvidia-served-model"], ALIVE);
}

#[tokio::test]
async fn a_stream_moves_to_the_next_model_before_the_first_byte() {
    let e = env_with_routing(hard_route(&[KIMI, ALIVE])).await;
    mount_model(
        &e.server,
        KIMI,
        ResponseTemplate::new(404).set_body_string("404 page not found"),
    )
    .await;
    let chunk = json!({"choices": [{"index": 0, "delta": {"content": "hello"}}]});
    let sse = format!("data: {chunk}\n\ndata: [DONE]\n\n");
    mount_model(
        &e.server,
        ALIVE,
        ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"),
    )
    .await;
    for uri in ["/v1/chat/completions", "/v1/messages"] {
        let (status, _, _) = post(
            &e.built.router,
            uri,
            json!({"model": "openvidia", "stream": true, "max_tokens": 16,
                   "messages": [{"role": "user", "content": HARD}]}),
        )
        .await;
        assert_eq!(status, 200, "{uri}");
    }
    assert_eq!(asked_times(&e, ALIVE).await, 2);
    assert_eq!(asked_times(&e, KIMI).await, 1);
}

fn quiet(e: &Env) {
    let first_word = &e.built.state.first_word_ms;
    first_word.store(800, std::sync::atomic::Ordering::Relaxed);
}

// 2026-12-24: two silent models used 125 of the 170 seconds, and the third had no time to write.
#[tokio::test]
async fn a_silent_model_does_not_use_up_the_time_of_the_next_one() {
    let e = env_with_routing(hard_route(&[KIMI, ALIVE])).await;
    quiet(&e);
    let never = std::time::Duration::from_secs(60);
    mount_model(&e.server, KIMI, chat_ok(KIMI).set_delay(never)).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": HARD}]});
    let started = std::time::Instant::now();
    let (status, headers, body) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers["x-openvidia-served-model"], ALIVE);
    assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
    assert!(e.built.state.pool.is_resting(KIMI));
    let (live, valid) = e.built.state.pool.count_live();
    assert_eq!((live, valid), (1, 1), "the key is free again");
}

#[tokio::test]
async fn a_retired_model_rests_like_a_missing_one() {
    let e = env_with_routing(hard_route(&[KIMI, ALIVE])).await;
    let retired = "The model has reached its end of life and is no longer available.";
    let retired = ResponseTemplate::new(410).set_body_string(retired);
    mount_model(&e.server, KIMI, retired).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": HARD}]});
    let (status, headers, body) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 200, "{body}");
    let said = headers["x-openvidia-failover"].to_str().unwrap();
    assert!(said.ends_with("motivo=not-served"), "{said}");
    assert!(e.built.state.pool.is_resting(KIMI));
}

// 2026-12-24: the best model of the bench spent 3000 tokens thinking. The client got 200 and no word.
#[tokio::test]
async fn a_model_that_only_thinks_gives_way_to_one_that_answers() {
    let thinks = || {
        let piece = json!({"choices": [{"index": 0, "delta": {"reasoning_content": "hm"}}]});
        let end = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "length"}]});
        let sse = format!("data: {piece}\n\ndata: {end}\n\ndata: [DONE]\n\n");
        ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream")
    };
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": HARD}]});
    let e = env_with_routing(hard_route(&[KIMI, ALIVE])).await;
    mount_model(&e.server, KIMI, thinks()).await;
    mount_model(&e.server, ALIVE, chat_ok(ALIVE)).await;
    let (status, headers, body) = post(&e.built.router, "/v1/chat/completions", ask.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers["x-openvidia-served-model"], ALIVE);
    let said = headers["x-openvidia-failover"].to_str().unwrap();
    assert!(said.ends_with("motivo=only-thinking"), "{said}");
    assert!(e.built.state.pool.is_resting(KIMI));
    assert_eq!(asked_times(&e, KIMI).await, 1, "another key thinks as much");

    // Alone, it gives what it has: the reasoning, and the reason why it stopped.
    let e = env_with_routing(hard_route(&[KIMI])).await;
    mount_model(&e.server, KIMI, thinks()).await;
    let (status, _, body) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["choices"][0]["finish_reason"], "length");
}

// The client wants one JSON; the provider is asked for a stream, so silence shows at once.
#[tokio::test]
async fn a_whole_answer_is_put_together_from_a_stream() {
    let e = env_with_routing(hard_route(&[ALIVE])).await;
    let piece =
        |text: &str| json!({"id": "c1", "choices": [{"index": 0, "delta": {"content": text}}]});
    let sse = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        piece("he"),
        piece("llo")
    );
    let streamed = ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream");
    mount_model(&e.server, ALIVE, streamed).await;
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": HARD}]});
    let (status, headers, body) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["choices"][0]["message"]["content"], "hello");
    let sent = &e.server.received_requests().await.unwrap()[0].body;
    let sent: Value = serde_json::from_slice(sent).unwrap();
    assert_eq!(sent["stream"], true);
}

// A rest is an order of preference, never a refusal.
#[tokio::test]
async fn a_resting_model_still_answers_when_it_is_the_only_one() {
    let e = env_with_routing(hard_route(&[KIMI])).await;
    mount_model(&e.server, KIMI, chat_ok(KIMI)).await;
    let pool = &e.built.state.pool;
    pool.rest_model(KIMI, std::time::Duration::from_secs(300));
    assert!(pool.is_resting(KIMI));
    let ask = json!({"model": "openvidia", "messages": [{"role": "user", "content": HARD}]});
    let (status, _, body) = post(&e.built.router, "/v1/chat/completions", ask).await;
    assert_eq!(status, 200, "{body}");
    assert!(!pool.is_resting(KIMI), "an answer ends the rest");
}

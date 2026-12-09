//! `/v1/models` replay: one enriched source for both client formats, local
//! evidence only, live health and swaps. Upstream is wiremock; every directory
//! is temporary.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use ov_app::app::{Built, build_with_catalog};
use ov_app::catalog::{BuildCatalog, SOURCE};
use ov_rotation::engine::{KeyPool, ModelResult};
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Env {
    _dir: tempfile::TempDir,
    _data: tempfile::TempDir,
    built: Built,
    _server: MockServer,
}

fn fresh_cache(dir: &std::path::Path, models: Value) {
    let body = json!({
        "schema_version": 2,
        "source": SOURCE,
        "refreshed_at": ov_probe::clock::now(),
        "models": models,
    });
    std::fs::write(dir.join("build-catalog.json"), body.to_string()).unwrap();
}

async fn env(upstream: Value, cache: Option<Value>, keys: &str) -> Env {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(upstream))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keys.json"), keys).unwrap();
    std::fs::write(
        dir.path().join("endpoints.json"),
        json!({"endpoints": [format!("{}/v1", server.uri())]}).to_string(),
    )
    .unwrap();
    let catalog = match cache {
        Some(models) => {
            fresh_cache(dir.path(), models);
            BuildCatalog::with_source(dir.path(), SOURCE.to_string(), true)
        }
        // No cache: stay off the network, the summary still comes back stale.
        None => BuildCatalog::offline(dir.path()),
    };
    let built =
        build_with_catalog(dir.path(), 1919, false, data.path().to_path_buf(), catalog).unwrap();
    Env {
        _dir: dir,
        _data: data,
        built,
        _server: server,
    }
}

async fn get_models(app: &Router) -> (u16, Value) {
    let req = Request::builder()
        .method("GET")
        .uri("/v1/models")
        .header("host", "localhost:1919")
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

fn ids(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

// test_catalog_route.py: the upstream `models` copy is dropped, both lists come
// from one enriched source, health and evidence stay local.
#[tokio::test]
async fn one_enriched_source_feeds_both_client_formats() {
    let e = env(
        json!({
            "data": [
                {"id": "vendor/current"},
                {"id": "vendor/legacy", "validation": {"status": "passed"}}
            ],
            "models": [{"id": "obsolete/compatibility-copy"}]
        }),
        Some(json!({
            "vendor/current": {
                "updated_at": ov_probe::clock::iso_utc(ov_probe::clock::now()),
                "use_cases": ["Tool Use"],
                "endpoint_kind": "free_chat",
                "source": SOURCE,
                "display_name": "Current"
            }
        })),
        r#"["nvapi-test-key-1"]"#,
    )
    .await;
    let (status, body) = get_models(&e.built.router).await;
    assert_eq!(status, 200, "{body}");
    let expected = vec![
        "openvidia".to_string(),
        "vendor/current".to_string(),
        "vendor/legacy".to_string(),
    ];
    assert_eq!(ids(&body["data"]), expected);
    assert_eq!(ids(&body["models"]), expected);
    assert_eq!(body["data"][0], body["models"][0]);
    assert_eq!(body["data"][1]["catalog"]["display_name"], json!("Current"));
    assert_eq!(body["models"][1]["catalog"], body["data"][1]["catalog"]);
    assert_eq!(body["data"][1]["slug"], json!("vendor/current"));
    assert!(body["data"][2].get("validation").is_none());
    assert_eq!(body["catalog"]["scope"], json!("latest_page"));
    assert_eq!(body["catalog"]["matched_models"], json!(1));
    assert_eq!(body["catalog"]["stale"], json!(false));
}

// The route reads the live model health and the failover log the proxy wrote.
#[tokio::test]
async fn health_and_swaps_annotate_both_lists() {
    let e = env(
        json!({"data": [{"id": "vendor/current"}]}),
        None,
        r#"["nvapi-test-key-1"]"#,
    )
    .await;
    e.built.state.pool.record_model_result(
        "vendor/current",
        ModelResult {
            status: 503,
            ..ModelResult::default()
        },
    );
    let row = json!({
        "ts": ov_probe::clock::iso_utc(ov_probe::clock::now().floor()),
        "requested": "vendor/current",
        "served": "vendor/other",
        "reason": "rotation",
    });
    std::fs::write(
        e.built.state.data_dir.join("failover.jsonl"),
        format!("{row}\n{row}\n"),
    )
    .unwrap();
    let (status, body) = get_models(&e.built.router).await;
    assert_eq!(status, 200, "{body}");
    for list in ["data", "models"] {
        let health = &body[list][1]["health"];
        assert_eq!(health["requests"], json!(1));
        assert_eq!(health["success"], json!(0));
        assert_eq!(health["gateway_timeouts"], json!(1));
        assert_eq!(health["rate_limited"], json!(0));
        assert_eq!(health["too_slow"], json!(0));
        assert_eq!(health["failure_rate"], json!(1.0));
        assert_eq!(health["circuit_open"], json!(false));
        assert_eq!(health["consecutive_failures"], json!(1));
        assert_eq!(body[list][1]["failovers_24h"], json!(2));
    }
}

#[tokio::test]
async fn no_keys_is_still_503() {
    let e = env(json!({"data": []}), None, "[]").await;
    let (status, body) = get_models(&e.built.router).await;
    assert_eq!(status, 503);
    assert_eq!(body["error"], json!("no keys"));
}

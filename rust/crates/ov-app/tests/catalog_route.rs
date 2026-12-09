//! Build metadata replay against the real Next Flight fixtures: listing, one
//! detail fetch, the API intersection and the on-disk cache. A local HTTP server
//! stands in for build.nvidia.com.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::routing::get;
use ov_app::catalog::BuildCatalog;
use serde_json::{Value, json};

const GLM_LIST: &str = include_str!("../../../../tests/fixtures/nvidia-build-glm-list.html");
const GLM_DETAIL: &str = include_str!("../../../../tests/fixtures/nvidia-build-glm-detail.html");
const CANONICAL: &str = "z-ai/glm-5.3-flash";

struct Upstream {
    base: String,
    hits: Arc<AtomicUsize>,
    _task: tokio::task::JoinHandle<()>,
}

async fn serve(listing: &'static str, detail: &'static str) -> Upstream {
    let hits = Arc::new(AtomicUsize::new(0));
    let h1 = hits.clone();
    let h2 = hits.clone();
    let app = Router::new()
        .route(
            "/models",
            get(move || {
                let h = h1.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    listing
                }
            }),
        )
        .route(
            "/{*path}",
            get(move || {
                let h = h2.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    detail
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Upstream {
        base: format!("http://{addr}"),
        hits,
        _task: task,
    }
}

fn source(up: &Upstream) -> String {
    format!("{}/models", up.base)
}

fn models() -> Vec<Value> {
    vec![json!({"id": CANONICAL}), json!({"id": "old/chat"})]
}

// test_catalog.py: the detail schema resolves the slug to the API id, and the
// list itself never invents a row.
#[tokio::test]
async fn detail_schema_resolves_only_the_api_intersection() {
    let up = serve(GLM_LIST, GLM_DETAIL).await;
    let dir = tempfile::tempdir().unwrap();
    let catalog = BuildCatalog::with_source(dir.path(), source(&up), true);
    let mut list = models();
    let info = catalog.enrich(&mut list).await;
    assert_eq!(list[0]["catalog"]["display_name"], json!("glm-5-3-flash"));
    assert_eq!(
        list[0]["catalog"]["api_model_source"],
        json!(format!("{}/z-ai/glm-5-3-flash", up.base))
    );
    assert!(list[1].get("catalog").is_none());
    assert_eq!(info["matched_models"], json!(1));
    assert_eq!(up.hits.load(Ordering::SeqCst), 2, "listing and one detail");
}

#[tokio::test]
async fn second_call_and_second_instance_reuse_the_disk_cache() {
    let up = serve(GLM_LIST, GLM_DETAIL).await;
    let dir = tempfile::tempdir().unwrap();
    let first = BuildCatalog::with_source(dir.path(), source(&up), true);
    let mut list = models();
    first.enrich(&mut list).await;
    let after_first = up.hits.load(Ordering::SeqCst);
    first.enrich(&mut list).await;
    assert_eq!(up.hits.load(Ordering::SeqCst), after_first);

    let second = BuildCatalog::with_source(dir.path(), source(&up), true);
    let mut again = models();
    let info = second.enrich(&mut again).await;
    assert_eq!(up.hits.load(Ordering::SeqCst), after_first);
    assert_eq!(again[0]["catalog"]["display_name"], json!("glm-5-3-flash"));
    assert_eq!(info["stale"], json!(false));
}

// A detail page may name an id the live API does not serve: it must not appear.
#[tokio::test]
async fn a_detail_id_absent_from_the_api_never_appears() {
    let up = serve(GLM_LIST, GLM_DETAIL).await;
    let dir = tempfile::tempdir().unwrap();
    let catalog = BuildCatalog::with_source(dir.path(), source(&up), true);
    let mut list = vec![json!({"id": "old/chat"})];
    let info = catalog.enrich(&mut list).await;
    assert_eq!(list, vec![json!({"id": "old/chat"})]);
    assert_eq!(info["matched_models"], json!(0));
}

// An unknown page is a failure, not an empty success; the API list still ships.
#[tokio::test]
async fn a_broken_page_keeps_the_api_list_visible() {
    let up = serve("<html>new unsupported schema</html>", GLM_DETAIL).await;
    let dir = tempfile::tempdir().unwrap();
    let catalog = BuildCatalog::with_source(dir.path(), source(&up), true);
    let mut list = models();
    let info = catalog.enrich(&mut list).await;
    assert_eq!(list, models());
    assert_eq!(info["matched_models"], json!(0));
    assert_eq!(info["refreshed_at"], Value::Null);
    assert_eq!(info["stale"], json!(true));
}

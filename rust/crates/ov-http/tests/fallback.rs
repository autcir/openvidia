//! Wave 2 criteria 7 and 9: provider fallback over real sockets (wiremock and a
//! small tokio server), the commit rule, and no secret in anything returned.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::{self, Empty};
use ov_http::client::{ClientConfig, build_client};
use ov_http::provider::{ProviderConfig, try_fallback};
use ov_http::redact::scrub;
use ov_http::relay::{RelayOutcome, relay_stream, relay_with_fallback};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "backup-key-0123456789abcdef";
const LIMIT: Duration = Duration::from_secs(5);

fn payload() -> Map<String, Value> {
    match json!({"model":"vendor/primary","stream":true,"messages":[]}) {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn provider(base: &str) -> ProviderConfig {
    let map = match json!({"vendor/primary":"backup-model"}) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    ProviderConfig::new("backup", base, KEY, map)
}

/// Answers 200 with chunked headers, optionally one chunk, then closes the
/// connection without the terminating chunk: the body breaks mid-stream.
async fn broken_stream_server(first: Option<&'static str>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                            transfer-encoding: chunked\r\nconnection: close\r\n\r\n";
                let _ = sock.write_all(head.as_bytes()).await;
                if let Some(c) = first {
                    let _ = sock
                        .write_all(format!("{:x}\r\n{c}\r\n", c.len()).as_bytes())
                        .await;
                }
                let _ = sock.flush().await;
                let _ = sock.shutdown().await;
            });
        }
    });
    addr
}

fn client() -> reqwest::Client {
    build_client(&ClientConfig::default()).unwrap()
}

#[tokio::test]
async fn fallback_rewrites_model_and_sends_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .and(header("user-agent", "openvidia/2.0"))
        .respond_with(ResponseTemplate::new(200).set_body_string("data: hi\n\n"))
        .expect(1)
        .mount(&server)
        .await;
    let resp = try_fallback(&client(), &payload(), &provider(&server.uri())).await;
    assert!(resp.is_some());
    let seen = server.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&seen[0].body).unwrap();
    assert_eq!(body["model"], "backup-model");
    assert_eq!(body["stream"], true);
}

#[tokio::test]
async fn fallback_returns_none_on_error_status_and_unreachable_host() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    assert!(
        try_fallback(&client(), &payload(), &provider(&server.uri()))
            .await
            .is_none()
    );
    // Port 9 (discard) on loopback is closed: connection refused.
    assert!(
        try_fallback(&client(), &payload(), &provider("http://127.0.0.1:9"))
            .await
            .is_none()
    );
}

/// Criterion 7: the stream breaks after the first chunk; no second provider is asked.
#[tokio::test]
async fn never_replays_after_first_output() {
    let addr = broken_stream_server(Some("data: first\n\n")).await;
    let resp = client()
        .get(format!("http://{addr}/"))
        .send()
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    let outcome = relay_with_fallback(
        resp.bytes_stream(),
        move || async move {
            counter.fetch_add(1, Ordering::SeqCst);
            None::<Empty<Result<Bytes, ()>>>
        },
        &tx,
        LIMIT,
        LIMIT,
    )
    .await;
    assert_eq!(outcome, RelayOutcome::FailedAfterOutput);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    assert_eq!(rx.recv().await.unwrap(), Bytes::from("data: first\n\n"));
}

#[tokio::test]
async fn falls_back_when_failure_is_before_any_output() {
    let addr = broken_stream_server(None).await;
    let resp = client()
        .get(format!("http://{addr}/"))
        .send()
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    let outcome = relay_with_fallback(
        resp.bytes_stream(),
        move || async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Some(stream::iter(vec![Ok::<_, ()>(Bytes::from("from backup"))]))
        },
        &tx,
        LIMIT,
        LIMIT,
    )
    .await;
    assert_eq!(outcome, RelayOutcome::Completed);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(rx.recv().await.unwrap(), Bytes::from("from backup"));
}

#[tokio::test(start_paused = true)]
async fn silence_before_first_byte_is_a_pre_output_failure() {
    let (tx, _rx) = mpsc::channel(1);
    let pending = stream::pending::<Result<Bytes, ()>>();
    let outcome = relay_stream(
        pending,
        &tx,
        Duration::from_secs(180),
        Duration::from_secs(180),
    )
    .await;
    assert_eq!(outcome, RelayOutcome::FailedBeforeOutput);
}

#[tokio::test(start_paused = true)]
async fn silence_between_chunks_is_final() {
    let (tx, mut rx) = mpsc::channel(4);
    let s = stream::iter(vec![Ok::<_, ()>(Bytes::from("a"))]).chain(stream::pending());
    let outcome = relay_stream(s, &tx, Duration::from_secs(180), Duration::from_secs(180)).await;
    assert_eq!(outcome, RelayOutcome::FailedAfterOutput);
    assert_eq!(rx.recv().await.unwrap(), Bytes::from("a"));
}

use futures_util::StreamExt as _;

/// Criterion 9: neither the debug output nor the error text carries the key.
#[tokio::test]
async fn no_secret_in_debug_or_error_text() {
    let p = provider("http://127.0.0.1:9");
    assert!(!format!("{p:?}").contains(KEY));
    let err = client()
        .post("http://127.0.0.1:9/chat/completions")
        .header("Authorization", format!("Bearer {KEY}"))
        .send()
        .await
        .unwrap_err();
    let text = scrub(&format!("{err:?} {err}"), &[KEY]);
    assert!(!text.contains(KEY));
}

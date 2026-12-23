//! Client disconnect and fragmented SSE through the real proxy: the upstream is a
//! small tokio server so the test controls exactly when bytes and the socket end.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use ov_app::app::{Built, build_with};
use ov_rotation::engine::KeyPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tower::ServiceExt;

struct Env {
    _dir: tempfile::TempDir,
    _data: tempfile::TempDir,
    built: Built,
}

fn env(upstream: SocketAddr) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keys.json"), r#"["nvapi-test-key-1"]"#).unwrap();
    std::fs::write(
        dir.path().join("endpoints.json"),
        serde_json::json!({"endpoints": [format!("http://{upstream}/v1")]}).to_string(),
    )
    .unwrap();
    let built = build_with(dir.path(), 1919, false, data.path().to_path_buf()).unwrap();
    Env {
        _dir: dir,
        _data: data,
        built,
    }
}

/// Read the request head, then write `chunks` as one chunked SSE response.
async fn sse_server(chunks: Vec<Vec<u8>>, keep_open: bool) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let chunks = std::sync::Arc::new(chunks);
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let chunks = chunks.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                            transfer-encoding: chunked\r\nconnection: close\r\n\r\n";
                let _ = sock.write_all(head.as_bytes()).await;
                for chunk in chunks.iter() {
                    let _ = sock
                        .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                        .await;
                    let _ = sock.write_all(chunk).await;
                    let _ = sock.write_all(b"\r\n").await;
                    let _ = sock.flush().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let _ = sock.write_all(b"0\r\n\r\n").await;
                let _ = sock.flush().await;
                if keep_open {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            });
        }
    });
    addr
}

async fn chat_body(e: &Env) -> (u16, String) {
    let req = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "localhost:1919")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::json!({"model": "vendor/m", "stream": true, "messages": []}).to_string(),
        ))
        .unwrap();
    let resp = e.built.router.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

// An event split across arbitrary TCP chunks keeps its order and its terminator.
#[tokio::test]
async fn fragmented_sse_keeps_order_and_done() {
    let payload = b"data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
                    data: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\n\
                    data: [DONE]\n\n";
    let chunks: Vec<Vec<u8>> = payload.chunks(7).map(<[u8]>::to_vec).collect();
    let addr = sse_server(chunks, false).await;
    let e = env(addr);
    let (status, body) = chat_body(&e).await;
    assert_eq!(status, 200, "{body}");
    let hel = body.find("\"Hel\"").unwrap();
    let lo = body.find("\"lo\"").unwrap();
    assert!(hel < lo, "{body}");
    assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
    assert_eq!(
        e.built.state.pool.key_views()[0].in_flight,
        0,
        "the claim must be released when the stream ends"
    );
}

// A client that leaves mid-stream releases the key and does not open the model circuit.
#[tokio::test]
async fn client_disconnect_releases_the_claim_and_spares_the_model() {
    let first = b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n".to_vec();
    let addr = sse_server(vec![first], true).await;
    let e = env(addr);
    let req = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "localhost:1919")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::json!({"model": "vendor/m", "stream": true, "messages": []}).to_string(),
        ))
        .unwrap();
    let resp = e.built.router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    // Drop the response body while the upstream is still open.
    drop(resp);
    drop(e.built.router.clone());

    for _ in 0..50 {
        if e.built.state.pool.key_views()[0].in_flight == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        e.built.state.pool.key_views()[0].in_flight,
        0,
        "the claim must be released when the client leaves"
    );
    assert!(
        !e.built.state.pool.is_model_circuit_open("vendor/m"),
        "a client leaving says nothing about the model"
    );

    // The listener is still healthy after the disconnect.
    let probe = TcpStream::connect(addr).await;
    assert!(
        probe.is_ok(),
        "the upstream test server should still accept"
    );
}

// The log has to say why a request never left: with the only key resting nobody was asked.
#[tokio::test]
async fn a_refusal_without_a_free_key_is_logged_with_its_reason() {
    let addr = sse_server(vec![b"data: [DONE]\n\n".to_vec()], false).await;
    let e = env(addr);
    e.built
        .state
        .pool
        .mark_key_failed("nvapi-test-key-1", Some(429), None, Some("60"));
    let (status, body) = chat_body(&e).await;
    assert_eq!(status, 429, "{body}");
    let log = std::fs::read_to_string(e._data.path().join("traffic.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(last["status"], 429);
    assert_eq!(last["reason"], "keys_resting", "{last}");
}

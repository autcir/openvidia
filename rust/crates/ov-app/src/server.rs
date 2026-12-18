//! Loopback listeners on both IP stacks with one shared graceful shutdown.
//! Port of `server_manager.py`: IPv4 loopback is required, IPv6 (`::1`) is best
//! effort, and nothing ever binds a non-loopback address.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Graceful-shutdown wait before tasks are cancelled (`ProxyServer.shutdown`: 12 s).
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(12);

pub struct ProxyServer {
    shutdown: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
    pub port: u16,
    pub ipv6: bool,
}

impl ProxyServer {
    /// Stop accepting, let requests finish, cancel what is left after `grace`.
    /// The grace is one shared deadline for both listeners, not one each: with
    /// 12 s per listener a stop could take 24 s and systemd killed it at 15 s.
    pub async fn shutdown(self, grace: Duration) {
        let _ = self.shutdown.send(true);
        let deadline = tokio::time::Instant::now() + grace;
        for mut task in self.tasks {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if tokio::time::timeout(remaining, &mut task).await.is_err() {
                task.abort();
            }
        }
    }
}

fn serve(listener: TcpListener, app: Router, mut rx: watch::Receiver<bool>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let stop = async move {
            let _ = rx.wait_for(|v| *v).await;
        };
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(stop)
        .await;
    })
}

/// Bind `127.0.0.1:port` (error if it fails) and `[::1]:port` (skipped if it fails).
/// With `port == 0` the OS picks one and IPv6 reuses it.
pub async fn start(port: u16, app: Router) -> Result<ProxyServer, String> {
    let v4 = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .await
        .map_err(|e| format!("proxy failed to bind :{port} (IPv4 loopback): {e}"))?;
    let actual = v4.local_addr().map_err(|e| e.to_string())?.port();
    let v6 = TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, actual)))
        .await
        .ok();
    let (tx, rx) = watch::channel(false);
    let mut tasks = vec![serve(v4, app.clone(), rx.clone())];
    let ipv6 = v6.is_some();
    if let Some(l) = v6 {
        tasks.push(serve(l, app, rx));
    }
    Ok(ProxyServer {
        shutdown: tx,
        tasks,
        port: actual,
        ipv6,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn get_health(addr: SocketAddr) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn serves_on_loopback_and_shuts_down() {
        let app = Router::new().route("/health", get(|| async { "ok" }));
        let server = start(0, app).await.unwrap();
        let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, server.port));
        assert!(get_health(v4).await.starts_with("HTTP/1.1 200"));
        if server.ipv6 {
            let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, server.port));
            assert!(get_health(v6).await.starts_with("HTTP/1.1 200"));
        }
        server.shutdown(Duration::from_secs(5)).await;
        assert!(TcpStream::connect(v4).await.is_err());
    }

    #[tokio::test]
    async fn shutdown_owes_one_shared_grace_not_one_per_listener() {
        use std::time::Instant;

        let app = Router::new().route(
            "/hang",
            get(|| async { std::future::pending::<&str>().await }),
        );
        let server = start(0, app).await.unwrap();
        let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, server.port));
        let mut sockets = vec![TcpStream::connect(v4).await.unwrap()];
        if server.ipv6 {
            let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, server.port));
            sockets.push(TcpStream::connect(v6).await.unwrap());
        }
        for socket in &mut sockets {
            socket
                .write_all(b"GET /hang HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .unwrap();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = Instant::now();
        server.shutdown(Duration::from_millis(150)).await;
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(260),
            "shutdown took {elapsed:?} with {} listeners",
            sockets.len()
        );
    }

    #[tokio::test]
    async fn second_bind_on_a_busy_port_fails_loudly() {
        let app = Router::new();
        let first = start(0, app.clone()).await.unwrap();
        let busy = start(first.port, app).await;
        assert!(busy.is_err());
        first.shutdown(Duration::from_secs(5)).await;
    }
}

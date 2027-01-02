//! `openvidia-rs`: the Rust front door.
//!
//! `foreground`/`serve` own the listener, `setup` edits client configuration,
//! `run` points one child process at the proxy and writes nothing. With no
//! command the launcher opens the dashboard in the system browser, starting
//! the server only when nothing serves the port (ADR-003: no native window
//! and no tray in the first release).

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Duration;

use ov_app::app::{DEFAULT_PORT, build};
use ov_app::{config, run, server, setup};

const HELP: &str = "openvidia-rs: one local address for your own NVIDIA NIM, OpenRouter, TokenRouter and Experiential keys\n\n\
USAGE:\n    openvidia-rs [--port N]              open the dashboard, start the server if needed\n    \
openvidia-rs foreground [--port N]   run the server in the foreground\n    \
openvidia-rs serve [--port N]        alias of foreground\n    \
openvidia-rs setup                   configure opencode and Jcode (backs up first)\n    \
openvidia-rs run <cli> [args...]     run a client against the proxy, writing nothing\n    \
openvidia-rs team <command>          run several OpenCode workers on one project\n    \
openvidia-rs --help | --version\n";

enum Exit {
    Stop,
    Restart,
}

fn parse_port(args: &[String]) -> Result<u16, String> {
    let mut port = std::env::var("OPENVIDIA_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" | "-p" => {
                let v = it.next().ok_or("--port needs a value")?;
                port = v.parse().map_err(|_| format!("invalid port: {v}"))?;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if port == 0 {
        return Err("the port must be between 1 and 65535".to_string());
    }
    Ok(port)
}

async fn proxy_is_serving(port: u16) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(1))
        .build()
    else {
        return false;
    };
    let Ok(response) = client
        .get(format!("http://127.0.0.1:{port}/health"))
        .send()
        .await
    else {
        return false;
    };
    let Ok(text) = response.text().await else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    value.get("service").and_then(|v| v.as_str()) == Some("openvidia")
        && value.get("port").and_then(|v| v.as_u64()) == Some(u64::from(port))
}

fn port_is_open(port: u16) -> bool {
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    TcpStream::connect_timeout(&address, Duration::from_millis(500)).is_ok()
}

fn read_token(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
}

/// The dashboard takes its control token from the URL, like Jupyter; the page
/// moves it into sessionStorage and out of the address bar. Never printed.
/// Ctrl-C, SIGTERM and SIGHUP all mean "drain and stop". SIGTERM is what
/// systemd sends on `stop`/`restart`; the streaming tasks finish within the
/// grace period instead of the process dying mid-response.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        let mut hup = match signal(SignalKind::hangup()) {
            Ok(s) => s,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
            _ = hup.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn dashboard_url(port: u16, token: Option<&str>) -> String {
    match token {
        Some(token) => format!("http://localhost:{port}/?token={token}"),
        None => format!("http://localhost:{port}/"),
    }
}

fn open_browser(url: &str) {
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(url);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("cmd");
        command.args(["/C", "start", "", url]);
        command
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(url);
        command
    };
    if command.spawn().is_err() {
        println!("Could not open the browser; open {url}");
    }
}

/// One process per configuration directory: two servers would race on
/// `keys.json`, the validation cache and the failover log. The lock is
/// advisory and released when the process exits.
fn acquire_instance_lock(dir: &Path) -> Result<std::fs::File, String> {
    use std::fs::TryLockError;

    config::ensure_private_dir(dir);
    let path = dir.join("proxy.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(format!(
            "another openvidia-rs already uses {}; stop it before starting this one",
            dir.display()
        )),
        Err(TryLockError::Error(e)) => Err(format!("cannot lock {}: {e}", path.display())),
    }
}

async fn run_once(port: u16, open_dashboard: bool) -> Result<Exit, String> {
    let dir = config::config_dir();
    let _instance = acquire_instance_lock(&dir)?;
    let repaired = ov_config_core::harden_config_permissions(&dir);
    if !repaired.is_empty() {
        eprintln!(
            "  ✓ tightened permissions on {} (was world-readable)",
            repaired.join(", ")
        );
    }
    let built = build(&dir, port, true)?;
    let keys = built.state.providers.total_keys();
    built.state.owner_present.store(true, Ordering::Relaxed);
    ov_app::prober::spawn_live_catalog(built.state.clone());
    let server = server::start(port, built.router).await?;
    eprintln!(
        "openvidia-rs listening on http://localhost:{} ({keys} keys)",
        server.port
    );
    eprintln!("dashboard token: {}", built.token_path.display());
    // The dashboard is where a first key is added, so a server without keys still starts.
    if keys == 0 {
        eprintln!(
            "no provider keys yet: run `openvidia-rs` to open the dashboard and add one, or write {}",
            dir.join("keys.json").display()
        );
    }
    if open_dashboard {
        let token = read_token(&built.token_path);
        open_browser(&dashboard_url(server.port, token.as_deref()));
    }
    let state = built.state.clone();
    let exit = tokio::select! {
        _ = stop_signal() => Exit::Stop,
        _ = async {
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if state.restart_requested.load(Ordering::Relaxed) {
                    break;
                }
            }
        } => Exit::Restart,
    };
    // Let the restart acknowledgement reach the dashboard before draining.
    tokio::time::sleep(Duration::from_millis(200)).await;
    server.shutdown(server::SHUTDOWN_GRACE).await;
    Ok(exit)
}

async fn launch(port: u16) -> Result<(), String> {
    if proxy_is_serving(port).await {
        let dir = config::config_dir();
        let token = read_token(&config::control_token_path(&dir));
        println!("OpenVidia is already running at http://localhost:{port} — opening the dashboard");
        open_browser(&dashboard_url(port, token.as_deref()));
        return Ok(());
    }
    if port_is_open(port) {
        return Err(format!(
            "Port {port} belongs to another or unhealthy service; it was left untouched"
        ));
    }
    println!(
        "Starting OpenVidia on http://localhost:{port}; the dashboard opens in your browser \
         (no native window or tray in this release)"
    );
    let mut open_dashboard = true;
    loop {
        match run_once(port, open_dashboard).await? {
            Exit::Stop => return Ok(()),
            Exit::Restart => {
                open_dashboard = false;
                eprintln!("restarting");
            }
        }
    }
}

async fn foreground(port: u16) -> Result<(), String> {
    loop {
        match run_once(port, false).await? {
            Exit::Stop => return Ok(()),
            Exit::Restart => eprintln!("restarting"),
        }
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(String::as_str);
    match first {
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
        }
        Some("--version" | "-V" | "version") => {
            println!("openvidia-rs {}", env!("CARGO_PKG_VERSION"));
        }
        Some("setup") => {
            let port = std::env::var("OPENVIDIA_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(DEFAULT_PORT);
            match setup::setup_cmd(port) {
                Ok(()) => {}
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }
        Some("run") => {
            let port = std::env::var("OPENVIDIA_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(DEFAULT_PORT);
            let dir = config::config_dir();
            std::process::exit(run::run_cmd(&args[1..], port, &dir));
        }
        Some("team") => {
            let port = std::env::var("OPENVIDIA_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(DEFAULT_PORT);
            let rest = args[1..].to_vec();
            let mut team = tokio::task::spawn_blocking(move || ov_team::cli::run(&rest, port));
            let code = tokio::select! {
                code = &mut team => code,
                () = stop_signal() => {
                    ov_team::stop();
                    team.await
                }
            };
            std::process::exit(code.unwrap_or(1));
        }
        Some("foreground" | "serve") => match parse_port(&args[1..]) {
            Ok(port) => {
                if let Err(error) = foreground(port).await {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("{error}\n\n{HELP}");
                std::process::exit(2);
            }
        },
        Some("update") => {
            eprintln!(
                "`update` is replaced by binary releases in this build; install a new release instead."
            );
            std::process::exit(2);
        }
        Some(other) if !other.starts_with('-') => {
            eprintln!("✗ unknown command: {other}\n\n{HELP}");
            std::process::exit(2);
        }
        _ => match parse_port(&args) {
            Ok(port) => {
                if let Err(error) = launch(port).await {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("{error}\n\n{HELP}");
                std::process::exit(2);
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_url_carries_the_token_only_when_known() {
        assert_eq!(
            dashboard_url(1919, Some("abc")),
            "http://localhost:1919/?token=abc"
        );
        assert_eq!(dashboard_url(1919, None), "http://localhost:1919/");
    }
}

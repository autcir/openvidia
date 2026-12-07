//! `openvidia-rs`: the Rust front door as a command. Only the foreground owner is
//! ported (`foreground`, `serve`); `setup` and `run` are not, and say so.
//!
//! Starting never rewrites client configuration and never stops an existing
//! listener: if the port is busy the command reports it and exits.

use std::sync::atomic::Ordering;
use std::time::Duration;

use ov_app::app::{DEFAULT_PORT, build};
use ov_app::{config, server};

const HELP: &str = "openvidia-rs: multi-key proxy for NVIDIA NIM (Rust)\n\n\
USAGE:\n    openvidia-rs [foreground|serve] [--port N]\n    openvidia-rs --help | --version\n\n\
`setup` and `run` are not available in this build; use the Python `openvidia` command.\n";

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
    Ok(port)
}

async fn run_once(port: u16) -> Result<Exit, String> {
    let dir = config::config_dir();
    let built = build(&dir, port, true)?;
    let keys = built.state.pool.key_count();
    built.state.owner_present.store(true, Ordering::Relaxed);
    let server = server::start(port, built.router).await?;
    eprintln!(
        "openvidia-rs listening on http://localhost:{} ({keys} keys)",
        server.port
    );
    eprintln!("dashboard token: {}", built.token_path.display());
    let state = built.state.clone();
    ov_app::prober::spawn_live_catalog(state.clone());
    ov_app::activemodel::spawn(state.clone());
    ov_app::keycheck::spawn(state.clone());
    let exit = tokio::select! {
        _ = tokio::signal::ctrl_c() => Exit::Stop,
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

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, rest) = match args.split_first() {
        Some((c, r)) if !c.starts_with('-') => (c.as_str(), r),
        _ => ("foreground", args.as_slice()),
    };
    match cmd {
        "foreground" | "serve" => {}
        "setup" | "run" => {
            eprintln!(
                "`{cmd}` is not available in this build; use the Python `openvidia` command."
            );
            std::process::exit(2);
        }
        _ => {}
    }
    if rest.iter().any(|a| a == "--help" || a == "-h") || cmd == "--help" {
        print!("{HELP}");
        return;
    }
    if rest.iter().any(|a| a == "--version") || cmd == "--version" {
        println!("openvidia-rs {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let port = match parse_port(rest) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}\n\n{HELP}");
            std::process::exit(2);
        }
    };
    loop {
        match run_once(port).await {
            Ok(Exit::Stop) => break,
            Ok(Exit::Restart) => eprintln!("restarting"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
}

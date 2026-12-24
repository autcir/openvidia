//! `openvidia-harness`: native Rust harness like herdr, with TeamSwarm natively
//! ported and the OpenVidia multi-provider engine embedded as its bridge.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use ov_harness::config::load_config;
use ov_harness::round::discover_rounds;
use ov_harness::runtime::{HarnessRuntime, validate_project};
use ov_harness::server::{ServeOptions, serve};
use ov_harness::state::default_state_dir;

const HELP: &str = "openvidia-harness: native Rust desktop harness for OpenVidia and TeamSwarm

USAGE:
    openvidia-harness [--snap FILE]       open the native Rune desktop client
    openvidia-harness serve [OPTIONS]     run the headless runtime and embedded OpenVidia bridge
    openvidia-harness status [OPTIONS]    print the persisted harness state as JSON
    openvidia-harness scan --root DIR     discover and validate orders without writing state
    openvidia-harness validate --root DIR validate every order and exit 1 on errors
    openvidia-harness teamswarm [ARGS...] native TeamSwarm CLI (also installed as `teamswarm`)
    openvidia-harness --version | --help

SERVE OPTIONS:
    --root DIR            project root to register (default: current directory)
    --config-dir DIR      OpenVidia configuration directory (default: ~/.config/openvidia)
    --state-dir DIR       harness state directory (default: ~/.cache/teamswarm/harness)
    --proxy-port PORT     embedded multi-provider bridge port (default: 1919)
    --api-port PORT       harness HTTP API port (default: 1918)

UI ENVIRONMENT:
    OPENVIDIA_HARNESS_ROOT       project root to open
    OPENVIDIA_HARNESS_STATE_DIR  state directory, for the window, serve and teamswarm
";

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn root_or_current(args: &[String]) -> PathBuf {
    arg_value(args, "--root")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn state_dir_or_default(args: &[String]) -> PathBuf {
    arg_value(args, "--state-dir")
        .map(PathBuf::from)
        .unwrap_or_else(default_state_dir)
}

fn status_command(args: &[String]) -> Result<(), String> {
    let root = root_or_current(args);
    let state_dir = state_dir_or_default(args);
    let runtime = HarnessRuntime::open(&state_dir)?;
    let mut state = runtime.snapshot();
    if state.projects.is_empty() {
        let _ = runtime.register_project(&root);
        state = runtime.snapshot();
    }
    let text = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;
    println!("{text}");
    Ok(())
}

fn scan_command(args: &[String]) -> Result<(), String> {
    let root = root_or_current(args);
    let config = load_config(&root)?;
    let rounds = discover_rounds(&root, &config.giri);
    let report = serde_json::json!({
        "root": root.to_string_lossy(),
        "descrizione": config.descrizione,
        "giri": config.giri,
        "gate_steps": config.cancello.len(),
        "rounds": rounds,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn validate_command(args: &[String]) -> Result<(), String> {
    let root = root_or_current(args);
    let report = validate_project(&root)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    if report.ok {
        Ok(())
    } else {
        Err(format!("{} invalid order(s)", report.invalid))
    }
}

fn serve_command(args: &[String]) -> Result<(), String> {
    let root = arg_value(args, "--root").map(PathBuf::from).or_else(|| {
        let current = std::env::current_dir().ok()?;
        current.join(".teamswarm").exists().then_some(current)
    });
    let config_dir = arg_value(args, "--config-dir")
        .map(PathBuf::from)
        .unwrap_or_else(ov_config_core::config_dir);
    let state_dir = state_dir_or_default(args);
    let proxy_port = arg_value(args, "--proxy-port")
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(1919);
    let api_port = arg_value(args, "--api-port")
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(1918);
    let options = ServeOptions {
        root,
        config_dir,
        state_dir,
        proxy_port,
        api_port,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(serve(options))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help" | "-h") => println!("{HELP}"),
        Some("--version" | "-V") => println!("openvidia-harness {}", env!("CARGO_PKG_VERSION")),
        Some("serve") => {
            if let Err(error) = serve_command(&args[1..]) {
                eprintln!("openvidia-harness serve: {error}");
                std::process::exit(1);
            }
        }
        Some("status") => {
            if let Err(error) = status_command(&args[1..]) {
                eprintln!("openvidia-harness status: {error}");
                std::process::exit(1);
            }
        }
        Some("scan") => {
            if let Err(error) = scan_command(&args[1..]) {
                eprintln!("openvidia-harness scan: {error}");
                std::process::exit(1);
            }
        }
        Some("validate") => {
            if let Err(error) = validate_command(&args[1..]) {
                eprintln!("openvidia-harness validate: {error}");
                std::process::exit(1);
            }
        }
        Some("teamswarm") => match ov_harness::cli::run(&args[1..]) {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("teamswarm: {error}");
                std::process::exit(2);
            }
        },
        // Rune parses its own `--snap`, `--scene`, `--tree` flags, so the UI is
        // the default for no arguments and for any Rune flag.
        _ => ov_harness::ui::run(),
    }
}

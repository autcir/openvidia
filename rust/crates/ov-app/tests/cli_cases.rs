//! CLI front-door replay: help, version, argument errors, setup, run and a busy
//! port. Derived from `tests/test_cli.py` and `tests/test_lifecycle.py`; the
//! binary is exercised as a real process with an isolated HOME.

// Every branch of `run` reaps the child through `wait_with_output`; clippy
// cannot trace that through the `try_wait` result.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::zombie_processes
)]

use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn spawn(args: &[&str], home: &Path) -> Child {
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    spawn_in(args, home, &path)
}

fn spawn_in(args: &[&str], home: &Path, path: &std::ffi::OsStr) -> Child {
    Command::new(env!("CARGO_BIN_EXE_openvidia-rs"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("PATH", path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn run(args: &[&str], home: &Path) -> Output {
    let mut child = spawn(args, home);
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.kill().unwrap();
    panic!("openvidia-rs {args:?} did not exit in 20 s");
}

fn config(home: &Path) -> std::path::PathBuf {
    let dir = home.join(".config").join("openvidia");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn help_version_and_unknown_commands() {
    let d = tempfile::tempdir().unwrap();
    let help = run(&["--help"], d.path());
    assert_eq!(help.status.code(), Some(0));
    let text = String::from_utf8_lossy(&help.stdout);
    for expected in ["foreground", "setup", "run <cli>", "--version"] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }

    let version = run(&["--version"], d.path());
    assert_eq!(version.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&version.stdout).contains(env!("CARGO_PKG_VERSION")));

    let unknown = run(&["definitely-not-a-command"], d.path());
    assert_eq!(unknown.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown command"));

    let bad_port = run(&["--port", "0"], d.path());
    assert_eq!(bad_port.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_port.stderr).contains("between 1 and 65535"));

    let update = run(&["update"], d.path());
    assert_eq!(update.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&update.stderr).contains("binary releases"));
}

#[test]
fn setup_creates_the_proxy_template_without_any_client() {
    let d = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    let out = spawn_in(&["setup"], d.path(), empty.path().as_os_str())
        .wait_with_output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{:?}", out);
    let dir = config(d.path());
    let template = std::fs::read_to_string(dir.join("proxy_config.json")).unwrap();
    assert!(template.contains("outbound_proxy"));
    assert!(!d.path().join(".config/opencode/opencode.json").exists());
}

/// OpenCode writes no config file when it is installed, and setup used to skip it.
#[cfg(unix)]
#[test]
fn setup_reaches_an_opencode_that_was_just_installed() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("opencode");
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = spawn_in(&["setup"], d.path(), bin.path().as_os_str())
        .wait_with_output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{:?}", out);
    let written = std::fs::read_to_string(d.path().join(".config/opencode/opencode.json")).unwrap();
    assert!(written.contains("http://localhost:1919/v1"), "{written}");
}

#[test]
fn run_reports_a_missing_binary_with_127() {
    let d = tempfile::tempdir().unwrap();
    let out = run(&["run", "definitely-not-a-command-xyz"], d.path());
    assert_eq!(out.status.code(), Some(127));
    assert!(String::from_utf8_lossy(&out.stdout).contains("is not on PATH"));
}

#[test]
fn foreground_refuses_a_second_process_on_the_same_config() {
    let d = tempfile::tempdir().unwrap();
    let dir = config(d.path());
    let mut keys = std::fs::File::create(dir.join("keys.json")).unwrap();
    keys.write_all(br#"["nvapi-cli-case-key-123456"]"#).unwrap();
    let first_port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut first = spawn(&["foreground", "--port", &first_port.to_string()], d.path());
    let health = format!("http://127.0.0.1:{first_port}/health");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ready = false;
    while Instant::now() < deadline {
        if std::process::Command::new("curl")
            .args(["-fsS", "-m", "1", &health])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(ready, "the first process did not answer /health");
    let second_port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let out = run(
        &["foreground", "--port", &second_port.to_string()],
        d.path(),
    );
    first.kill().unwrap();
    let _ = first.wait();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("already uses"), "{error}");
}

#[test]
fn foreground_refuses_a_busy_port() {
    let d = tempfile::tempdir().unwrap();
    let dir = config(d.path());
    let mut keys = std::fs::File::create(dir.join("keys.json")).unwrap();
    keys.write_all(br#"["nvapi-cli-case-key-123456"]"#).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let out = run(&["foreground", "--port", &port], d.path());
    assert_eq!(out.status.code(), Some(1), "{:?}", out);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("proxy failed to bind"), "{error}");
}

/// Starts `foreground`, returns the `/health` body once it answers, and stops the process.
fn health_of_a_fresh_start(home: &Path) -> String {
    use std::io::Read;

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut child = spawn(&["foreground", "--port", &port.to_string()], home);
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut body = String::new();
    while body.is_empty() && Instant::now() < deadline && child.try_wait().unwrap().is_none() {
        if let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .unwrap();
            stream.read_to_string(&mut body).unwrap();
        } else {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    assert!(
        !body.is_empty(),
        "no answer: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    body
}

#[test]
fn a_new_user_without_keys_still_gets_the_server_and_its_dashboard() {
    let d = tempfile::tempdir().unwrap();
    assert!(health_of_a_fresh_start(d.path()).starts_with("HTTP/1.1"));
}

#[test]
fn a_key_of_another_provider_is_enough_to_start() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join(".config").join("openvidia");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("provider-keys.json"),
        r#"{"openrouter":["or-test"]}"#,
    )
    .unwrap();
    assert!(health_of_a_fresh_start(d.path()).starts_with("HTTP/1.1"));
}

#[test]
fn setup_names_the_command_that_exists_and_the_next_step() {
    let d = tempfile::tempdir().unwrap();
    let out = run(&["setup"], d.path());
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("openvidia-rs run codex"), "{text}");
    assert!(!text.contains("openvidia run"), "{text}");
    assert!(text.contains("Next: run `openvidia-rs`"), "{text}");
}

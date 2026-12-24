//! Worker process supervision: launch the real OpenCode CLI in the worker's
//! copy, keep its transcript in a log file, enforce the hard time limit and
//! continue the same session for gate correction turns.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::model::now_iso;

pub const DEFAULT_OPENCODE: &str = "opencode";

#[derive(Clone, Debug)]
pub struct TurnResult {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub reason: String,
    pub log: String,
    pub seconds: u64,
}

pub fn opencode_bin() -> String {
    std::env::var("TEAMSWARM_OPENCODE_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_OPENCODE.to_string())
}

fn kill_group(pid: u32, signal: &str) {
    let _ = Command::new("kill")
        .arg(signal)
        .arg(format!("-{pid}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn open_log(path: &Path) -> Result<File, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("cannot open log {}: {error}", path.display()))
}

fn read_log(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The message of the last `error` event in an OpenCode JSON log.
fn last_error(log: &str) -> Option<String> {
    log.lines().rev().find_map(|line| {
        let event: serde_json::Value = serde_json::from_str(line).ok()?;
        if event.get("type")?.as_str()? != "error" {
            return None;
        }
        let error = event.get("error")?;
        let message = error
            .get("message")
            .or_else(|| error.pointer("/data/message"))
            .and_then(serde_json::Value::as_str)?;
        Some(message.chars().take(300).collect())
    })
}

fn exit_reason(exit_code: Option<i32>, error: Option<String>) -> String {
    let code = exit_code.map_or_else(|| "a signal".to_string(), |code| format!("code {code}"));
    match error {
        Some(message) => format!("OpenCode exited with {code}: {message}"),
        None => format!("OpenCode exited with {code}"),
    }
}

/// Run one OpenCode turn headless in `cwd`. The agent profile is
/// `.opencode/agents/squadra-<role>.md`; the same session id is reused for
/// correction turns.
pub fn run_turn(
    cwd: &Path,
    role: &str,
    model: &str,
    prompt: &str,
    session: &str,
    timeout_secs: u64,
    log_path: &Path,
) -> TurnResult {
    run_turn_with(
        cwd,
        role,
        model,
        prompt,
        session,
        timeout_secs,
        log_path,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_turn_with(
    cwd: &Path,
    role: &str,
    model: &str,
    prompt: &str,
    session: &str,
    timeout_secs: u64,
    log_path: &Path,
    program_override: Option<&str>,
) -> TurnResult {
    let started = Instant::now();
    // Correction turns append to the same log: only this turn's errors count.
    let log_start = read_log(log_path).len();
    let mut log_file = match open_log(log_path) {
        Ok(file) => file,
        Err(reason) => {
            return TurnResult {
                ok: false,
                exit_code: None,
                timed_out: false,
                reason,
                log: String::new(),
                seconds: 0,
            };
        }
    };
    let _ = writeln!(
        log_file,
        "\n--- worker {role} turn at {} model {model} ---",
        now_iso()
    );
    let stderr_file = match log_file.try_clone() {
        Ok(file) => file,
        Err(error) => {
            return TurnResult {
                ok: false,
                exit_code: None,
                timed_out: false,
                reason: format!("cannot duplicate log handle: {error}"),
                log: read_log(log_path),
                seconds: 0,
            };
        }
    };
    let program = program_override
        .map(str::to_string)
        .unwrap_or_else(opencode_bin);
    let agent = format!("squadra-{role}");
    let mut command = Command::new(&program);
    command
        .current_dir(cwd)
        .arg("run")
        .arg("--standalone")
        .arg("--auto")
        .arg("--format")
        .arg("json")
        .arg("--agent")
        .arg(&agent)
        .arg("--session")
        .arg(session)
        .arg("--model")
        .arg(model)
        .arg(prompt)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(stderr_file));
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return TurnResult {
                ok: false,
                exit_code: None,
                timed_out: false,
                reason: format!("cannot start {program}: {error}"),
                log: read_log(log_path),
                seconds: 0,
            };
        }
    };
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let mut timed_out = false;
    let exit_code: Option<i32>;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    kill_group(pid, "-TERM");
                    std::thread::sleep(Duration::from_millis(1500));
                    let _ = child.kill();
                    kill_group(pid, "-KILL");
                    let _ = child.wait();
                    exit_code = Some(124);
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(error) => {
                let _ = child.kill();
                exit_code = None;
                let log = read_log(log_path);
                return TurnResult {
                    ok: false,
                    exit_code,
                    timed_out: false,
                    reason: format!("wait failed: {error}"),
                    log,
                    seconds: started.elapsed().as_secs(),
                };
            }
        }
    }
    let log = read_log(log_path);
    let ok = !timed_out && exit_code == Some(0);
    let reason = if timed_out {
        format!("tempo scaduto dopo {timeout_secs} s")
    } else if ok {
        String::new()
    } else {
        exit_reason(exit_code, last_error(&log[log_start.min(log.len())..]))
    };
    TurnResult {
        ok,
        exit_code,
        timed_out,
        reason,
        log,
        seconds: started.elapsed().as_secs(),
    }
}

/// Quick sanity probe used before giving work to a model, like TeamSwarm's
/// `sonda`: one short OpenCode run with no agent profile.
pub fn probe_model(
    cwd: &Path,
    model: &str,
    timeout_secs: u64,
    log_path: &Path,
    program_override: Option<&str>,
) -> bool {
    let started = Instant::now();
    let Ok(mut log_file) = open_log(log_path) else {
        return false;
    };
    let _ = writeln!(log_file, "\n--- sonda {model} at {} ---", now_iso());
    let Ok(stderr_file) = log_file.try_clone() else {
        return false;
    };
    let program = program_override
        .map(str::to_string)
        .unwrap_or_else(opencode_bin);
    let mut command = Command::new(&program);
    command
        .current_dir(cwd)
        .arg("run")
        .arg("--standalone")
        .arg("--auto")
        .arg("--format")
        .arg("json")
        .arg("--model")
        .arg(model)
        .arg("Rispondi soltanto: ok")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(stderr_file));
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return false,
    };
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = started;
                    return false;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(_) => {
                let _ = child.kill();
                return false;
            }
        }
    }
}

/// Extract the readable assistant text from the JSON event stream, with a
/// fallback to the raw log when the CLI prints plain text (fake test binaries).
pub fn readable_text(log: &str) -> String {
    let mut pieces = Vec::new();
    for line in log.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            if !trimmed.starts_with("--- worker") && !trimmed.is_empty() {
                pieces.push(trimmed.to_string());
            }
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        collect_text(&value, &mut pieces);
    }
    pieces.join("\n")
}

fn collect_text(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, item) in map {
                if matches!(key.as_str(), "text" | "delta" | "content") && item.is_string() {
                    let text = item.as_str().unwrap_or_default();
                    if !text.is_empty() {
                        out.push(text.to_string());
                    }
                } else {
                    collect_text(item, out);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_text(item, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_failed_turn_says_what_the_provider_answered() {
        let log = concat!(
            "--- worker prezzi turn ---\n",
            "{\"type\":\"step_start\"}\n",
            "{\"type\":\"error\",\"error\":{\"type\":\"provider.free-limit\",\"message\":\"Free usage limit reached.\"}}\n",
        );
        assert_eq!(
            exit_reason(Some(1), last_error(log)),
            "OpenCode exited with code 1: Free usage limit reached."
        );
        assert_eq!(
            exit_reason(None, last_error("{\"type\":\"text\"}\n")),
            "OpenCode exited with a signal"
        );
    }

    #[test]
    fn fake_opencode_turn_is_logged_and_parsed() {
        let dir = tempfile::tempdir().unwrap();
        let reply = dir.path().join("reply.jsonl");
        std::fs::write(
            &reply,
            "{\"type\":\"text\",\"text\":\"STEP 1: DONE\\nLEARNED: none\"}\n",
        )
        .unwrap();
        let fake = dir.path().join("fake-opencode");
        std::fs::write(&fake, format!("#!/bin/sh\ncat '{}'\n", reply.display())).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = dir.path().join("log");
        let result = run_turn_with(
            dir.path(),
            "r1",
            "auto",
            "hello",
            "s1",
            5,
            &log,
            Some(fake.to_str().unwrap()),
        );
        assert!(result.ok);
        assert!(result.log.contains("STEP 1: DONE"));
        assert!(readable_text(&result.log).contains("STEP 1: DONE"));
    }
}

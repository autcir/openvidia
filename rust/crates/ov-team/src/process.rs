//! Child processes with a time limit, stopped together with their own children.

use std::fs::File;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static STOPPED: AtomicBool = AtomicBool::new(false);

/// Ends every running worker and check. Children live in their own process
/// group, so the terminal's Ctrl-C does not reach them by itself.
pub fn stop() {
    STOPPED.store(true, Ordering::Relaxed);
}

pub fn stopped() -> bool {
    STOPPED.load(Ordering::Relaxed)
}

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Exit(i32),
    TimeLimit,
    Stopped,
}

/// Runs `command` with its output appended to `log`.
pub fn run(command: &mut Command, log: &Path, limit: Duration) -> Result<End, String> {
    let open = || {
        File::options()
            .create(true)
            .append(true)
            .open(log)
            .map_err(|error| format!("{}: {error}", log.display()))
    };
    command.stdin(Stdio::null()).stdout(open()?).stderr(open()?);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    let name = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start `{name}`: {error}"))?;
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(End::Exit(status.code().unwrap_or(-1))),
            Ok(None) => {}
            Err(error) => {
                end(&mut child);
                return Err(format!("`{name}`: {error}"));
            }
        }
        let over = if stopped() {
            Some(End::Stopped)
        } else if Instant::now() >= deadline {
            Some(End::TimeLimit)
        } else {
            None
        };
        if let Some(over) = over {
            end(&mut child);
            return Ok(over);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The standard library cannot signal a group, so the system tool does it.
fn end(child: &mut Child) {
    let id = child.id();
    let mut tool = if cfg!(windows) {
        let mut tool = Command::new("taskkill");
        tool.args(["/T", "/F", "/PID", &id.to_string()]);
        tool
    } else {
        let mut tool = Command::new("kill");
        tool.args(["-KILL", "--", &format!("-{id}")]);
        tool
    };
    // The group may already be gone; killing the child itself covers a missing tool.
    let _ = tool.stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_time_limit_also_ends_grandchildren() {
        let dir = tempfile::tempdir().unwrap();
        let mark = dir.path().join("late");
        let mut command = Command::new("sh");
        command.args([
            "-c",
            &format!("(sleep 2; touch '{}') & sleep 30", mark.display()),
        ]);
        let end = run(
            &mut command,
            &dir.path().join("log"),
            Duration::from_millis(300),
        )
        .unwrap();
        assert_eq!(end, End::TimeLimit);
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!mark.exists());
    }

    #[test]
    fn a_missing_program_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let mut command = Command::new("no-such-program-here");
        let error = run(
            &mut command,
            &dir.path().join("log"),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(error.contains("no-such-program-here"));
    }
}

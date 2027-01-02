//! One OpenCode run: the agent file with its permissions, and its log.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::order::Order;
use crate::process::{self, End};

/// The program to start. Windows installs it as a `.cmd` file.
pub fn program() -> String {
    std::env::var("OPENVIDIA_OPENCODE")
        .ok()
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "opencode.cmd".to_string()
            } else {
                "opencode".to_string()
            }
        })
}

/// Permission rules changed format in OpenCode 2. An older version would ignore
/// them, so it is refused.
pub fn check_version(program: &str) -> Result<(), String> {
    let output = Command::new(program)
        .arg("--version")
        .output()
        .map_err(|error| format!("cannot start `{program}`: {error}. See https://opencode.ai"))?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if major(&text).is_some_and(|version| version >= 2) {
        Ok(())
    } else {
        Err(format!(
            "OpenCode 2 or later is needed, found `{}`",
            text.trim()
        ))
    }
}

fn major(text: &str) -> Option<u32> {
    let digits = text.trim_start_matches(|c: char| !c.is_ascii_digit());
    digits.split('.').next()?.parse().ok()
}

fn agent_name(order: &Order) -> String {
    format!("team-{}", order.role)
}

/// The agent file: everything is denied except reading and the files of the order.
fn agent(order: &Order) -> String {
    let mut rules = String::new();
    let mut rule = |action: &str, resource: &str, effect: &str| {
        // JSON strings are valid YAML strings, with every quote escaped.
        let _ = write!(
            rules,
            "  - action: {}\n    resource: {}\n    effect: {effect}\n",
            Value::from(action),
            Value::from(resource)
        );
    };
    rule("*", "*", "deny");
    rule("read", "*", "allow");
    rule("read", "*.env*", "deny");
    rule("glob", "*", "allow");
    rule("grep", "*", "allow");
    for file in &order.files {
        rule("edit", &file.replace("**", "*"), "allow");
    }
    let read = if order.read.is_empty() {
        String::new()
    } else {
        format!(
            "Read these first, do not change them: {}.\n",
            order.read.join(", ")
        )
    };
    format!(
        "---\ndescription: One worker of a team\nmode: primary\npermissions:\n{rules}---\n\
         You are one worker of a team. Work only in the current folder.\n\
         You may create or edit only these files: {files}. Any other change is thrown away.\n\
         {read}\
         You cannot run commands. The project's checks run after you finish.\n\
         Carry out the order below step by step. Do not add anything it does not ask for.\n\
         Do not leave placeholders. If a step cannot be done, say which one and why.\n\n\
         {body}\n",
        files = order.files.join(", "),
        body = order.body,
    )
}

pub fn write_agent(copy: &Path, order: &Order) -> Result<(), String> {
    let dir = copy.join(".opencode/agents");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(format!("{}.md", agent_name(order))), agent(order)))
        .map_err(|error| format!("{}: {error}", dir.display()))
}

pub fn run(
    program: &str,
    copy: &Path,
    order: &Order,
    session: &str,
    prompt: &str,
    log: &Path,
    limit: Duration,
) -> Result<End, String> {
    let mut command = Command::new(program);
    command
        .args(["run", "--standalone", "--auto", "--format", "json"])
        .args(["--agent", &agent_name(order)])
        .args(["--session", session])
        .args(["--model", &order.model])
        .arg(prompt)
        .current_dir(copy)
        // OpenCode trusts PWD over the real folder.
        .env("PWD", copy);
    process::run(&mut command, log, limit)
}

/// What the worker said last, and the last error of the provider.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Said {
    pub text: Option<String>,
    pub error: Option<String>,
}

pub fn said(log: &str) -> Said {
    let mut said = Said::default();
    for line in log.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            if line.starts_with("Error:") {
                said.error = Some(line.to_string());
            }
            continue;
        };
        match event["type"].as_str() {
            Some("text") => {
                if let Some(text) = event["part"]["text"].as_str() {
                    said.text = Some(text.trim().to_string());
                }
            }
            Some("error") => {
                let error = &event["error"];
                let message = [&error["data"]["message"], &error["message"], &error["name"]]
                    .into_iter()
                    .find_map(Value::as_str);
                said.error = Some(message.map_or_else(|| error.to_string(), str::to_string));
            }
            _ => {}
        }
    }
    said
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_denies_first_and_then_allows_only_the_order() {
        let text = "---\nfiles: src/a.py\nread: b.py\n---\nGOAL: fix.\n1. Do it.\nCHECK:\n- ok";
        let agent = agent(&Order::parse("fix", text).unwrap());
        let deny = agent.find("resource: \"*\"\n    effect: deny").unwrap();
        let edit = agent
            .find("action: \"edit\"\n    resource: \"src/a.py\"")
            .unwrap();
        assert!(deny < edit);
        assert_eq!(agent.matches("action: \"edit\"").count(), 1);
        assert!(agent.contains("Read these first, do not change them: b.py."));
    }

    #[test]
    fn the_last_words_and_the_provider_error_are_found() {
        let log = concat!(
            "{\"type\":\"text\",\"part\":{\"text\":\"first\"}}\nnoise\n",
            "{\"type\":\"text\",\"part\":{\"text\":\" last \"}}\n",
            "{\"type\":\"error\",\"error\":{\"name\":\"ApiError\",\"data\":{\"message\":\"no key\"}}}\n"
        );
        let said = said(log);
        assert_eq!(said.text.as_deref(), Some("last"));
        assert_eq!(said.error.as_deref(), Some("no key"));
    }

    #[test]
    fn the_version_is_read_with_or_without_a_prefix() {
        assert_eq!(major("opencode v2.7.0\n"), Some(2));
        assert_eq!(major("1.14.3"), Some(1));
        assert_eq!(major("none"), None);
    }
}

//! `openvidia run <cli> [args...]`: point one child process at the proxy.
//!
//! Nothing is written. The environment lives in the child and dies with it
//! (`openvidia/__main__.py`: `_DEFAULT_CLI_TARGETS`, `_cli_targets`, `_run_cmd`).
//! `cli_targets.json` can override the table without a release.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

pub const ENV_VAR: &str = "OPENVIDIA_API_KEY";
pub const ENV_VAL: &str = "ignored";

#[derive(Clone, Debug, Default)]
pub struct Target {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub note: Option<String>,
}

fn root_url(port: u16) -> String {
    format!("http://localhost:{port}")
}

fn openai_env(port: u16) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "OPENAI_BASE_URL".to_string(),
            format!("{}/v1", root_url(port)),
        ),
        ("OPENAI_API_KEY".to_string(), ENV_VAL.to_string()),
        (ENV_VAR.to_string(), ENV_VAL.to_string()),
    ])
}

/// The shipped table (`_DEFAULT_CLI_TARGETS`).
pub fn defaults(port: u16) -> BTreeMap<String, Target> {
    let base_url = format!("{}/v1", root_url(port));
    // Codex ignores OPENAI_BASE_URL and would talk to api.openai.com, so the
    // provider goes on its command line, for this process only.
    let codex_provider = format!(
        "model_providers.openvidia={{name=\"OpenVidia\",base_url=\"{base_url}\",env_key=\"{ENV_VAR}\",wire_api=\"responses\"}}"
    );
    let codex_note = "Codex talks to OpenVidia for this run only; ~/.codex/config.toml is not touched.\n  It starts in a read-only sandbox: to let it write files, pass --sandbox workspace-write.".to_string();
    let mut targets = BTreeMap::new();
    targets.insert(
        "opencode".to_string(),
        Target {
            argv: vec!["opencode".to_string()],
            env: openai_env(port),
            note: None,
        },
    );
    targets.insert(
        "antigravity".to_string(),
        Target {
            argv: vec!["antigravity".to_string()],
            env: BTreeMap::from([(
                "CLOUD_CODE_URL".to_string(),
                root_url(port).to_string(),
            )]),
            note: Some(
                "The app reads CLOUD_CODE_URL for its service address.\nModel choices come from OpenVidia (fetchAvailableModels).\nSign in with a secondary Google account.".to_string(),
            ),
        },
    );
    targets.insert(
        "claude".to_string(),
        Target {
            argv: vec!["claude".to_string()],
            env: BTreeMap::from([
                ("ANTHROPIC_BASE_URL".to_string(), root_url(port).to_string()),
                ("ANTHROPIC_API_KEY".to_string(), ENV_VAL.to_string()),
            ]),
            note: Some(
                "In -p (print) mode Claude Code cannot write files unless you allow it:\n  pass --permission-mode acceptEdits (13 Dec: the answer arrived and the file did not)."
                    .to_string(),
            ),
        },
    );
    targets.insert(
        "codex".to_string(),
        Target {
            argv: [
                "codex",
                "-c",
                "model=\"openvidia\"",
                "-c",
                "model_provider=\"openvidia\"",
                "-c",
                &codex_provider,
            ]
            .map(str::to_string)
            .to_vec(),
            env: openai_env(port),
            note: Some(codex_note),
        },
    );
    targets.insert(
        "grok".to_string(),
        Target {
            argv: vec!["grok".to_string()],
            env: openai_env(port),
            note: None,
        },
    );
    targets.insert(
        "jcode".to_string(),
        Target {
            argv: vec!["jcode".to_string()],
            env: openai_env(port),
            note: None,
        },
    );
    targets
}

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    value.and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect()
    })
}

fn string_map(value: Option<&Value>) -> Option<BTreeMap<String, String>> {
    value.and_then(Value::as_object).map(|map| {
        map.iter()
            .map(|(key, value)| {
                let text = value
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| match value {
                        Value::Bool(true) => "True".to_string(),
                        Value::Bool(false) => "False".to_string(),
                        Value::Null => "None".to_string(),
                        other => other.to_string(),
                    });
                (key.clone(), text)
            })
            .collect()
    })
}

/// The shipped table merged with `~/.config/openvidia/cli_targets.json`
/// (per-name shallow merge, like `{**existing, **spec}`).
pub fn cli_targets(port: u16, dir: &Path) -> BTreeMap<String, Target> {
    let mut targets = defaults(port);
    let Ok(text) = std::fs::read_to_string(dir.join("cli_targets.json")) else {
        return targets;
    };
    let Ok(user) = serde_json::from_str::<Value>(&text) else {
        return targets;
    };
    let Some(user) = user.as_object() else {
        return targets;
    };
    for (name, spec) in user {
        let Some(spec) = spec.as_object() else {
            continue;
        };
        let target = targets.entry(name.clone()).or_default();
        if let Some(argv) = strings(spec.get("argv")) {
            target.argv = argv;
        }
        if let Some(env) = string_map(spec.get("env")) {
            target.env = env;
        }
        if let Some(note) = spec.get("note").and_then(Value::as_str) {
            target.note = Some(note.to_string());
        }
    }
    targets
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub(crate) fn which(command: &str) -> Option<PathBuf> {
    let direct = Path::new(command);
    if direct.is_absolute() || command.contains(std::path::MAIN_SEPARATOR) {
        return is_executable(direct).then(|| direct.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(command);
        if is_executable(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let candidate = directory.join(format!("{command}.exe"));
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn port_is_open(port: u16) -> bool {
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    TcpStream::connect_timeout(&address, Duration::from_millis(500)).is_ok()
}

fn exec_child(executable: &Path, argv: &[String], env: &BTreeMap<String, String>) -> i32 {
    let mut command = Command::new(executable);
    command.env_clear();
    command.envs(env);
    if !argv.is_empty() {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.arg0(&argv[0]);
        }
        command.args(&argv[1..]);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = command.exec();
        println!(
            "✗ could not exec {}: {error}",
            argv.first().map(String::as_str).unwrap_or_default()
        );
        126
    }
    #[cfg(not(unix))]
    {
        match command.status() {
            Ok(status) => status.code().unwrap_or(1),
            Err(error) => {
                println!(
                    "✗ could not exec {}: {error}",
                    argv.first().map(String::as_str).unwrap_or_default()
                );
                126
            }
        }
    }
}

/// `openvidia run <cli> [args...]`.
pub fn run_cmd(args: &[String], port: u16, dir: &Path) -> i32 {
    let targets = cli_targets(port, dir);
    let Some((name, rest)) = args.split_first() else {
        println!("Usage: openvidia-rs run <cli> [args...]");
        println!(
            "Known: {}",
            targets.keys().cloned().collect::<Vec<_>>().join(", ")
        );
        println!("Anything else is executed as-is with the OpenAI-compatible vars set.");
        return 2;
    };

    let spec = targets.get(name).cloned().unwrap_or_else(|| Target {
        argv: vec![name.clone()],
        env: openai_env(port),
        note: None,
    });

    let env: BTreeMap<String, String> = std::env::vars().chain(spec.env.clone()).collect();
    let mut argv = spec.argv.clone();
    argv.extend(rest.iter().cloned());

    let Some(first) = argv.first() else {
        println!("✗ empty command");
        return 2;
    };
    let Some(executable) = which(first) else {
        println!("✗ {first} is not on PATH");
        return 127;
    };

    if !port_is_open(port) {
        println!(
            "⚠ Nothing is serving {} — start it with `openvidia-rs` first.",
            root_url(port)
        );
    }

    for key in spec.env.keys() {
        if let Some(value) = spec.env.get(key) {
            println!("  {key}={value}");
        }
    }
    if let Some(note) = &spec.note {
        println!("\nℹ {note}\n");
    }
    println!("→ exec {}\n", argv.join(" "));

    exec_child(&executable, &argv, &env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_documented_variables() {
        let targets = defaults(1919);
        assert_eq!(
            targets["opencode"].env["OPENAI_BASE_URL"],
            "http://localhost:1919/v1"
        );
        assert_eq!(targets["opencode"].env[ENV_VAR], "ignored");
        assert_eq!(
            targets["claude"].env["ANTHROPIC_BASE_URL"],
            "http://localhost:1919"
        );
        assert_eq!(targets["claude"].env["ANTHROPIC_API_KEY"], "ignored");
    }

    #[test]
    fn codex_gets_the_provider_on_its_command_line() {
        // OPENAI_BASE_URL alone sent the prompt to api.openai.com (Codex 0.170).
        let argv = defaults(1939)["codex"].argv.clone();
        assert_eq!(argv[0], "codex");
        assert!(argv.contains(&"model_provider=\"openvidia\"".to_string()));
        assert!(argv.iter().any(|arg| {
            arg.starts_with("model_providers.openvidia=")
                && arg.contains("base_url=\"http://localhost:1939/v1\"")
                && arg.contains("env_key=\"OPENVIDIA_API_KEY\"")
                && arg.contains("wire_api=\"responses\"")
        }));
    }

    #[test]
    fn antigravity_target_points_at_the_proxy() {
        let targets = defaults(1919);
        let target = &targets["antigravity"];
        assert_eq!(target.argv, vec!["antigravity".to_string()]);
        assert_eq!(target.env.len(), 1);
        assert_eq!(target.env["CLOUD_CODE_URL"], root_url(1919));
    }

    #[test]
    fn user_targets_merge_per_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("cli_targets.json"),
            r#"{"codex": {"env": {"OPENAI_BASE_URL": "http://localhost:9999/v1"}}, "mytool": {"argv": ["mytool", "--flag"]}}"#,
        )
        .unwrap();
        let targets = cli_targets(1919, dir.path());
        assert_eq!(
            targets["codex"].env["OPENAI_BASE_URL"],
            "http://localhost:9999/v1"
        );
        assert!(targets["codex"].note.is_some());
        assert_eq!(targets["mytool"].argv, vec!["mytool", "--flag"]);
        // `{**existing, **spec}`: an unknown name gets exactly what the user set.
        assert!(targets["mytool"].env.is_empty());
    }

    /// 13 Dec: both clients answered and wrote nothing, because the default sandbox is
    /// read-only. The note has to name the flag, or the next person hits it again.
    #[test]
    fn the_notes_name_the_flags_that_let_a_client_write() {
        let targets = defaults(1919);
        let codex = targets["codex"].note.as_deref().unwrap();
        assert!(codex.contains("--sandbox workspace-write"), "{codex}");
        assert!(codex.contains("model_provider"), "{codex}");
        let claude = targets["claude"].note.as_deref().unwrap();
        assert!(claude.contains("--permission-mode acceptEdits"), "{claude}");
    }

    #[test]
    fn invalid_targets_json_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("cli_targets.json"), "{broken").unwrap();
        let targets = cli_targets(1919, dir.path());
        assert_eq!(targets.len(), defaults(1919).len());
    }

    #[test]
    fn unknown_cli_gets_the_openai_environment() {
        let dir = tempfile::tempdir().unwrap();
        let targets = cli_targets(1919, dir.path());
        assert!(!targets.contains_key("mytool"));
        let spec = Target {
            argv: vec!["mytool".to_string()],
            env: openai_env(1919),
            note: None,
        };
        assert_eq!(spec.env[ENV_VAR], "ignored");
    }

    #[test]
    fn which_finds_an_executable_in_path() {
        let found = which("sh").or_else(|| which("bash"));
        assert!(found.is_some());
        assert!(which("definitely-not-a-command-xyz").is_none());
    }

    #[test]
    fn missing_arguments_return_usage() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(run_cmd(&[], 1919, dir.path()), 2);
    }

    #[test]
    fn missing_binary_returns_127() {
        let dir = tempfile::tempdir().unwrap();
        let args = vec!["definitely-not-a-command-xyz".to_string()];
        assert_eq!(run_cmd(&args, 1919, dir.path()), 127);
    }
}

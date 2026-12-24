//! `openvidia setup`: the persistent, backed-up edits to other tools' configuration.
//!
//! Contract: `rust/research/setup-run-inventory.md` and ADR-009. The Python
//! reference is `openvidia/__main__.py` (`_setup_proxy_config`, `_setup_opencode`,
//! `_setup_jcode`). Every write is atomic and preceded by a backup; an
//! unparseable file is reported and left untouched.

use std::fs;
use std::path::{Path, PathBuf};

use ov_config_core::atomic_write::{atomic_write, create_backup};
use serde_json::{Map, Value, json};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

pub const ENV_VAR: &str = "OPENVIDIA_API_KEY";
pub const ENV_VAL: &str = "ignored";

pub fn home() -> PathBuf {
    ov_config_core::paths::home_dir()
}

/// The opencode config: `$XDG_CONFIG_HOME/opencode/opencode.json` or
/// `~/.config/opencode/opencode.json` (`config.opencode_config_path`).
pub fn opencode_config_path() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(xdg) => PathBuf::from(xdg).join("opencode").join("opencode.json"),
        None => home()
            .join(".config")
            .join("opencode")
            .join("opencode.json"),
    }
}

/// Jcode uses a fixed location, the same on every platform (`config.jcode_config_path`).
pub fn jcode_config_path() -> PathBuf {
    home().join(".jcode").join("config.toml")
}

fn falsy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::Bool(flag)) => !*flag,
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Number(number)) => number.as_f64() == Some(0.0),
        Some(Value::Array(items)) => items.is_empty(),
        Some(Value::Object(map)) => map.is_empty(),
    }
}

fn item_falsy(item: Option<&Item>) -> bool {
    match item {
        None => true,
        Some(item) => match item.as_value() {
            Some(toml_edit::Value::String(text)) => text.value().is_empty(),
            Some(toml_edit::Value::Boolean(flag)) => !*flag.value(),
            Some(toml_edit::Value::Integer(number)) => *number.value() == 0,
            Some(toml_edit::Value::Float(number)) => *number.value() == 0.0,
            Some(toml_edit::Value::Array(items)) => items.is_empty(),
            Some(toml_edit::Value::InlineTable(table)) => table.is_empty(),
            Some(_) => false,
            None => false,
        },
    }
}

/// Create `proxy_config.json` when missing (`_setup_proxy_config`).
pub fn setup_proxy_config(dir: &Path) -> Result<(), String> {
    let path = dir.join("proxy_config.json");
    if path.exists() {
        println!("✓ Proxy config ready → {}", path.display());
        return Ok(());
    }
    let default = json!({
        "outbound_proxy": "",
        "comment": "Set outbound_proxy (e.g. http://user:pass@proxy.example.com:8080) for IP rotation across large key pools"
    });
    let body = serde_json::to_string_pretty(&default).map_err(|error| error.to_string())?;
    atomic_write(&path, &body, 0o600)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    println!("✓ Created proxy config template → {}", path.display());
    Ok(())
}

/// Add the provider to the opencode config. Returns whether the file was usable.
pub fn setup_opencode(port: u16) -> Result<bool, String> {
    let path = opencode_config_path();
    // A fresh OpenCode has no config file until somebody writes one.
    if !path.exists() && crate::run::which("opencode").is_some() {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
        }
        atomic_write(&path, "{}\n", 0o644)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        println!("✓ Created {}", path.display());
    }
    setup_opencode_at(&path, port)
}

pub fn setup_opencode_at(path: &Path, port: u16) -> Result<bool, String> {
    if !path.exists() {
        println!("ℹ opencode not found at {} — skipping", path.display());
        return Ok(false);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let Ok(mut cfg) = serde_json::from_str::<Value>(&text) else {
        println!("✗ Invalid opencode config at {}", path.display());
        return Ok(false);
    };
    let Some(root) = cfg.as_object_mut() else {
        println!("✗ Invalid opencode config at {}", path.display());
        return Ok(false);
    };

    let mut changed = false;

    if root.get("provider").is_some_and(|value| !value.is_object()) {
        println!("✗ Invalid opencode config at {} (provider)", path.display());
        return Ok(false);
    }
    let providers = root
        .entry("provider")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(providers) = providers.as_object_mut() else {
        println!("✗ Invalid opencode config at {} (provider)", path.display());
        return Ok(false);
    };

    let stale_nvidia = providers
        .get("nvidia")
        .and_then(Value::as_object)
        .and_then(|nvidia| nvidia.get("options"))
        .and_then(Value::as_object)
        .and_then(|options| options.get("baseURL"))
        .and_then(Value::as_str)
        .is_some_and(|base| base.starts_with("http://localhost"));
    if stale_nvidia {
        providers.remove("nvidia");
        changed = true;
    }

    if !providers.contains_key("openvidia") {
        providers.insert(
            "openvidia".to_string(),
            json!({
                "models": {"openvidia": {"name": "OpenVidia", "tools": true}},
                "npm": "@ai-sdk/openai-compatible",
                "options": {
                    "apiKey": "ignored",
                    "baseURL": format!("http://localhost:{port}/v1"),
                },
            }),
        );
        changed = true;
        println!("✓ Added OpenVidia provider to opencode");
    } else {
        let Some(ov) = providers
            .get_mut("openvidia")
            .and_then(Value::as_object_mut)
        else {
            println!(
                "✗ Invalid opencode config at {} (openvidia)",
                path.display()
            );
            return Ok(false);
        };
        if ov.get("models").is_some_and(|value| !value.is_object()) {
            println!("✗ Invalid opencode config at {} (models)", path.display());
            return Ok(false);
        }
        let models = ov
            .entry("models")
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(models) = models.as_object_mut() else {
            println!("✗ Invalid opencode config at {} (models)", path.display());
            return Ok(false);
        };
        if !models.contains_key("openvidia") {
            models.insert(
                "openvidia".to_string(),
                json!({"name": "OpenVidia", "tools": true}),
            );
            changed = true;
            println!("✓ Added OpenVidia model to opencode provider");
        }
    }

    if !root.contains_key("compaction") {
        root.insert(
            "compaction".to_string(),
            json!({"auto": true, "prune": true, "reserved": 8000}),
        );
        changed = true;
        println!("✓ Enabled auto-compaction (prune=true, reserved=8000)");
    }

    if falsy(root.get("model")) {
        root.insert(
            "model".to_string(),
            Value::String("openvidia/openvidia".to_string()),
        );
        changed = true;
        println!("✓ Default model set to openvidia/openvidia");
    } else if root.get("model").and_then(Value::as_str) != Some("openvidia/openvidia") {
        let shown = root.get("model").map(Value::to_string).unwrap_or_default();
        println!("ℹ Leaving your opencode model as {shown} — switch with /model openvidia");
    }

    if falsy(root.get("small_model")) {
        root.insert(
            "small_model".to_string(),
            Value::String("openvidia/openvidia".to_string()),
        );
        changed = true;
        println!("✓ Small model set to openvidia/openvidia");
    }

    if changed {
        if let Err(error) = create_backup(path) {
            println!(
                "✗ could not back up {}: {error} — not writing",
                path.display()
            );
            return Ok(false);
        }
        let body = serde_json::to_string_pretty(&cfg).map_err(|error| error.to_string())?;
        atomic_write(path, &body, 0o644)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    }
    println!("✓ OpenVidia provider ready → http://localhost:{port}/v1");
    println!("✓ Dashboard at http://localhost:{port}");
    Ok(true)
}

/// Add the provider to `~/.jcode/config.toml` (`_setup_jcode`), keeping comments.
pub fn setup_jcode(port: u16) -> Result<bool, String> {
    setup_jcode_at(&jcode_config_path(), port)
}

pub fn setup_jcode_at(path: &Path, port: u16) -> Result<bool, String> {
    let Some(parent) = path.parent() else {
        println!("ℹ Jcode not found — skipping");
        return Ok(false);
    };
    if !parent.exists() {
        println!(
            "ℹ Jcode not found ({} does not exist) — skipping",
            parent.display()
        );
        return Ok(false);
    }

    let exists = path.exists();
    // ADR-009 idempotence: a run that changes nothing must not create a backup.
    // The Python version backs up before parsing, so it does; that is the one
    // deliberate difference, recorded in `rust/known-diffs.jsonl`.
    let mut doc: DocumentMut = if exists {
        let text = fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        match text.parse() {
            Ok(document) => document,
            Err(_) => {
                println!("✗ Invalid Jcode config at {} — skipping", path.display());
                return Ok(false);
            }
        }
    } else {
        DocumentMut::new()
    };

    let base_url = format!("http://localhost:{port}/v1");
    let mut changed = false;

    {
        let providers = doc
            .as_table_mut()
            .entry("providers")
            .or_insert_with(|| Item::Table(Table::new()));
        let Some(providers) = providers.as_table_mut() else {
            println!(
                "✗ Invalid Jcode config at {} (providers is not a table) — skipping",
                path.display()
            );
            return Ok(false);
        };
        if !providers.contains_key("openvidia") {
            let mut ov = Table::new();
            ov.insert("type", value("openai-compatible"));
            ov.insert("base_url", value(base_url.clone()));
            ov.insert("auth", value("none"));
            ov.insert("default_model", value("openvidia"));
            ov.insert("requires_api_key", value(false));
            ov.insert("model_catalog", value(true));
            ov.insert("stream_idle_timeout_secs", value(300));
            let mut models = ArrayOfTables::new();
            let mut model = Table::new();
            model.insert("id", value("openvidia"));
            model.insert("context_window", value(202752));
            models.push(model);
            ov.insert("models", Item::ArrayOfTables(models));
            providers.insert("openvidia", Item::Table(ov));
            changed = true;
            println!("✓ Added OpenVidia provider to Jcode");
        } else {
            let Some(ov) = providers.get_mut("openvidia").and_then(Item::as_table_mut) else {
                println!(
                    "✗ Invalid Jcode config at {} (openvidia is not a table) — skipping",
                    path.display()
                );
                return Ok(false);
            };
            if ov.get("base_url").and_then(Item::as_str) != Some(base_url.as_str()) {
                ov.insert("base_url", value(base_url.clone()));
                changed = true;
                println!("✓ Updated OpenVidia base_url in Jcode");
            }
        }
    }

    {
        let provider = doc
            .as_table_mut()
            .entry("provider")
            .or_insert_with(|| Item::Table(Table::new()));
        let Some(provider) = provider.as_table_mut() else {
            println!(
                "✗ Invalid Jcode config at {} (provider is not a table) — skipping",
                path.display()
            );
            return Ok(false);
        };
        if item_falsy(provider.get("default_provider")) {
            provider.insert("default_provider", value("openvidia"));
            changed = true;
            println!("✓ Default provider set to openvidia");
        } else if provider.get("default_provider").and_then(Item::as_str) != Some("openvidia") {
            let shown = provider
                .get("default_provider")
                .map(ToString::to_string)
                .unwrap_or_default();
            println!("ℹ Leaving your Jcode default provider as {}", shown.trim());
        }
        if item_falsy(provider.get("default_model")) {
            provider.insert("default_model", value("openvidia"));
            changed = true;
            println!("✓ Default model set to openvidia");
        }
    }

    if changed {
        if exists && let Err(error) = create_backup(path) {
            println!(
                "✗ could not back up {}: {error} — not writing",
                path.display()
            );
            return Ok(false);
        }
        atomic_write(path, &doc.to_string(), 0o644)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    }
    println!("✓ OpenVidia provider ready in Jcode → {}", path.display());
    Ok(true)
}

/// `openvidia setup`: proxy template, opencode, Jcode, then the `run` hints.
pub fn setup_cmd(port: u16) -> Result<(), String> {
    println!("OpenVidia setup");
    println!();
    setup_proxy_config(&crate::config::config_dir())?;
    println!();
    setup_opencode(port)?;
    println!();
    setup_jcode(port)?;
    println!();
    println!("Proxy:      http://localhost:{port}/v1");
    println!("Dashboard:  http://localhost:{port}");
    println!();
    println!(
        "Next: run `openvidia-rs`. The dashboard opens: add your first provider key, then pick a model."
    );
    println!();
    println!("Other CLIs need no setup — run them against the proxy on demand:");
    for name in crate::run::cli_targets(port, &crate::config::config_dir()).keys() {
        if name != "opencode" && name != "jcode" {
            println!("  openvidia-rs run {name}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn opencode_empty_config_gets_the_provider_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        fs::write(&path, "{}").unwrap();

        assert!(setup_opencode_at(&path, 1919).unwrap());

        let cfg = read_json(&path);
        assert_eq!(
            cfg["provider"]["openvidia"]["npm"],
            "@ai-sdk/openai-compatible"
        );
        assert_eq!(cfg["provider"]["openvidia"]["options"]["apiKey"], "ignored");
        assert_eq!(
            cfg["provider"]["openvidia"]["options"]["baseURL"],
            "http://localhost:1919/v1"
        );
        assert_eq!(
            cfg["provider"]["openvidia"]["models"]["openvidia"]["tools"],
            true
        );
        assert_eq!(cfg["compaction"]["reserved"], 8000);
        assert_eq!(cfg["model"], "openvidia/openvidia");
        assert_eq!(cfg["small_model"], "openvidia/openvidia");
    }

    #[test]
    fn opencode_second_run_changes_nothing_and_makes_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        fs::write(&path, "{}").unwrap();
        setup_opencode_at(&path, 1919).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        let backups = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains("_backup_"))
            .count();

        setup_opencode_at(&path, 1919).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), first);
        let after = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains("_backup_"))
            .count();
        assert_eq!(after, backups);
    }

    #[test]
    fn opencode_keeps_a_model_the_user_chose() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        fs::write(&path, r#"{"model": "anthropic/claude-sonnet-4"}"#).unwrap();
        setup_opencode_at(&path, 1919).unwrap();
        let cfg = read_json(&path);
        assert_eq!(cfg["model"], "anthropic/claude-sonnet-4");
        assert_eq!(cfg["small_model"], "openvidia/openvidia");
    }

    #[test]
    fn opencode_keeps_compaction_disabled_by_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        fs::write(&path, r#"{"compaction": {"auto": false}}"#).unwrap();
        setup_opencode_at(&path, 1919).unwrap();
        let cfg = read_json(&path);
        assert_eq!(cfg["compaction"]["auto"], false);
    }

    #[test]
    fn opencode_removes_only_a_stale_localhost_nvidia_provider() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join("stale.json");
        fs::write(
            &stale,
            r#"{"provider": {"nvidia": {"options": {"baseURL": "http://localhost:8000/v1"}}}}"#,
        )
        .unwrap();
        setup_opencode_at(&stale, 1919).unwrap();
        assert!(read_json(&stale)["provider"].get("nvidia").is_none());

        let real = dir.path().join("real.json");
        fs::write(
            &real,
            r#"{"provider": {"nvidia": {"options": {"baseURL": "https://integrate.api.nvidia.com/v1"}}}}"#,
        )
        .unwrap();
        setup_opencode_at(&real, 1919).unwrap();
        assert_eq!(
            read_json(&real)["provider"]["nvidia"]["options"]["baseURL"],
            "https://integrate.api.nvidia.com/v1"
        );
    }

    #[test]
    fn opencode_invalid_json_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        let broken = "{not json";
        fs::write(&path, broken).unwrap();
        assert!(!setup_opencode_at(&path, 1919).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
        let backups = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains("_backup_"))
            .count();
        assert_eq!(backups, 0);
    }

    #[test]
    fn opencode_missing_file_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        assert!(!setup_opencode_at(&path, 1919).unwrap());
        assert!(!path.exists());
    }

    #[test]
    fn jcode_creates_the_provider_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::create_dir_all(dir.path()).unwrap();

        assert!(setup_jcode_at(&path, 1919).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        let parsed: toml_edit::DocumentMut = text.parse().unwrap();
        assert_eq!(
            parsed["providers"]["openvidia"]["base_url"].as_str(),
            Some("http://localhost:1919/v1")
        );
        assert_eq!(
            parsed["providers"]["openvidia"]["models"][0]["context_window"].as_integer(),
            Some(202752)
        );
        assert_eq!(
            parsed["provider"]["default_provider"].as_str(),
            Some("openvidia")
        );
        assert_eq!(
            parsed["provider"]["default_model"].as_str(),
            Some("openvidia")
        );
    }

    #[test]
    fn jcode_second_run_makes_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[provider]\ndefault_provider = \"openvidia\"\n").unwrap();
        setup_jcode_at(&path, 1919).unwrap();
        let backups = |dir: &Path| {
            std::fs::read_dir(dir)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().contains("_backup_"))
                .count()
        };
        let after_first = backups(dir.path());
        assert_eq!(after_first, 1);
        setup_jcode_at(&path, 1919).unwrap();
        assert_eq!(backups(dir.path()), after_first);
    }

    #[test]
    fn jcode_keeps_comments_and_updates_the_port() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "# user comment\n[providers.openvidia]\nbase_url = \"http://localhost:1111/v1\" # old\n",
        )
        .unwrap();

        assert!(setup_jcode_at(&path, 1919).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# user comment"));
        assert!(text.contains("http://localhost:1919/v1"));
        let parsed: toml_edit::DocumentMut = text.parse().unwrap();
        assert_eq!(
            parsed["provider"]["default_provider"].as_str(),
            Some("openvidia")
        );
    }

    #[test]
    fn jcode_keeps_a_default_provider_the_user_chose() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[provider]\ndefault_provider = \"anthropic\"\ndefault_model = \"claude\"\n",
        )
        .unwrap();

        setup_jcode_at(&path, 1919).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("default_provider = \"anthropic\""));
        assert!(text.contains("default_model = \"claude\""));
    }

    #[test]
    fn jcode_invalid_toml_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let broken = "[providers.openvidia\nbase_url = ";
        fs::write(&path, broken).unwrap();
        assert!(!setup_jcode_at(&path, 1919).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    }

    #[test]
    fn jcode_missing_directory_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("config.toml");
        assert!(!setup_jcode_at(&path, 1919).unwrap());
        assert!(!path.exists());
    }
}

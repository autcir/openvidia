//! `.teamswarm/config.json` parsed into typed Rust. Missing config keeps the
//! TeamSwarm defaults; a corrupt file is an error the UI can show.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const DEFAULT_GIRI: &str = "docs/squadra";

fn default_giri() -> String {
    DEFAULT_GIRI.to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateStep {
    #[serde(default, alias = "name")]
    pub nome: String,
    #[serde(default, alias = "when")]
    pub quando: String,
    #[serde(default, alias = "command")]
    pub comando: Vec<String>,
    #[serde(default, alias = "seconds")]
    pub secondi: Option<u64>,
    #[serde(default)]
    pub fuori: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxConfig {
    #[serde(default, alias = "read")]
    pub lettura: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmConfig {
    #[serde(default, alias = "description")]
    pub descrizione: String,
    #[serde(default = "default_giri", alias = "rounds")]
    pub giri: String,
    #[serde(default)]
    pub roadmap: Option<String>,
    #[serde(default, alias = "gate")]
    pub cancello: Vec<GateStep>,
    #[serde(default)]
    pub sandbox: SandboxConfig,
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            descrizione: String::new(),
            giri: default_giri(),
            roadmap: None,
            cancello: Vec::new(),
            sandbox: SandboxConfig::default(),
        }
    }
}

impl SwarmConfig {
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.giri.trim().is_empty() {
            problems.push("giri must not be empty".to_string());
        }
        for (index, step) in self.cancello.iter().enumerate() {
            if step.nome.trim().is_empty() {
                problems.push(format!("cancello[{index}].nome must not be empty"));
            }
            if step.quando.trim().is_empty() {
                problems.push(format!("cancello[{index}].quando must not be empty"));
            }
            if step.comando.is_empty() || step.comando[0].trim().is_empty() {
                problems.push(format!(
                    "cancello[{index}].comando must start with a program"
                ));
            }
            if step.secondi == Some(0) {
                problems.push(format!("cancello[{index}].secondi must be greater than 0"));
            }
        }
        problems
    }
}

pub const DEFAULT_ROADMAP: &str = "docs/ROADMAP";
pub const DEFAULT_DESCRIZIONE: &str = "a software project";

pub fn config_path(project_root: &Path) -> std::path::PathBuf {
    project_root.join(".teamswarm").join("config.json")
}

fn read_json_config(path: &Path) -> serde_json::Value {
    let Ok(text) = std::fs::read_to_string(path) else {
        return serde_json::Value::Object(serde_json::Map::new());
    };
    serde_json::from_str(&text)
        .unwrap_or_else(|_| serde_json::Value::Object(serde_json::Map::new()))
}

fn merge_json(base: &mut serde_json::Value, overlay: &serde_json::Value) {
    if let (Some(base_map), Some(overlay_map)) = (base.as_object_mut(), overlay.as_object()) {
        for (key, value) in overlay_map {
            if value.is_object() && base_map.get(key).is_some_and(|v| v.is_object()) {
                let mut current = base_map
                    .get(key)
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                merge_json(&mut current, value);
                base_map.insert(key.clone(), current);
            } else {
                base_map.insert(key.clone(), value.clone());
            }
        }
    }
}

pub fn load_config(project_root: &Path) -> Result<SwarmConfig, String> {
    let mut merged = serde_json::Value::Object(serde_json::Map::new());
    for dir in [".squadra", ".teamswarm"] {
        let path = project_root.join(dir).join("config.json");
        let value = read_json_config(&path);
        merge_json(&mut merged, &value);
    }
    let mut config: SwarmConfig =
        serde_json::from_value(merged).map_err(|e| format!("config.json: {e}"))?;
    if config.descrizione.trim().is_empty() {
        config.descrizione = DEFAULT_DESCRIZIONE.to_string();
    }
    config.giri = config.giri.trim_end_matches('/').to_string();
    let roadmap = config
        .roadmap
        .unwrap_or_else(|| DEFAULT_ROADMAP.to_string());
    config.roadmap = Some(roadmap.trim_end_matches('/').to_string());
    for step in &mut config.cancello {
        if step.secondi.is_none() {
            step.secondi = Some(300);
        }
    }
    let problems = config.validate();
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    Ok(config)
}

/// Rules, memory and vertical roles from `~/.teamswarm`, repo `.teamswarm`
/// and the legacy `.squadra` folders. The more specific folder wins.
pub fn read_rules(repo: &Path) -> String {
    let mut chunks = Vec::new();
    for folder in crate::paths::project_folders(repo) {
        if let Ok(text) = std::fs::read_to_string(folder.join("progetto.md")) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                chunks.push(trimmed.to_string());
            }
        }
    }
    chunks
        .join("\n\n")
        .lines()
        .take(120)
        .collect::<Vec<_>>()
        .join("\n")
}

pub type BaseRole = (
    Option<String>,
    Option<String>,
    Vec<String>,
    Vec<String>,
    String,
);

pub fn read_role(repo: &Path, name: &str) -> Option<BaseRole> {
    let mut found = None;
    for folder in crate::paths::project_folders(repo) {
        let path = folder.join("ruoli").join(format!("{name}.md"));
        if let Ok(text) = std::fs::read_to_string(&path) {
            let mut kind = None;
            let mut model = None;
            let mut reads = Vec::new();
            let mut files = Vec::new();
            let mut persona = text.trim().to_string();
            let mut lines = text.lines();
            if lines.next().is_some_and(|l| l.trim() == "---") {
                let mut front = Vec::new();
                let mut body = Vec::new();
                let mut closed = false;
                for line in lines {
                    if !closed && line.trim() == "---" {
                        closed = true;
                        continue;
                    }
                    if closed {
                        body.push(line);
                    } else {
                        front.push(line);
                    }
                }
                persona = body.join("\n").trim().to_string();
                for line in front {
                    if let Some((key, value)) = line.split_once(':') {
                        let key = key.trim();
                        let value = value.trim();
                        match key {
                            "tipo" => kind = Some(value.to_string()),
                            "modello" => model = Some(value.to_string()),
                            "leggi" => {
                                reads = value
                                    .split(',')
                                    .map(|v| v.trim().to_string())
                                    .filter(|v| !v.is_empty())
                                    .collect()
                            }
                            "file" => {
                                files = value
                                    .split(',')
                                    .map(|v| v.trim().to_string())
                                    .filter(|v| !v.is_empty())
                                    .collect()
                            }
                            _ => {}
                        }
                    }
                }
            }
            found = Some((model, kind, reads, files, persona));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let config = load_config(dir.path()).unwrap();
        assert_eq!(config.giri, DEFAULT_GIRI);
        assert!(config.cancello.is_empty());
    }

    #[test]
    fn config_parses_gate_and_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".teamswarm")).unwrap();
        std::fs::write(
            config_path(dir.path()),
            r#"{
              "descrizione": "demo",
              "giri": "docs/squadra",
              "cancello": [
                {"nome":"rustfmt","quando":"\\.rs$","comando":["rustfmt","--check","{files}"],"secondi":60},
                {"nome":"cargo","quando":"\\.rs$","comando":["cargo","test"],"fuori":true}
              ],
              "sandbox": {"lettura": ["/tmp/read"]}
            }"#,
        )
        .unwrap();
        let config = load_config(dir.path()).unwrap();
        assert_eq!(config.descrizione, "demo");
        assert_eq!(config.cancello.len(), 2);
        assert_eq!(config.cancello[0].secondi, Some(60));
        assert!(config.cancello[1].fuori);
        assert_eq!(config.sandbox.lettura, vec!["/tmp/read".to_string()]);
        assert!(config.validate().is_empty());
    }

    #[test]
    fn a_bad_gate_step_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".teamswarm")).unwrap();
        std::fs::write(
            config_path(dir.path()),
            r#"{"cancello":[{"nome":"","quando":"","comando":[],"secondi":0}]}"#,
        )
        .unwrap();
        let error = load_config(dir.path()).unwrap_err();
        assert!(error.contains("nome"));
        assert!(error.contains("comando"));
        assert!(error.contains("secondi"));
    }
}

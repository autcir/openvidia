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
    #[serde(default)]
    pub nome: String,
    #[serde(default)]
    pub quando: String,
    #[serde(default)]
    pub comando: Vec<String>,
    #[serde(default)]
    pub secondi: Option<u64>,
    #[serde(default)]
    pub fuori: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxConfig {
    #[serde(default)]
    pub lettura: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmConfig {
    #[serde(default)]
    pub descrizione: String,
    #[serde(default = "default_giri")]
    pub giri: String,
    #[serde(default)]
    pub roadmap: Option<String>,
    #[serde(default)]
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

pub fn config_path(project_root: &Path) -> std::path::PathBuf {
    project_root.join(".teamswarm").join("config.json")
}

pub fn load_config(project_root: &Path) -> Result<SwarmConfig, String> {
    let path = config_path(project_root);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(SwarmConfig::default());
    };
    let config: SwarmConfig =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let problems = config.validate();
    if problems.is_empty() {
        Ok(config)
    } else {
        Err(problems.join("; "))
    }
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

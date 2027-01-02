//! `.openvidia/team.json`: how the project checks a change.

use std::path::Path;

use serde::Deserialize;

use crate::glob;

pub const FILE: &str = ".openvidia/team.json";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub check: Vec<Check>,
    /// Ignored folders the checks need, such as `node_modules`.
    #[serde(default)]
    pub link: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub name: String,
    /// Patterns on the changed files. Empty means always.
    #[serde(default)]
    pub when: Vec<String>,
    pub command: Vec<String>,
    #[serde(default = "default_seconds")]
    pub seconds: u64,
}

fn default_seconds() -> u64 {
    300
}

impl Check {
    pub fn covers(&self, files: &[String]) -> bool {
        self.when.is_empty()
            || files
                .iter()
                .any(|file| self.when.iter().any(|pattern| glob::matches(pattern, file)))
    }
}

/// A missing file is an empty configuration. A broken one is an error: ignoring
/// it would apply changes that nobody checked.
pub fn load(repo: &Path) -> Result<Config, String> {
    let text = match std::fs::read_to_string(repo.join(FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(error) => return Err(format!("{FILE}: {error}")),
    };
    parse(&text).map_err(|error| format!("{FILE}: {error}"))
}

fn parse(text: &str) -> Result<Config, String> {
    let config: Config = serde_json::from_str(text).map_err(|error| error.to_string())?;
    for check in &config.check {
        if check.command.first().is_none_or(String::is_empty) {
            return Err(format!("check `{}` has no command", check.name));
        }
        if check.seconds == 0 {
            return Err(format!("check `{}` needs at least one second", check.name));
        }
    }
    for link in &config.link {
        if !crate::order::is_inside(link) || glob::is_pattern(link) {
            return Err(format!("`link` must name a folder of the project: {link}"));
        }
    }
    Ok(config)
}

/// The starting file for a project, with the check its build file suggests.
pub fn suggested(repo: &Path) -> String {
    let known: [(&str, &str, &[&str], &[&str]); 4] = [
        (
            "Cargo.toml",
            "tests",
            &["**/*.rs", "**/Cargo.toml"],
            &["cargo", "test"],
        ),
        ("package.json", "tests", &[], &["npm", "test"]),
        ("go.mod", "tests", &["**/*.go"], &["go", "test", "./..."]),
        (
            "pyproject.toml",
            "tests",
            &["**/*.py"],
            &["python3", "-m", "pytest", "-q"],
        ),
    ];
    let check: Vec<_> = known
        .iter()
        .filter(|(file, ..)| repo.join(file).is_file())
        .map(|(_, name, when, command)| {
            serde_json::json!({"name": name, "when": when, "command": command, "seconds": 600})
        })
        .collect();
    let link: &[&str] = if repo.join("package.json").is_file() {
        &["node_modules"]
    } else {
        &[]
    };
    format!("{:#}\n", serde_json::json!({"check": check, "link": link}))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_file_is_an_error_and_a_missing_one_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).unwrap().check.is_empty());
        std::fs::create_dir(dir.path().join(".openvidia")).unwrap();
        std::fs::write(dir.path().join(FILE), "{").unwrap();
        assert!(load(dir.path()).unwrap_err().starts_with(FILE));
        assert!(parse(r#"{"chek": []}"#).is_err());
        assert!(parse(r#"{"check": [{"name": "x", "command": []}]}"#).is_err());
        assert!(parse(r#"{"link": ["../other"]}"#).is_err());
    }

    #[test]
    fn the_suggested_file_can_be_read_back() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        let config = parse(&suggested(dir.path())).unwrap();
        assert_eq!(config.check.len(), 2);
        assert_eq!(config.link, ["node_modules"]);
        assert!(config.check[0].covers(&["src/a.rs".to_string()]));
        assert!(!config.check[0].covers(&["README.md".to_string()]));
    }
}

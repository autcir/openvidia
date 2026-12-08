use std::path::Path;

use serde_json::Value;

use crate::atomic_write;
use crate::error::ConfigError;

pub fn load_keys(config_dir: &Path) -> Vec<String> {
    let path = config_dir.join("keys.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };

    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };

    items
        .into_iter()
        .filter_map(|item| match item {
            Value::String(key) if !key.trim().is_empty() => Some(key),
            _ => None,
        })
        .collect()
}

pub fn save_keys(
    config_dir: &Path,
    keys: &[String],
    create_backup: bool,
) -> Result<(), ConfigError> {
    let path = config_dir.join("keys.json");
    let cleaned: Vec<String> = keys
        .iter()
        .filter(|key| !key.trim().is_empty())
        .cloned()
        .collect();

    if create_backup {
        if let Err(error) = atomic_write::create_backup(&path) {
            eprintln!("warning: keys.json backup failed: {error}");
        }
    }

    let serialized = serde_json::to_string_pretty(&cleaned)
        .map_err(|source| ConfigError::Serialize { source })?;
    atomic_write::atomic_write(&path, &serialized, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_keys_ignores_invalid_and_empty_entries() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("keys.json");
        std::fs::write(
            &path,
            r#"["nvapi-key", "", "  ", 42, "another-key"]"#,
        )
        .unwrap();

        assert_eq!(
            load_keys(temp.path()),
            vec!["nvapi-key".to_string(), "another-key".to_string()]
        );
    }

    #[test]
    fn save_keys_creates_backup_before_replacing_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("keys.json");
        std::fs::write(&path, "[\"old-key\"]").unwrap();

        save_keys(temp.path(), &["new-key".to_string()], true).unwrap();

        assert!(load_keys(temp.path()).contains(&"new-key".to_string()));
        assert!(temp
            .path()
            .read_dir()
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("keys_backup_")));
    }
}

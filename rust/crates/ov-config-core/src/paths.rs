use std::env;
use std::path::{Path, PathBuf};

use crate::error::ConfigError;

fn env_value(name: &str) -> Option<String> {
    env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}

fn home_dir() -> PathBuf {
    if let Some(home) = env_value("HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(home);
    }

    if let Some(home) = env_value("USERPROFILE").filter(|value| !value.is_empty()) {
        return PathBuf::from(home);
    }

    if let (Some(drive), Some(path)) = (env_value("HOMEDRIVE"), env_value("HOMEPATH")) {
        let joined = format!("{drive}{path}");
        if !joined.is_empty() {
            return PathBuf::from(joined);
        }
    }

    PathBuf::from(".")
}

pub fn config_dir() -> PathBuf {
    if cfg!(windows) {
        let base = env_value("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"));
        base.join("openvidia")
    } else if cfg!(target_os = "macos") {
        home_dir()
            .join("Library")
            .join("Application Support")
            .join("openvidia")
    } else {
        let base = env_value("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".config"));
        base.join("openvidia")
    }
}

pub fn data_dir() -> PathBuf {
    if cfg!(windows) {
        let base = env_value("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Local"));
        base.join("openvidia")
    } else if cfg!(target_os = "macos") {
        home_dir()
            .join("Library")
            .join("Application Support")
            .join("openvidia")
    } else {
        let base = env_value("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".local").join("share"));
        base.join("openvidia")
    }
}

pub fn ensure_private_dir(path: &Path) -> Result<(), ConfigError> {
    std::fs::create_dir_all(path).map_err(|source| ConfigError::io(path, source))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|source| ConfigError::io(path, source))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_dir_ends_with_openvidia() {
        assert!(config_dir().ends_with("openvidia"));
    }

    #[test]
    fn data_dir_ends_with_openvidia() {
        assert!(data_dir().ends_with("openvidia"));
    }

    #[test]
    fn ensure_private_dir_creates_directory() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("nested").join("openvidia");
        ensure_private_dir(&dir).unwrap();
        assert!(dir.is_dir());
    }
}

//! Startup repair for files an older version left world-readable
//! (`config.harden_config_permissions`). Unix only; on Windows it is a no-op.

use std::path::Path;

/// Tighten `keys*.json` files in `dir` to mode `0600`. Returns the repaired names.
pub fn harden_config_permissions(dir: &Path) -> Vec<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut fixed = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return fixed;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("keys") || !name.ends_with(".json") {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.permissions().mode() & 0o077 != 0 {
                let mut permissions = metadata.permissions();
                permissions.set_mode(0o600);
                if std::fs::set_permissions(entry.path(), permissions).is_ok() {
                    fixed.push(name);
                }
            }
        }
        fixed
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn repairs_world_readable_key_files_only() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let keys = dir.path().join("keys.json");
        let other = dir.path().join("notes.json");
        std::fs::write(&keys, "[]").unwrap();
        std::fs::write(&other, "[]").unwrap();
        std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o644)).unwrap();

        let fixed = harden_config_permissions(dir.path());
        assert_eq!(fixed, vec!["keys.json".to_string()]);
        let mode = std::fs::metadata(&keys).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let other_mode = std::fs::metadata(&other).unwrap().permissions().mode() & 0o777;
        assert_eq!(other_mode, 0o644);
    }

    #[test]
    fn missing_directory_is_harmless() {
        let dir = tempfile::tempdir().unwrap();
        assert!(harden_config_permissions(&dir.path().join("missing")).is_empty());
    }
}

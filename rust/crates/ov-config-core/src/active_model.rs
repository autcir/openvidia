//! The remembered model (`config.load_active_model`) and the first starred
//! preset (`config.load_saved_presets`).

use std::path::Path;

use serde_json::Value;

/// `active_model` file, trimmed; empty when missing.
pub fn load_active_model(config_dir: &Path) -> String {
    std::fs::read_to_string(config_dir.join("active_model"))
        .map(|model| model.trim().to_string())
        .unwrap_or_default()
}

/// First starred preset from `presets.json`, if any.
pub fn first_preset(config_dir: &Path) -> Option<String> {
    let value: Value =
        serde_json::from_str(&std::fs::read_to_string(config_dir.join("presets.json")).ok()?)
            .ok()?;
    value.as_array()?.first()?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_model_and_presets() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_active_model(dir.path()), "");
        std::fs::write(dir.path().join("active_model"), "a/b\n").unwrap();
        assert_eq!(load_active_model(dir.path()), "a/b");
        std::fs::write(dir.path().join("presets.json"), r#"["x/y"]"#).unwrap();
        assert_eq!(first_preset(dir.path()).as_deref(), Some("x/y"));
    }
}

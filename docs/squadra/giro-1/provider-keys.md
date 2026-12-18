---
modello: auto
tipo: file
file:
  - rust/crates/ov-config-core/src/provider_keys.rs
  - rust/crates/ov-config-core/src/lib.rs
leggi:
  - rust/crates/ov-config-core/src/keys.rs
  - rust/crates/ov-config-core/src/atomic_write.rs
  - rust/crates/ov-config-core/src/error.rs
---
GOAL: per-provider key storage in `provider-keys.json` with a private atomic writer and tests.

1. Create `rust/crates/ov-config-core/src/provider_keys.rs` with exactly this content:

```rust
/tmp/tmpljq557gt.rs:

//! Per-provider API keys stored in `provider-keys.json`.
//!
//! NVIDIA NIM keeps using `keys.json`; every other provider has an entry here,
//! keyed by provider id (`openrouter`, `tokenrouter`, `experiential`). The file
//! is private (0600) and written atomically, like `keys.json`.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::atomic_write;
use crate::error::ConfigError;

pub const PROVIDER_KEYS_FILE: &str = "provider-keys.json";

/// Load `provider-keys.json`: an object mapping provider id to a JSON array of
/// keys. Missing, corrupt or wrongly shaped files yield an empty map. Keys are
/// trimmed, empty entries are skipped and duplicates are removed in order.
pub fn load_provider_file_keys(config_dir: &Path) -> BTreeMap<String, Vec<String>> {
    let path = config_dir.join(PROVIDER_KEYS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&text) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (provider, value) in root {
        let Value::Array(items) = value else {
            continue;
        };
        let mut keys = Vec::new();
        for item in items {
            let Value::String(raw) = item else {
                continue;
            };
            let cleaned = raw.trim();
            if cleaned.is_empty() || keys.iter().any(|k| k == cleaned) {
                continue;
            }
            keys.push(cleaned.to_string());
        }
        let provider = provider.trim();
        if !provider.is_empty() && !keys.is_empty() {
            out.insert(provider.to_string(), keys);
        }
    }
    out
}

/// Replace one provider's keys in `provider-keys.json`, preserving the others.
/// An empty list removes the provider entry.
pub fn save_provider_keys(
    config_dir: &Path,
    provider: &str,
    keys: &[String],
) -> Result<(), ConfigError> {
    let provider = provider.trim();
    if provider.is_empty() {
        return Err(ConfigError::validation("provider", "must not be empty"));
    }
    let mut all = load_provider_file_keys(config_dir);
    let mut cleaned: Vec<String> = Vec::new();
    for key in keys {
        let key = key.trim();
        if !key.is_empty() && !cleaned.iter().any(|k| k == key) {
            cleaned.push(key.to_string());
        }
    }
    if cleaned.is_empty() {
        all.remove(provider);
    } else {
        all.insert(provider.to_string(), cleaned);
    }
    let serialized =
        serde_json::to_string_pretty(&all).map_err(|source| ConfigError::Serialize { source })?;
    atomic_write::atomic_write(&config_dir.join(PROVIDER_KEYS_FILE), &serialized, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_tolerates_missing_corrupt_and_wrong_shapes() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_provider_file_keys(dir.path()).is_empty());
        std::fs::write(dir.path().join(PROVIDER_KEYS_FILE), "{broken").unwrap();
        assert!(load_provider_file_keys(dir.path()).is_empty());
        std::fs::write(
            dir.path().join(PROVIDER_KEYS_FILE),
            r#"{"openrouter":"not-a-list","tokenrouter":{"keys":["x"]}}"#,
        )
        .unwrap();
        assert!(load_provider_file_keys(dir.path()).is_empty());
    }

    #[test]
    fn load_cleans_entries_and_deduplicates_in_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(PROVIDER_KEYS_FILE),
            r#"{"openrouter":["  k1  ", "", "k2", "k1", 7], "tokenrouter": ["  "]}"#,
        )
        .unwrap();
        let got = load_provider_file_keys(dir.path());
        assert_eq!(got.len(), 1);
        assert_eq!(
            got.get("openrouter").map(Vec::as_slice),
            Some(["k1".to_string(), "k2".to_string()].as_slice())
        );
    }

    #[test]
    fn save_preserves_other_providers_and_removes_empty_ones() {
        let dir = tempfile::tempdir().unwrap();
        save_provider_keys(
            dir.path(),
            "openrouter",
            &["or-1".to_string(), " or-2 ".to_string(), "or-1".to_string()],
        )
        .unwrap();
        save_provider_keys(dir.path(), "tokenrouter", &["tkr-1".to_string()]).unwrap();
        let got = load_provider_file_keys(dir.path());
        assert_eq!(
            got.get("openrouter").map(Vec::as_slice),
            Some(["or-1".to_string(), "or-2".to_string()].as_slice())
        );
        assert_eq!(
            got.get("tokenrouter").map(Vec::as_slice),
            Some(["tkr-1".to_string()].as_slice())
        );
        save_provider_keys(dir.path(), "tokenrouter", &[]).unwrap();
        let got = load_provider_file_keys(dir.path());
        assert!(!got.contains_key("tokenrouter"));
        assert!(got.contains_key("openrouter"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(PROVIDER_KEYS_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn save_rejects_an_empty_provider_name() {
        let dir = tempfile::tempdir().unwrap();
        assert!(save_provider_keys(dir.path(), "  ", &["k".to_string()]).is_err());
    }
}
```

2. In `rust/crates/ov-config-core/src/lib.rs`, add `pub mod provider_keys;` in alphabetical order between `pub mod paths;` and `pub mod token;`. Change nothing else in that file.

CHECK:
- only the two listed files changed
- `provider_keys.rs` has no `unwrap`, `expect` or `panic` outside `#[cfg(test)]`
- tests cover missing/corrupt load, cleaning, preserving other providers and the 0600 mode

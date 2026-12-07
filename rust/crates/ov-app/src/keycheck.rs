//! Comparison of the keys in memory with `keys.json`. On 5 Dec 2025 the file was cut
//! down to one key by concurrent writes while the process kept all of them; nothing said
//! so until a restart lost the rest. A difference is now reported in `/api/status`
//! (`keys_file_differs`) and logged once per change.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::config;
use crate::forward::AppState;

const INTERVAL: Duration = Duration::from_secs(30);

/// True when the set of keys on disk differs from the set in memory.
pub fn differs(dir: &Path, in_memory: &[String]) -> bool {
    let mem: BTreeSet<&str> = in_memory.iter().map(String::as_str).collect();
    let disk = config::load_keys(dir);
    let disk: BTreeSet<&str> = disk.iter().map(String::as_str).collect();
    mem != disk
}

pub fn state_differs(st: &AppState) -> bool {
    differs(&st.config_dir, &st.pool.keys())
}

pub fn spawn(st: Arc<AppState>) {
    tokio::spawn(async move {
        let mut last = false;
        loop {
            tokio::time::sleep(INTERVAL).await;
            let now = state_differs(&st);
            if now && !last {
                st.log(&format!(
                    "⚠ keys.json differs from the {} keys in memory (file changed or truncated)",
                    st.pool.key_count()
                ));
            } else if !now && last {
                st.log("✓ keys.json matches the keys in memory again");
            }
            last = now;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_truncated_file_and_ignores_order() {
        let d = tempfile::tempdir().unwrap();
        let mem = vec!["k1".to_string(), "k2".to_string()];
        std::fs::write(d.path().join("keys.json"), r#"["k2","k1"]"#).unwrap();
        assert!(!differs(d.path(), &mem));
        std::fs::write(d.path().join("keys.json"), r#"["k1"]"#).unwrap();
        assert!(differs(d.path(), &mem));
    }
}

//! Repair of a retired active model. At start, and whenever the active model's circuit is
//! open (a 410 «end of life» opens it) or the provider keeps answering that it does not serve
//! it (404: some models are withdrawn that way), the proxy moves `active_model` to a model that
//! works and writes it back, so the `openvidia` alias stops answering 503.
//!
//! The Python tree resolves the alias lazily in `proxy_app.py:56-70` (`default_model`) and
//! persists the selection in `webui.py:247-248`; it has no startup repair, so this is the
//! behaviour the coordinator asked to match. Candidates come only from the user's presets
//! and from models with fresh passing evidence, never from catalog presence alone.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ov_probe::validation::ValidationStore;

use crate::forward::AppState;
use crate::{config, prober, swap};

const WATCH_INTERVAL: Duration = Duration::from_secs(60);

/// The model to switch to, or `None` when the active one is fine or nothing qualifies.
/// `live` is the API catalog when it could be fetched; `None` skips the catalog test.
pub fn replacement(
    dir: &Path,
    active: &str,
    live: Option<&[String]>,
    unusable: &dyn Fn(&str) -> bool,
) -> Option<String> {
    if active.is_empty() {
        return None;
    }
    let listed = |m: &str| live.is_none_or(|l| l.iter().any(|x| x == m));
    if listed(active) && !unusable(active) {
        return None;
    }
    let usable = |m: &str| m != active && listed(m) && !unusable(m);
    let presets = swap::load_presets(dir);
    let passed = ValidationStore::new(dir).passed();
    presets
        .iter()
        .chain(passed.iter())
        .find(|m| usable(m))
        .cloned()
}

/// One repair pass. Returns the new active model when it changed.
pub async fn repair_once(st: &Arc<AppState>, fetch_live: bool) -> Option<String> {
    let live = if fetch_live {
        prober::fetch_api_ids(st).await
    } else {
        None
    };
    let active = st.default_model();
    let pool = st.pool.clone();
    let new = replacement(&st.config_dir, &active, live.as_deref(), &|m| {
        pool.is_model_circuit_open(m) || pool.is_withdrawn(m)
    })?;
    if let Ok(mut a) = st.active_model.lock() {
        *a = new.clone();
    }
    config::ensure_private_dir(&st.config_dir);
    let _ = config::write_private(&st.config_dir.join("active_model"), &new);
    st.log(&format!(
        "⇄ active model {active} is retired or unavailable → {new} (written to active_model)"
    ));
    Some(new)
}

pub fn spawn(st: Arc<AppState>) {
    tokio::spawn(async move {
        repair_once(&st, true).await;
        loop {
            tokio::time::sleep(WATCH_INTERVAL).await;
            repair_once(&st, false).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(presets: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("presets.json"), presets).unwrap();
        d
    }

    #[test]
    fn healthy_active_model_is_kept() {
        let d = dir(r#"["b/b"]"#);
        let live = vec!["a/a".to_string(), "b/b".to_string()];
        assert_eq!(replacement(d.path(), "a/a", Some(&live), &|_| false), None);
    }

    #[test]
    fn model_missing_from_the_live_catalog_is_replaced() {
        let d = dir(r#"["gone/x","b/b"]"#);
        let live = vec!["b/b".to_string()];
        assert_eq!(
            replacement(d.path(), "a/a", Some(&live), &|_| false),
            Some("b/b".into())
        );
    }

    #[test]
    fn open_circuit_replaces_and_skips_open_candidates() {
        let d = dir(r#"["c/c","b/b"]"#);
        let open = |m: &str| m == "a/a" || m == "c/c";
        assert_eq!(
            replacement(d.path(), "a/a", None, &open),
            Some("b/b".into())
        );
    }

    #[test]
    fn nothing_qualifying_leaves_the_choice_alone() {
        let d = dir("[]");
        assert_eq!(replacement(d.path(), "a/a", Some(&[]), &|_| false), None);
    }
}

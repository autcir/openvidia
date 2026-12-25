//! Runtime state per provider: its own key pool, endpoint breaker, base URL and
//! catalog cache. The NVIDIA NIM runtime shares the legacy `AppState.pool` and
//! `AppState.breaker` so every existing caller and test keeps working.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ov_http::breaker::EndpointBreaker;
use serde_json::{Value, json};

use crate::pool::NativePool;
use crate::providers::{self, ProviderId};

/// Provider catalogs are cached for five minutes; a failed fetch is retried
/// after thirty seconds instead of hammering a down provider on every request.
pub const CATALOG_TTL: Duration = Duration::from_secs(300);
pub const CATALOG_RETRY: Duration = Duration::from_secs(30);
pub const CATALOG_FETCH_TIMEOUT: Duration = Duration::from_secs(8);
pub const CATALOG_MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct CatalogCache {
    pub models: Vec<Value>,
    pub fetched_at: Option<Instant>,
    pub last_attempt: Option<Instant>,
    pub last_error: Option<String>,
}

impl CatalogCache {
    pub fn fresh(&self, now: Instant) -> bool {
        self.fetched_at
            .is_some_and(|t| now.duration_since(t) < CATALOG_TTL)
    }

    pub fn recently_failed(&self, now: Instant) -> bool {
        self.last_error.is_some()
            && self
                .last_attempt
                .is_some_and(|t| now.duration_since(t) < CATALOG_RETRY)
    }
}

pub struct ProviderRuntime {
    pub id: ProviderId,
    pub pool: Arc<NativePool>,
    pub breaker: Arc<EndpointBreaker>,
    pub base_url: String,
    pub catalog: Mutex<CatalogCache>,
    pub catalog_lock: tokio::sync::Mutex<()>,
}

impl ProviderRuntime {
    pub fn new(
        id: ProviderId,
        pool: Arc<NativePool>,
        breaker: Arc<EndpointBreaker>,
        base_url: String,
    ) -> Self {
        Self {
            id,
            pool,
            breaker,
            base_url,
            catalog: Mutex::new(CatalogCache::default()),
            catalog_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn catalog_snapshot(&self) -> CatalogCache {
        self.catalog
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn summary(&self) -> Value {
        let (live, total) = self.pool.count_live();
        let cache = self.catalog_snapshot();
        let endpoints = self.breaker.as_dict()["endpoints"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let healthy = endpoints
            .iter()
            .filter(|endpoint| endpoint["healthy"] == json!(true))
            .count();
        let now = Instant::now();
        json!({
            "id": self.id.id(),
            "prefix": self.id.prefix(),
            "label": self.id.label(),
            "base_url": self.base_url,
            "keys": total,
            "live_keys": live,
            "n_keys": total,
            "n_live_rpm": live,
            "endpoints": endpoints,
            "healthy_endpoints": healthy,
            "catalog": {
                "models": cache.models.len(),
                "fetched": cache.fetched_at.is_some(),
                "fresh": cache.fresh(now),
                "age_s": cache.fetched_at.map(|t| now.duration_since(t).as_secs()),
                "error": cache.last_error,
            },
            "health_models": self.pool.model_health().len(),
            "capacity": {
                "n_keys": total,
                "n_live_rpm": live,
            },
        })
    }
}

/// The four runtimes in provider order: NIM first, then the prefixed providers.
pub struct ProviderRegistry {
    runtimes: Vec<Arc<ProviderRuntime>>,
}

impl ProviderRegistry {
    pub fn new(runtimes: Vec<Arc<ProviderRuntime>>) -> Self {
        Self { runtimes }
    }

    pub fn get(&self, id: ProviderId) -> Option<Arc<ProviderRuntime>> {
        self.runtimes.iter().find(|r| r.id == id).cloned()
    }

    pub fn all(&self) -> &[Arc<ProviderRuntime>] {
        &self.runtimes
    }

    pub fn total_keys(&self) -> usize {
        self.runtimes
            .iter()
            .map(|runtime| runtime.pool.key_count())
            .sum()
    }

    pub fn total_live(&self) -> (usize, usize) {
        self.runtimes.iter().fold((0, 0), |(live, total), runtime| {
            let (l, t) = runtime.pool.count_live();
            (live + l, total + t)
        })
    }

    pub fn summaries(&self) -> Vec<Value> {
        self.runtimes
            .iter()
            .map(|runtime| runtime.summary())
            .collect()
    }
}

/// Load a provider's keys. NIM keeps reading `keys.json`. Every other provider
/// reads `provider-keys.json` first, then its documented environment names,
/// merging without duplicates.
pub fn load_keys_for_provider(
    config_dir: &Path,
    provider: ProviderId,
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    if provider == ProviderId::Nim {
        return ov_config_core::keys::load_keys(config_dir);
    }
    let file = ov_config_core::provider_keys::load_provider_file_keys(config_dir);
    let file_keys = file.get(provider.id()).cloned().unwrap_or_default();
    let mut env_keys = Vec::new();
    for name in provider.env_names() {
        if let Some(value) = env(name) {
            env_keys.extend(providers::split_env_keys(&value));
        }
    }
    providers::merge_keys(&file_keys, &env_keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_keys_merge_file_then_environment() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("provider-keys.json"),
            r#"{"openrouter":["or-file"],"tokenrouter":["tkr-file"]}"#,
        )
        .unwrap();
        let env = |name: &str| match name {
            "OPENVIDIA_OPENROUTER_KEYS" => Some("or-file,or-env".to_string()),
            "OPENVIDIA_TOKENROUTER_KEYS" => Some("tkr-env".to_string()),
            _ => None,
        };
        assert_eq!(
            load_keys_for_provider(dir.path(), ProviderId::OpenRouter, &env),
            vec!["or-file".to_string(), "or-env".to_string()]
        );
        assert_eq!(
            load_keys_for_provider(dir.path(), ProviderId::TokenRouter, &env),
            vec!["tkr-file".to_string(), "tkr-env".to_string()]
        );
        assert!(load_keys_for_provider(dir.path(), ProviderId::Experiential, &env).is_empty());
    }

    /// A key somebody exported for another program may be a paid one.
    #[test]
    fn a_generic_key_in_the_environment_turns_no_provider_on() {
        let dir = tempfile::tempdir().unwrap();
        let env = |name: &str| (!name.starts_with("OPENVIDIA_")).then(|| "paid-key".to_string());
        for provider in ProviderId::all() {
            assert!(load_keys_for_provider(dir.path(), *provider, &env).is_empty());
        }
    }

    #[test]
    fn nim_keys_come_only_from_keys_json() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keys.json"), r#"["nvapi-one"]"#).unwrap();
        let env = |_: &str| Some("must-not-be-read".to_string());
        assert_eq!(
            load_keys_for_provider(dir.path(), ProviderId::Nim, &env),
            vec!["nvapi-one".to_string()]
        );
    }

    #[test]
    fn registry_totals_and_summary_reflect_the_pools() {
        let nim_pool = Arc::new(NativePool::new(vec!["k1".into()], Box::new(|_| {})));
        let or_pool = Arc::new(NativePool::new(
            vec!["o1".into(), "o2".into()],
            Box::new(|_| {}),
        ));
        let nim = Arc::new(ProviderRuntime::new(
            ProviderId::Nim,
            nim_pool,
            Arc::new(EndpointBreaker::new(&[
                "https://integrate.api.nvidia.com/v1",
            ])),
            "https://integrate.api.nvidia.com/v1/".into(),
        ));
        let openrouter = Arc::new(ProviderRuntime::new(
            ProviderId::OpenRouter,
            or_pool,
            Arc::new(EndpointBreaker::new(&["https://openrouter.ai/api/v1"])),
            "https://openrouter.ai/api/v1/".into(),
        ));
        let registry = ProviderRegistry::new(vec![nim, openrouter]);
        assert_eq!(registry.total_keys(), 3);
        assert_eq!(registry.total_live(), (3, 3));
        assert!(registry.get(ProviderId::OpenRouter).is_some());
        assert!(registry.get(ProviderId::TokenRouter).is_none());
        let summary = registry.get(ProviderId::OpenRouter).unwrap().summary();
        assert_eq!(summary["prefix"], json!("on-opr"));
        assert_eq!(summary["keys"], json!(2));
        assert_eq!(summary["catalog"]["models"], json!(0));
        assert_eq!(registry.summaries().len(), 2);
    }
}

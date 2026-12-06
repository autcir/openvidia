//! Port of `openvidia/provider_fallback.py`: opt-in alternative providers.

use std::fmt;
use std::path::Path;

use serde_json::{Map, Value};

use crate::client::PROVIDER_TIMEOUT;
use crate::redact::mask_key;

#[derive(Clone, PartialEq)]
pub struct ProviderConfig {
    pub name: String,
    pub base_url: String,
    api_key: String,
    /// Insertion order matters: the first value is the default model.
    pub models_map: Map<String, Value>,
}

impl ProviderConfig {
    pub fn new(name: &str, base_url: &str, api_key: &str, models_map: Map<String, Value>) -> Self {
        Self {
            name: name.to_string(),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            models_map,
        }
    }

    pub fn api_key(&self) -> &str {
        &self.api_key
    }
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("api_key", &mask_key(&self.api_key))
            .field("models_map", &self.models_map)
            .finish()
    }
}

const LOCAL_PREFIXES: [&str; 3] = ["http://localhost:", "http://127.0.0.1:", "http://[::1]:"];

/// Port of `load_provider_configs`. `env` resolves `api_key_env` names (empty = unset).
/// A corrupt or missing `providers.json` yields no providers; it never fails.
pub fn load_provider_configs(
    config_dir: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<ProviderConfig> {
    let Ok(bytes) = std::fs::read(config_dir.join("providers.json")) else {
        return Vec::new();
    };
    let Ok(Value::Array(entries)) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries {
        let Value::Object(entry) = entry else {
            continue;
        };
        let (Some(Value::String(name)), Some(Value::String(base_url))) =
            (entry.get("name"), entry.get("base_url"))
        else {
            continue;
        };
        let Some(Value::String(key_env)) = entry.get("api_key_env") else {
            continue;
        };
        let Some(api_key) = env(key_env).filter(|v| !v.is_empty()) else {
            continue;
        };
        let local = LOCAL_PREFIXES.iter().any(|p| base_url.starts_with(p));
        if !base_url.starts_with("https://") && !local {
            continue;
        }
        let models_map = match entry.get("models") {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        };
        out.push(ProviderConfig::new(name, base_url, &api_key, models_map));
    }
    out
}

/// `load_provider_configs` reading the process environment.
pub fn load_provider_configs_from_env(config_dir: &Path) -> Vec<ProviderConfig> {
    load_provider_configs(config_dir, &|n| std::env::var(n).ok())
}

/// Port of `rewrite_payload`: map the requested model onto the provider's own id.
pub fn rewrite_payload(
    payload: &Map<String, Value>,
    provider: &ProviderConfig,
) -> Map<String, Value> {
    let mut copied = payload.clone();
    let mapped = match copied.get("model") {
        Some(Value::String(m)) if provider.models_map.contains_key(m) => {
            provider.models_map.get(m).cloned()
        }
        _ => provider.models_map.values().next().cloned(),
    };
    if let Some(m) = mapped {
        copied.insert("model".to_string(), m);
    }
    copied
}

/// Port of `try_fallback`: one attempt, `None` on any failure or non-2xx status.
///
/// The connection and the response headers must arrive within `PROVIDER_TIMEOUT`.
/// The body is not read here: the caller relays it with `relay::relay_stream`.
pub async fn try_fallback(
    client: &reqwest::Client,
    payload: &Map<String, Value>,
    provider: &ProviderConfig,
) -> Option<reqwest::Response> {
    let body = serde_json::to_vec(&rewrite_payload(payload, provider)).ok()?;
    let send = client
        .post(format!("{}/chat/completions", provider.base_url))
        .header("Authorization", format!("Bearer {}", provider.api_key))
        .header("User-Agent", "openvidia/2.0")
        .header("Content-Type", "application/json")
        .body(body)
        .send();
    let resp = tokio::time::timeout(PROVIDER_TIMEOUT, send)
        .await
        .ok()?
        .ok()?;
    resp.status().is_success().then_some(resp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => Map::new(),
        }
    }

    #[test]
    fn debug_never_shows_the_key() {
        let p = ProviderConfig::new(
            "b",
            "https://x/v1",
            "sk-supersecretkeyvalue1234",
            Map::new(),
        );
        let text = format!("{p:?}");
        assert!(!text.contains("supersecret"));
        assert!(text.contains("sk-su…1234"));
    }

    #[test]
    fn rewrite_uses_map_then_first_value() {
        let p = ProviderConfig::new("b", "https://x", "k", obj(json!({"a":"A","b":"B"})));
        assert_eq!(
            rewrite_payload(&obj(json!({"model":"b"})), &p)["model"],
            "B"
        );
        assert_eq!(
            rewrite_payload(&obj(json!({"model":"z"})), &p)["model"],
            "A"
        );
        assert_eq!(rewrite_payload(&obj(json!({"model":7})), &p)["model"], "A");
        let empty = ProviderConfig::new("b", "https://x", "k", Map::new());
        assert_eq!(
            rewrite_payload(&obj(json!({"model":"z"})), &empty)["model"],
            "z"
        );
    }

    #[test]
    fn load_reads_environment_and_skips_bad_entries() {
        let dir = tempfile::tempdir();
        let Ok(dir) = dir else { return };
        let file = json!([
            {"name":"ok","base_url":"https://api.example/v1/","api_key_env":"K","models":{"m":"n"}},
            {"name":"nokey","base_url":"https://api.example/v1","api_key_env":"MISSING"},
            {"name":"plain","base_url":"http://evil.example/v1","api_key_env":"K"},
            {"name":"local","base_url":"http://127.0.0.1:9/v1","api_key_env":"K"},
            "junk"
        ]);
        assert!(std::fs::write(dir.path().join("providers.json"), file.to_string()).is_ok());
        let env = |n: &str| (n == "K").then(|| "secret".to_string());
        let got = load_provider_configs(dir.path(), &env);
        let names: Vec<&str> = got.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["ok", "local"]);
        assert_eq!(got[0].base_url, "https://api.example/v1");
        assert_eq!(got[0].api_key(), "secret");
    }

    #[test]
    fn load_tolerates_missing_and_corrupt_files() {
        let Ok(dir) = tempfile::tempdir() else { return };
        let env = |_: &str| Some("x".to_string());
        assert!(load_provider_configs(dir.path(), &env).is_empty());
        let _ = std::fs::write(dir.path().join("providers.json"), "{broken");
        assert!(load_provider_configs(dir.path(), &env).is_empty());
        let _ = std::fs::write(dir.path().join("providers.json"), "{\"name\":\"x\"}");
        assert!(load_provider_configs(dir.path(), &env).is_empty());
    }
}

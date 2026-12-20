//! Provider namespaces of the multi-provider proxy: `on-nim`, `on-opr`,
//! `on-tkr`, `on-exp` and `on-zen`. The parser only strips the prefix from the
//! upstream `model` field; an unprefixed model keeps meaning NVIDIA NIM
//! (legacy alias).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{Map, Value, json};

pub const PREFIX_NIM: &str = "on-nim";
pub const PREFIX_OPENROUTER: &str = "on-opr";
pub const PREFIX_TOKENROUTER: &str = "on-tkr";
pub const PREFIX_EXPERIENTIAL: &str = "on-exp";
pub const PREFIX_ZEN: &str = "on-zen";

pub const NIM_BASE_URL: &str = "https://integrate.api.nvidia.com/v1";
pub const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";
pub const TOKENROUTER_BASE_URL: &str = "https://api.tokenrouter.com/v1";
pub const EXPERIENTIAL_BASE_URL: &str = "https://api.experientiallabs.ai/v1";
pub const ZEN_BASE_URL: &str = "https://opencode.ai/zen/v1";

pub const PROVIDER_ENDPOINTS_FILE: &str = "provider-endpoints.json";
pub const PROVIDER_FAILOVER_FILE: &str = "provider-failover.json";

const LOCAL_PREFIXES: [&str; 3] = ["http://localhost:", "http://127.0.0.1:", "http://[::1]:"];

const NIM_ENV: &[&str] = &["OPENVIDIA_NIM_KEYS", "NVIDIA_API_KEY"];
const OPENROUTER_ENV: &[&str] = &[
    "OPENVIDIA_OPENROUTER_KEYS",
    "OPENROUTER_API_KEY",
    "ER0S_OPENROUTER_API_KEY",
    "OPENROUTER_API_KEY_2",
    "OPENROUTER_API_KEY_BARATTO",
    "MARKETTINA_OPENROUTER_API_KEY",
];
const TOKENROUTER_ENV: &[&str] = &[
    "OPENVIDIA_TOKENROUTER_KEYS",
    "TOKENROUTER_API_KEY",
    "TOKENROUTER_API_KEY_BARATTO",
    "TOKENROUTER_API_KEY_RUSSO",
    "TOKENROUTER_API_KEY_SOLISO",
];
const EXPERIENTIAL_ENV: &[&str] = &[
    "OPENVIDIA_EXPERIENTIAL_KEYS",
    "EXPERIENTIAL_API_KEY",
    "EXPERIENTIAL_API_KEY_BARATTO",
];
const ZEN_ENV: &[&str] = &[
    "OPENVIDIA_ZEN_KEYS",
    "OPENCODE_API_KEY",
    "OPENCODE_ZEN_API_KEY",
    "ZEN_API_KEY",
];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ProviderId {
    Nim,
    OpenRouter,
    TokenRouter,
    Experiential,
    Zen,
}

const ALL_PROVIDERS: [ProviderId; 5] = [
    ProviderId::Nim,
    ProviderId::OpenRouter,
    ProviderId::TokenRouter,
    ProviderId::Experiential,
    ProviderId::Zen,
];

impl ProviderId {
    pub fn all() -> &'static [ProviderId] {
        &ALL_PROVIDERS
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Nim => "nim",
            Self::OpenRouter => "openrouter",
            Self::TokenRouter => "tokenrouter",
            Self::Experiential => "experiential",
            Self::Zen => "zen",
        }
    }

    pub fn prefix(self) -> &'static str {
        match self {
            Self::Nim => PREFIX_NIM,
            Self::OpenRouter => PREFIX_OPENROUTER,
            Self::TokenRouter => PREFIX_TOKENROUTER,
            Self::Experiential => PREFIX_EXPERIENTIAL,
            Self::Zen => PREFIX_ZEN,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Nim => "NVIDIA NIM",
            Self::OpenRouter => "OpenRouter",
            Self::TokenRouter => "TokenRouter",
            Self::Experiential => "Experiential",
            Self::Zen => "OpenCode Zen",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Nim => NIM_BASE_URL,
            Self::OpenRouter => OPENROUTER_BASE_URL,
            Self::TokenRouter => TOKENROUTER_BASE_URL,
            Self::Experiential => EXPERIENTIAL_BASE_URL,
            Self::Zen => ZEN_BASE_URL,
        }
    }

    pub fn env_base_url(self) -> Option<&'static str> {
        match self {
            Self::Nim => None,
            Self::OpenRouter => Some("OPENVIDIA_OPENROUTER_BASE_URL"),
            Self::TokenRouter => Some("OPENVIDIA_TOKENROUTER_BASE_URL"),
            Self::Experiential => Some("OPENVIDIA_EXPERIENTIAL_BASE_URL"),
            Self::Zen => Some("OPENVIDIA_ZEN_BASE_URL"),
        }
    }

    pub fn env_names(self) -> &'static [&'static str] {
        match self {
            Self::Nim => NIM_ENV,
            Self::OpenRouter => OPENROUTER_ENV,
            Self::TokenRouter => TOKENROUTER_ENV,
            Self::Experiential => EXPERIENTIAL_ENV,
            Self::Zen => ZEN_ENV,
        }
    }

    pub fn from_prefix(value: &str) -> Option<Self> {
        match value {
            PREFIX_NIM => Some(Self::Nim),
            PREFIX_OPENROUTER => Some(Self::OpenRouter),
            PREFIX_TOKENROUTER => Some(Self::TokenRouter),
            PREFIX_EXPERIENTIAL => Some(Self::Experiential),
            PREFIX_ZEN => Some(Self::Zen),
            _ => None,
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        match value {
            "nim" => Some(Self::Nim),
            "openrouter" => Some(Self::OpenRouter),
            "tokenrouter" => Some(Self::TokenRouter),
            "experiential" => Some(Self::Experiential),
            "zen" => Some(Self::Zen),
            _ => None,
        }
    }

    pub fn from_token(value: &str) -> Option<Self> {
        Self::from_prefix(value).or_else(|| Self::from_id(value))
    }
}

/// Parse `on-<provider>/<upstream>`; `None` for unprefixed IDs and unknown prefixes.
pub fn parse_prefixed(model: &str) -> Option<(ProviderId, &str)> {
    let (prefix, rest) = model.split_once('/')?;
    let provider = ProviderId::from_prefix(prefix)?;
    (!rest.is_empty()).then_some((provider, rest))
}

/// Provider and upstream model for any request ID. Unknown prefixes stay NIM.
pub fn resolve(model: &str) -> (ProviderId, &str) {
    parse_prefixed(model).unwrap_or((ProviderId::Nim, model))
}

pub fn prefixed(provider: ProviderId, upstream: &str) -> String {
    format!("{}/{}", provider.prefix(), upstream)
}

pub fn split_env_keys(value: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    value
        .split([',', '\n', ';'])
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .filter(|key| seen.insert((*key).to_string()))
        .map(str::to_string)
        .collect()
}

/// File keys first, then environment values, duplicates removed in order.
pub fn merge_keys(file: &[String], env_values: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for key in file.iter().chain(env_values.iter()) {
        let key = key.trim();
        if !key.is_empty() && seen.insert(key.to_string()) {
            out.push(key.to_string());
        }
    }
    out
}

fn normalize_endpoint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let local = LOCAL_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix));
    if !trimmed.starts_with("https://") && !local {
        return None;
    }
    Some(format!("{}/", trimmed.trim_end_matches('/')))
}

/// Base URL per provider: environment beats `provider-endpoints.json` beats the
/// built-in default. Non-loopback plain HTTP is rejected.
pub fn load_provider_endpoints(
    config_dir: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> HashMap<ProviderId, String> {
    let file = std::fs::read_to_string(config_dir.join(PROVIDER_ENDPOINTS_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let mut out = HashMap::new();
    for provider in ProviderId::all() {
        let env_value = provider
            .env_base_url()
            .and_then(env)
            .and_then(|value| normalize_endpoint(&value));
        let file_value = file
            .get(provider.id())
            .or_else(|| file.get(provider.prefix()))
            .and_then(Value::as_str)
            .and_then(normalize_endpoint);
        let url = env_value
            .or(file_value)
            .unwrap_or_else(|| normalize_endpoint(provider.default_base_url()).unwrap_or_default());
        out.insert(*provider, url);
    }
    out
}

/// Explicit cross-provider failover targets: `{"on-nim/a/b": ["on-tkr/c/d"]}`.
/// Invalid entries and self-references are dropped; order is preserved.
pub fn load_failover_map(config_dir: &Path) -> HashMap<String, Vec<String>> {
    let Ok(text) = std::fs::read_to_string(config_dir.join(PROVIDER_FAILOVER_FILE)) else {
        return HashMap::new();
    };
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&text) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for (requested, raw_targets) in root {
        let requested = requested.trim();
        if requested.is_empty() || parse_prefixed(requested).is_none() {
            continue;
        }
        let Value::Array(targets) = raw_targets else {
            continue;
        };
        let mut clean = Vec::new();
        for target in targets {
            let Some(target) = target.as_str().map(str::trim) else {
                continue;
            };
            if target == requested || parse_prefixed(target).is_none() {
                continue;
            }
            if !clean.iter().any(|existing| existing == target) {
                clean.push(target.to_string());
            }
        }
        if !clean.is_empty() {
            out.insert(requested.to_string(), clean);
        }
    }
    out
}

fn valid_upstream_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() || id.len() > 120 {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-' | ':'))
}

fn parse_price(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn zero_pair(obj: &Map<String, Value>, input: &str, output: &str) -> bool {
    parse_price(obj.get(input)) == Some(0.0) && parse_price(obj.get(output)) == Some(0.0)
}

/// Every published price must be zero. A model can have prompt and completion
/// at zero while charging per request or per audio/image unit.
fn pricing_is_zero(pricing: &Map<String, Value>) -> bool {
    let mut seen = false;
    for value in pricing.values() {
        let parsed = match value {
            Value::Number(number) => number.as_f64(),
            Value::String(text) => text.trim().parse::<f64>().ok(),
            _ => None,
        };
        if let Some(price) = parsed {
            seen = true;
            if price != 0.0 {
                return false;
            }
        }
    }
    seen
}

/// Whether the upstream row is free. Suffixes `:free` and `-free` are explicit;
/// published zero prices also count, but only when every price is zero.
pub fn is_free_model(provider: ProviderId, upstream_id: &str, obj: &Map<String, Value>) -> bool {
    if upstream_id.ends_with(":free") || upstream_id.ends_with("-free") {
        return true;
    }
    if let Some(pricing) = obj.get("pricing").and_then(Value::as_object)
        && pricing_is_zero(pricing)
        && (zero_pair(pricing, "prompt", "completion") || zero_pair(pricing, "input", "output"))
    {
        return true;
    }
    if provider == ProviderId::Experiential
        && zero_pair(
            obj,
            "input_cost_per_million_tokens_usd",
            "output_cost_per_million_tokens_usd",
        )
    {
        return true;
    }
    false
}

/// Keep only rows marked free. Provider catalogs are free-tier catalogues by
/// default: paid models are hidden from `/v1/models` and the dashboard.
pub fn retain_free(rows: Vec<Value>) -> Vec<Value> {
    rows.into_iter()
        .filter(|row| row.get("free") == Some(&Value::Bool(true)))
        .collect()
}

/// Normalize one provider's `/models` payload into prefixed OpenAI-style rows.
/// Input may be `{"data": [...]}` or a bare array. Alias IDs with `~` and
/// malformed IDs are skipped, duplicates are removed in order, and upstream
/// `validation` claims are stripped because evidence is local only.
pub fn normalize_catalog(provider: ProviderId, payload: &Value) -> Vec<Value> {
    let rows = payload
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| payload.as_array());
    let Some(rows) = rows else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let Some(obj) = row.as_object() else {
            continue;
        };
        let upstream = obj
            .get("id")
            .or_else(|| obj.get("model_name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if !valid_upstream_id(upstream)
            || upstream.starts_with('~')
            || !seen.insert(upstream.to_string())
        {
            continue;
        }
        let mut normalized = obj.clone();
        normalized.remove("validation");
        let full = prefixed(provider, upstream);
        let display = normalized
            .get("name")
            .or_else(|| normalized.get("display_name"))
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(upstream)
            .to_string();
        let free = is_free_model(provider, upstream, obj);
        normalized.insert("id".into(), json!(full));
        normalized.insert("upstream_id".into(), json!(upstream));
        normalized.insert("slug".into(), json!(full));
        normalized.insert("display_name".into(), json!(display));
        normalized.insert("provider".into(), json!(provider.id()));
        normalized.insert("provider_prefix".into(), json!(provider.prefix()));
        normalized.insert("free".into(), json!(free));
        normalized
            .entry("object".to_string())
            .or_insert_with(|| json!("model"));
        normalized
            .entry("owned_by".to_string())
            .or_insert_with(|| json!(provider.id()));
        out.push(Value::Object(normalized));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_resolve_and_legacy_ids_stay_nim() {
        assert_eq!(
            parse_prefixed("on-nim/moonshotai/kimi-k3.1-pro"),
            Some((ProviderId::Nim, "moonshotai/kimi-k3.1-pro"))
        );
        assert_eq!(
            parse_prefixed("on-opr/nvidia/nemotron-3.5-super-vl:free"),
            Some((ProviderId::OpenRouter, "nvidia/nemotron-3.5-super-vl:free"))
        );
        assert_eq!(
            parse_prefixed("on-tkr/deepseek/deepseek-v4.1-flash-1214-free"),
            Some((
                ProviderId::TokenRouter,
                "deepseek/deepseek-v4.1-flash-1214-free"
            ))
        );
        assert_eq!(
            parse_prefixed("on-exp/gpt-6-luna:free"),
            Some((ProviderId::Experiential, "gpt-6-luna:free"))
        );
        assert_eq!(
            parse_prefixed("on-zen/deepseek-v4-flash"),
            Some((ProviderId::Zen, "deepseek-v4-flash"))
        );
        assert_eq!(parse_prefixed("on-opr/"), None);
        assert_eq!(parse_prefixed("on-unknown/foo"), None);
        assert_eq!(parse_prefixed("moonshotai/kimi-k3.1-pro"), None);
        assert_eq!(
            resolve("moonshotai/kimi-k3.1-pro"),
            (ProviderId::Nim, "moonshotai/kimi-k3.1-pro")
        );
        assert_eq!(
            resolve("on-unknown/foo"),
            (ProviderId::Nim, "on-unknown/foo")
        );
        assert_eq!(prefixed(ProviderId::TokenRouter, "a/b"), "on-tkr/a/b");
        assert_eq!(
            ProviderId::from_id("experiential"),
            Some(ProviderId::Experiential)
        );
        assert_eq!(
            ProviderId::from_token("on-exp"),
            Some(ProviderId::Experiential)
        );
        assert_eq!(ProviderId::from_id("zen"), Some(ProviderId::Zen));
        assert_eq!(ProviderId::from_token("on-zen"), Some(ProviderId::Zen));
        assert_eq!(ProviderId::all().len(), 5);
    }

    #[test]
    fn environment_keys_split_and_merge_without_duplicates() {
        assert_eq!(
            split_env_keys(" k1, k2\nk2 ;k3 "),
            vec!["k1".to_string(), "k2".to_string(), "k3".to_string()]
        );
        assert_eq!(
            merge_keys(
                &["a".to_string(), "b".to_string()],
                &["b".to_string(), "c".to_string()]
            ),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert!(
            ProviderId::OpenRouter
                .env_names()
                .contains(&"ER0S_OPENROUTER_API_KEY")
        );
        assert!(
            ProviderId::TokenRouter
                .env_names()
                .contains(&"TOKENROUTER_API_KEY_SOLISO")
        );
        assert!(
            ProviderId::Experiential
                .env_names()
                .contains(&"EXPERIENTIAL_API_KEY_BARATTO")
        );
    }

    #[test]
    fn endpoints_prefer_env_then_file_and_reject_plain_remote_http() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(PROVIDER_ENDPOINTS_FILE),
            r#"{"openrouter":"http://evil.example/v1","on-tkr":"https://tkr.example/v1/","experiential":"http://127.0.0.1:9/v1"}"#,
        )
        .unwrap();
        let env = |name: &str| {
            (name == "OPENVIDIA_OPENROUTER_BASE_URL").then(|| "https://env.example/v1".into())
        };
        let got = load_provider_endpoints(dir.path(), &env);
        assert_eq!(
            got.get(&ProviderId::OpenRouter).map(String::as_str),
            Some("https://env.example/v1/")
        );
        assert_eq!(
            got.get(&ProviderId::TokenRouter).map(String::as_str),
            Some("https://tkr.example/v1/")
        );
        assert_eq!(
            got.get(&ProviderId::Experiential).map(String::as_str),
            Some("http://127.0.0.1:9/v1/")
        );
        assert_eq!(
            got.get(&ProviderId::Nim).map(String::as_str),
            Some("https://integrate.api.nvidia.com/v1/")
        );
    }

    #[test]
    fn failover_map_keeps_only_valid_explicit_targets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(PROVIDER_FAILOVER_FILE),
            r#"{
              "on-nim/a/b": ["on-tkr/c/d", "on-tkr/c/d", "bad", "on-nim/a/b", 7],
              "unprefixed/a": ["on-opr/a"],
              "on-exp/x": []
            }"#,
        )
        .unwrap();
        let map = load_failover_map(dir.path());
        assert_eq!(map.len(), 1);
        assert_eq!(map.get("on-nim/a/b"), Some(&vec!["on-tkr/c/d".to_string()]));
    }

    #[test]
    fn openrouter_catalog_normalization_prefixes_filters_and_marks_free() {
        let payload = json!({"data": [
            {"id": "~alias/model", "name": "Alias"},
            {"id": "nvidia/nemotron-3.5-super-vl:free", "name": "Nemotron", "context_length": 131072,
             "pricing": {"prompt": "0", "completion": "0"}, "validation": {"status": "passed"}},
            {"id": "google/gemini-helium", "pricing": {"prompt": "0.0001", "completion": "0.0002"}},
            {"id": "nvidia/nemotron-3.5-super-vl:free"},
            {"id": "bad id"}
        ]});
        let rows = normalize_catalog(ProviderId::OpenRouter, &payload);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0]["id"],
            json!("on-opr/nvidia/nemotron-3.5-super-vl:free")
        );
        assert_eq!(
            rows[0]["upstream_id"],
            json!("nvidia/nemotron-3.5-super-vl:free")
        );
        assert_eq!(rows[0]["provider"], json!("openrouter"));
        assert_eq!(rows[0]["provider_prefix"], json!("on-opr"));
        assert_eq!(rows[0]["free"], json!(true));
        assert_eq!(rows[0]["context_length"], json!(131072));
        assert_eq!(rows[0]["slug"], rows[0]["id"]);
        assert!(rows[0].get("validation").is_none());
        assert_eq!(rows[1]["id"], json!("on-opr/google/gemini-helium"));
        assert_eq!(rows[1]["free"], json!(false));
        assert_eq!(rows[1]["display_name"], json!("google/gemini-helium"));
    }

    #[test]
    fn free_rows_require_every_published_price_to_be_zero() {
        let payload = json!({"data": [
            {"id": "nvidia/nemotron-3.5-super-vl:free", "pricing": {"prompt": "0", "completion": "0"}},
            {"id": "nvidia/nemotron-3.5-lightning", "pricing": {"prompt": "0", "completion": "0", "request": "0.1"}},
            {"id": "z-ai/glm-5.3", "pricing": {"prompt": "0", "completion": "0"}},
            {"id": "paid/model", "pricing": {"prompt": "0.0001", "completion": "0.0002"}}
        ]});
        let rows = normalize_catalog(ProviderId::OpenRouter, &payload);
        let free: Vec<&str> = rows
            .iter()
            .filter(|row| row["free"] == json!(true))
            .filter_map(|row| row["upstream_id"].as_str())
            .collect();
        assert_eq!(
            free,
            vec!["nvidia/nemotron-3.5-super-vl:free", "z-ai/glm-5.3"]
        );
        let kept = retain_free(rows);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|row| row["free"] == json!(true)));
    }

    #[test]
    fn tokenrouter_and_experiential_shapes_are_normalized() {
        let tkr = json!({"data": [
            {"id": "deepseek/deepseek-v4.1-flash-1214-free", "object": "model", "owned_by": "custom"},
            {"id": "z-ai/glm-5.3", "model_name": "z-ai/glm-5.3", "object": "model"}
        ]});
        let rows = normalize_catalog(ProviderId::TokenRouter, &tkr);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0]["id"],
            json!("on-tkr/deepseek/deepseek-v4.1-flash-1214-free")
        );
        assert_eq!(rows[0]["free"], json!(true));
        assert_eq!(rows[1]["id"], json!("on-tkr/z-ai/glm-5.3"));
        assert_eq!(rows[1]["free"], json!(false));

        let exp = json!({"data": [
            {"id": "gpt-6-luna:free", "owned_by": "exp", "supports_tools": true},
            {"id": "gpt-6-luna", "owned_by": "exp"}
        ]});
        let rows = normalize_catalog(ProviderId::Experiential, &exp);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], json!("on-exp/gpt-6-luna:free"));
        assert_eq!(rows[0]["free"], json!(true));
        assert_eq!(rows[0]["supports_tools"], json!(true));
        assert_eq!(rows[1]["id"], json!("on-exp/gpt-6-luna"));
        assert_eq!(rows[1]["free"], json!(false));
        assert_eq!(rows[1]["provider"], json!("experiential"));
        assert_eq!(
            normalize_catalog(ProviderId::Experiential, &json!({})).len(),
            0
        );
    }
}

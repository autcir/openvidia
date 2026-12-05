//! The Rust port of `openvidia/model_profiles.py`.
//!
//! `ModelProfile` stays Python in the bridge, so `get_profile` returns the Python `repr` of the
//! dataclass as the bindings' encoder would. The same tables and the same `normalize_payload`
//! rules are also implemented as native Rust types so the port is usable from Rust directly.

#![forbid(unsafe_code)]

use std::sync::{Mutex, OnceLock};

use serde_json::Value;

/// A profile, matching `ModelProfile`'s fields in order.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelProfile {
    pub name: String,
    pub read_timeout: f64,
    pub max_529_retries: i64,
    pub backoff_529_s: f64,
    pub keepalive_interval_s: f64,
    pub supports_thinking: bool,
}

impl ModelProfile {
    fn to_json(&self) -> Value {
        serde_json::json!({
            "name": self.name,
            "read_timeout": self.read_timeout,
            "max_529_retries": self.max_529_retries,
            "backoff_529_s": self.backoff_529_s,
            "keepalive_interval_s": self.keepalive_interval_s,
            "supports_thinking": self.supports_thinking,
        })
    }

    /// Port of `ModelProfile.normalize_payload`.
    pub fn normalize_payload(&self, payload: &Value) -> Value {
        let mut normalized = payload.clone();
        if !normalized.is_object() {
            return normalized;
        }
        let model_str = normalized
            .get("model")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.name)
            .to_lowercase();
        let is_mistral =
            self.name.to_lowercase().contains("mistral") || model_str.contains("mistral");
        if is_mistral {
            if let Some(Value::Array(messages)) = normalized.get("messages").cloned() {
                let has_tool_role = messages.iter().any(|m| {
                    m.get("role")
                        .and_then(|r| r.as_str())
                        .is_some_and(|r| r.trim().to_lowercase() == "tool")
                });
                if has_tool_role {
                    if let Some(obj) = normalized.as_object_mut() {
                        obj.remove("tool_choice");
                    }
                }
            }
        }

        if !self.supports_thinking {
            let ctk = normalized.get("chat_template_kwargs").cloned();
            match ctk {
                Some(Value::Object(ctk_map)) => {
                    let has_enable = ctk_map.contains_key("enable_thinking");
                    let enable_false = ctk_map
                        .get("enable_thinking")
                        .is_some_and(|v| v.as_bool() == Some(false));
                    let empty = ctk_map.is_empty();
                    if let Some(obj) = normalized.as_object_mut() {
                        if enable_false || has_enable || empty {
                            obj.remove("chat_template_kwargs");
                        } else {
                            let mut copy = ctk_map.clone();
                            copy.remove("enable_thinking");
                            if copy.is_empty() {
                                obj.remove("chat_template_kwargs");
                            } else {
                                obj.insert("chat_template_kwargs".to_string(), Value::Object(copy));
                            }
                        }
                    }
                }
                Some(_) => {
                    if let Some(obj) = normalized.as_object_mut() {
                        obj.remove("chat_template_kwargs");
                    }
                }
                None => {}
            }
        }
        normalized
    }
}

fn default_profile() -> ModelProfile {
    ModelProfile {
        name: "default".into(),
        read_timeout: 60.0,
        max_529_retries: 1,
        backoff_529_s: 1.5,
        keepalive_interval_s: 15.0,
        supports_thinking: false,
    }
}

fn profile(name: &str, read: f64, retries: i64, thinking: bool) -> ModelProfile {
    ModelProfile {
        name: name.into(),
        read_timeout: read,
        max_529_retries: retries,
        backoff_529_s: 1.5,
        keepalive_interval_s: 15.0,
        supports_thinking: thinking,
    }
}

struct ProfileTables {
    exact: Vec<(String, ModelProfile)>,
    namespace: Vec<(String, ModelProfile)>,
    /// Raw values from `register_*`, so `get_profile` can return exactly what was registered
    /// (the Python reference stores whatever object the caller passed).
    registered_exact: Vec<(String, Value)>,
    registered_ns: Vec<(String, Value)>,
}

fn builtin_exact() -> Vec<(String, ModelProfile)> {
    vec![
        (
            "nvidia/nemotron-3-ultra-550b-a55b".into(),
            profile("nvidia/nemotron-3-ultra-550b-a55b", 45.0, 1, true),
        ),
        (
            "deepseek-ai/deepseek-v4.1-flash".into(),
            profile("deepseek-ai/deepseek-v4.1-flash", 60.0, 1, true),
        ),
    ]
}

fn builtin_namespace() -> Vec<(String, ModelProfile)> {
    vec![
        ("mistralai/*".into(), profile("mistralai/*", 90.0, 1, false)),
        (
            "moonshotai/*".into(),
            profile("moonshotai/*", 180.0, 1, false),
        ),
        ("minimaxai/*".into(), profile("minimaxai/*", 60.0, 3, false)),
        ("nvidia/*".into(), profile("nvidia/*", 45.0, 1, true)),
        ("google/*".into(), profile("google/*", 60.0, 1, false)),
        (
            "stepfun-ai/*".into(),
            profile("stepfun-ai/*", 60.0, 1, false),
        ),
        ("z-ai/*".into(), profile("z-ai/*", 60.0, 1, false)),
    ]
}

fn wildcard_rules() -> Vec<(&'static str, ModelProfile)> {
    vec![
        ("*kimi*", profile("kimi", 180.0, 1, false)),
        ("*moonshot*", profile("moonshot", 180.0, 1, false)),
        ("*nemotron*", profile("nemotron", 45.0, 1, true)),
        ("*mistral*", profile("mistral", 90.0, 1, false)),
        ("*minimax*", profile("minimax", 60.0, 3, false)),
    ]
}

fn tables() -> &'static Mutex<ProfileTables> {
    static TABLES: OnceLock<Mutex<ProfileTables>> = OnceLock::new();
    TABLES.get_or_init(|| {
        Mutex::new(ProfileTables {
            exact: builtin_exact(),
            namespace: builtin_namespace(),
            registered_exact: Vec::new(),
            registered_ns: Vec::new(),
        })
    })
}

fn fnmatch_case(name: &str, pattern: &str) -> bool {
    glob_match(name.as_bytes(), pattern.as_bytes())
}

fn glob_match(name: &[u8], pat: &[u8]) -> bool {
    let (mut n, mut p) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while n < name.len() {
        if p < pat.len() && (pat[p] == b'?' || pat[p] == name[n]) {
            n += 1;
            p += 1;
        } else if p < pat.len() && pat[p] == b'*' {
            star = Some(p);
            mark = n;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            n = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == b'*' {
        p += 1;
    }
    p == pat.len()
}

/// Resolve a profile by hierarchical matching, mirroring `get_profile`.
pub fn resolve(name: &str) -> ModelProfile {
    let mid = name.trim();
    if mid.is_empty() || mid == "openvidia/openvidia" {
        return default_profile();
    }
    let guard = match tables().lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    if let Some((_, p)) = guard.exact.iter().find(|(k, _)| k == mid) {
        return p.clone();
    }
    if let Some((_, p)) = guard
        .exact
        .iter()
        .find(|(k, _)| k.to_lowercase() == mid.to_lowercase())
    {
        return p.clone();
    }
    let lower = mid.to_lowercase();
    for (pat, p) in &guard.namespace {
        if fnmatch_case(&lower, &pat.to_lowercase()) {
            return p.clone();
        }
    }
    for (pat, p) in wildcard_rules() {
        if fnmatch_case(&lower, &pat.to_lowercase()) {
            return p;
        }
    }
    default_profile()
}

/// Port of `register_exact_profile` (`openvidia/model_profiles.py:221`).
pub fn register_exact_profile(model_id: String, profile: Value) -> Result<(), String> {
    let prof = profile_from_json(&profile, &model_id);
    let mut guard = tables().lock().map_err(|e| format!("RuntimeError: {e}"))?;
    guard.exact.retain(|(k, _)| k != &model_id);
    guard.exact.push((model_id.clone(), prof));
    guard.registered_exact.retain(|(k, _)| k != &model_id);
    guard.registered_exact.push((model_id, profile));
    Ok(())
}

/// Port of `register_namespace_profile` (`openvidia/model_profiles.py:226`).
pub fn register_namespace_profile(pattern: String, profile: Value) -> Result<(), String> {
    let prof = profile_from_json(&profile, &pattern);
    let mut guard = tables().lock().map_err(|e| format!("RuntimeError: {e}"))?;
    guard.namespace.retain(|(k, _)| k != &pattern);
    guard.namespace.push((pattern.clone(), prof));
    guard.registered_ns.retain(|(k, _)| k != &pattern);
    guard.registered_ns.push((pattern, profile));
    Ok(())
}

fn profile_from_json(value: &Value, fallback_name: &str) -> ModelProfile {
    let name = value
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(fallback_name)
        .to_string();
    ModelProfile {
        name,
        read_timeout: value
            .get("read_timeout")
            .and_then(|v| v.as_f64())
            .unwrap_or(60.0),
        max_529_retries: value
            .get("max_529_retries")
            .and_then(|v| v.as_i64())
            .unwrap_or(1),
        backoff_529_s: value
            .get("backoff_529_s")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.5),
        keepalive_interval_s: value
            .get("keepalive_interval_s")
            .and_then(|v| v.as_f64())
            .unwrap_or(15.0),
        supports_thinking: value
            .get("supports_thinking")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

/// Port of `get_profile` (`openvidia/model_profiles.py:231`).
///
/// Returns the Python `repr` of the resolved `ModelProfile`, as the dataclass stays Python.
pub fn get_profile(model_id: Option<String>) -> Result<Value, String> {
    // A profile the caller registered is returned exactly as it was stored, like the Python
    // reference (`EXACT_OVERRIDES[id] = profile`). Built-in and wildcard profiles are
    // `ModelProfile` instances.
    let raw = model_id.as_deref().map(str::trim).unwrap_or("");
    if !raw.is_empty() && raw != "openvidia/openvidia" {
        let lower = raw.to_lowercase();
        let guard = match tables().lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        if let Some((_, v)) = guard.registered_exact.iter().find(|(k, _)| k == raw) {
            return Ok(v.clone());
        }
        if let Some((_, v)) = guard
            .registered_exact
            .iter()
            .find(|(k, _)| k.to_lowercase() == lower)
        {
            return Ok(v.clone());
        }
        for (pat, v) in &guard.registered_ns {
            if fnmatch_case(&lower, &pat.to_lowercase()) {
                return Ok(v.clone());
            }
        }
    }
    let prof = match model_id {
        Some(m) if !m.trim().is_empty() => resolve(&m),
        _ => default_profile(),
    };
    Ok(serde_json::json!({
        "$object": "ModelProfile",
        "attrs": {
            "name": prof.name,
            "read_timeout": prof.read_timeout,
            "max_529_retries": prof.max_529_retries,
            "backoff_529_s": prof.backoff_529_s,
            "keepalive_interval_s": prof.keepalive_interval_s,
            "supports_thinking": prof.supports_thinking,
        }
    }))
}

/// Native struct for Rust callers; returns the JSON form of a resolved profile.
pub fn get_profile_json(model_id: Option<String>) -> Value {
    match model_id {
        Some(m) if !m.trim().is_empty() => resolve(&m).to_json(),
        _ => default_profile().to_json(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_override_wins() {
        let p = resolve("nvidia/nemotron-3-ultra-550b-a55b");
        assert_eq!(p.read_timeout, 45.0);
        assert!(p.supports_thinking);
    }

    #[test]
    fn namespace_and_wildcard_rules() {
        assert_eq!(resolve("moonshotai/anything").read_timeout, 180.0);
        assert_eq!(resolve("strange/kimi-mix").read_timeout, 180.0);
        assert_eq!(resolve("minimaxai/x").max_529_retries, 3);
        assert_eq!(resolve("who/nemotron-x").read_timeout, 45.0);
    }

    #[test]
    fn default_for_empty_and_local_alias() {
        for m in ["", "  ", "openvidia/openvidia"] {
            assert_eq!(resolve(m).name, "default");
        }
    }

    #[test]
    fn case_insensitive_exact_match() {
        assert_eq!(
            resolve("NVIDIA/NEMOTRON-3-ULTRA-550B-A55B").read_timeout,
            45.0
        );
    }

    #[test]
    fn mistral_strips_tool_choice_on_tool_turns() {
        let p = resolve("mistralai/mistral-large");
        let payload = serde_json::json!({
            "messages": [{"role": "tool", "content": "x"}],
            "tool_choice": "auto"
        });
        let out = p.normalize_payload(&payload);
        assert!(out.get("tool_choice").is_none());
    }

    #[test]
    fn non_thinking_model_strips_chat_template_kwargs() {
        let p = resolve("z-ai/glm-5.3-flash");
        let payload = serde_json::json!({"chat_template_kwargs": {"enable_thinking": false}});
        assert!(
            p.normalize_payload(&payload)
                .get("chat_template_kwargs")
                .is_none()
        );
    }

    #[test]
    fn thinking_model_keeps_chat_template_kwargs() {
        let p = resolve("nvidia/nemotron-3-ultra-550b-a55b");
        let payload = serde_json::json!({"chat_template_kwargs": {"enable_thinking": true}});
        assert!(
            p.normalize_payload(&payload)
                .get("chat_template_kwargs")
                .is_some()
        );
    }
}

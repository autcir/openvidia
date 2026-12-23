//! Per-model and per-provider tuning: read timeouts, 529 retry budget, keepalive
//! interval and payload normalization. Port of `openvidia/model_profiles.py`.
//!
//! The tables are the shipped ones. The Python registration hooks have no caller in
//! the application, so the Rust table is static and cannot drift at runtime.

use std::time::Duration;

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct ModelProfile {
    pub name: &'static str,
    pub read_timeout: Duration,
    pub max_529_retries: u32,
    pub backoff_529: Duration,
    pub keepalive_interval: Duration,
    pub supports_thinking: bool,
}

const fn profile(
    name: &'static str,
    read_timeout: u64,
    max_529_retries: u32,
    supports_thinking: bool,
) -> ModelProfile {
    ModelProfile {
        name,
        read_timeout: Duration::from_secs(read_timeout),
        max_529_retries,
        backoff_529: Duration::from_millis(1500),
        keepalive_interval: Duration::from_secs(15),
        supports_thinking,
    }
}

/// `DEFAULT_PROFILE`.
pub const DEFAULT_PROFILE: ModelProfile = profile("default", 60, 1, false);

/// `EXACT_OVERRIDES`.
const EXACT: [(&str, ModelProfile); 2] = [
    // Without streaming the first byte comes when the whole answer is written. On a day of real
    // traffic (23 December 2026) the 45 s of its family cut 52 of 460 requests to this model, while
    // its complete answers took 69 s at p95 and 199 s at p99. 170 s stays below the
    // 180 s our own callers wait, so they read the error instead of leaving first. The fast models
    // keep the 45 s.
    (
        "nvidia/nemotron-3-ultra-550b-a55b",
        profile("nvidia/nemotron-3-ultra-550b-a55b", 170, 1, true),
    ),
    (
        "deepseek-ai/deepseek-v4.1-flash",
        profile("deepseek-ai/deepseek-v4.1-flash", 60, 1, true),
    ),
];

/// `NAMESPACE_PROFILES`, in insertion order; first match wins.
const NAMESPACES: [(&str, ModelProfile); 7] = [
    ("mistralai/*", profile("mistralai/*", 90, 1, false)),
    ("moonshotai/*", profile("moonshotai/*", 180, 1, false)),
    ("minimaxai/*", profile("minimaxai/*", 60, 3, false)),
    ("nvidia/*", profile("nvidia/*", 45, 1, true)),
    ("google/*", profile("google/*", 60, 1, false)),
    ("stepfun-ai/*", profile("stepfun-ai/*", 60, 1, false)),
    ("z-ai/*", profile("z-ai/*", 120, 1, false)),
];

/// `WILDCARD_RULES`, in insertion order.
const WILDCARDS: [(&str, ModelProfile); 5] = [
    ("*kimi*", profile("kimi", 180, 1, false)),
    ("*moonshot*", profile("moonshot", 180, 1, false)),
    ("*nemotron*", profile("nemotron", 45, 1, true)),
    ("*mistral*", profile("mistral", 90, 1, false)),
    ("*minimax*", profile("minimax", 60, 3, false)),
];

/// `fnmatch.fnmatch` for the shapes the tables use: `*` and `?`, case-folded by
/// the caller. Character classes are not used by any shipped profile.
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// `get_profile`: exact override, namespace wildcard, keyword rule, default.
pub fn get(model_id: Option<&str>) -> ModelProfile {
    let Some(mid) = model_id.map(str::trim).filter(|m| !m.is_empty()) else {
        return DEFAULT_PROFILE;
    };
    if mid == "openvidia/openvidia" {
        return DEFAULT_PROFILE;
    }
    if let Some((_, p)) = EXACT.iter().find(|(name, _)| *name == mid) {
        return p.clone();
    }
    let lower = mid.to_lowercase();
    if let Some((_, p)) = EXACT.iter().find(|(name, _)| name.to_lowercase() == lower) {
        return p.clone();
    }
    for (pattern, p) in NAMESPACES {
        if glob(&pattern.to_lowercase(), &lower) {
            return p.clone();
        }
    }
    for (pattern, p) in WILDCARDS {
        if glob(pattern, &lower) {
            return p.clone();
        }
    }
    DEFAULT_PROFILE
}

fn is_mistral(profile_name: &str, model: &str) -> bool {
    profile_name.to_lowercase().contains("mistral") || model.to_lowercase().contains("mistral")
}

/// `ModelProfile.normalize_payload`, in place on an owned object.
///
/// - Mistral: drop `tool_choice` when the history carries a `tool` message, because
///   NVIDIA NIM hangs on that combination.
/// - Models without thinking support: remove `chat_template_kwargs` so a client flag
///   does not turn into a 400.
pub fn normalize_payload(profile: &ModelProfile, payload: &mut Value) {
    let Some(obj) = payload.as_object_mut() else {
        return;
    };
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    if is_mistral(profile.name, &model) {
        let has_tool_role = obj
            .get("messages")
            .and_then(Value::as_array)
            .is_some_and(|messages| {
                messages.iter().any(|m| {
                    m.get("role")
                        .and_then(Value::as_str)
                        .is_some_and(|role| role.trim().to_lowercase() == "tool")
                })
            });
        if has_tool_role {
            obj.remove("tool_choice");
        }
    }

    if !profile.supports_thinking && obj.contains_key("chat_template_kwargs") {
        let remove = match obj.get("chat_template_kwargs") {
            Some(Value::Object(ctk)) => {
                // Python removes the whole object whenever `enable_thinking` is
                // present, whatever its value, or when it is empty.
                ctk.is_empty() || ctk.contains_key("enable_thinking")
            }
            _ => true,
        };
        if remove {
            obj.remove("chat_template_kwargs");
        } else if let Some(Value::Object(ctk)) = obj.get_mut("chat_template_kwargs") {
            ctk.remove("enable_thinking");
            if ctk.is_empty() {
                obj.remove("chat_template_kwargs");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_match_the_python_constant() {
        assert_eq!(DEFAULT_PROFILE.name, "default");
        assert_eq!(DEFAULT_PROFILE.read_timeout, Duration::from_secs(60));
        assert_eq!(DEFAULT_PROFILE.max_529_retries, 1);
        assert_eq!(DEFAULT_PROFILE.backoff_529, Duration::from_millis(1500));
        assert_eq!(DEFAULT_PROFILE.keepalive_interval, Duration::from_secs(15));
    }

    #[test]
    fn glm_gets_a_timeout_that_covers_its_measured_ttft() {
        // A one-token call was measured at 55 s, well past the old 60 s edge.
        assert_eq!(
            get(Some("z-ai/glm-5.3-flash")).read_timeout,
            Duration::from_secs(120)
        );
    }

    #[test]
    fn resolution_order_is_exact_namespace_then_keyword() {
        assert_eq!(
            get(Some("nvidia/nemotron-3-ultra-550b-a55b")).read_timeout,
            Duration::from_secs(170)
        );
        // Only the strong model waits longer: the rest of its family still fails fast.
        for fast in [
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "nvidia/nemotron-3.5-super-vl-120b-a12b",
        ] {
            assert_eq!(get(Some(fast)).read_timeout, Duration::from_secs(45));
        }
        assert!(get(Some("nvidia/nemotron-3-ultra-550b-a55b")).supports_thinking);
        assert_eq!(
            get(Some("mistralai/mistral-large-4-1t-a52b")).read_timeout,
            Duration::from_secs(90)
        );
        assert_eq!(
            get(Some("moonshotai/kimi-k3.1-pro")).read_timeout,
            Duration::from_secs(180)
        );
        assert_eq!(get(Some("minimaxai/minimax-m3.1-flash")).max_529_retries, 3);
        assert_eq!(
            get(Some("vendor/kimi-k2")).read_timeout,
            Duration::from_secs(180)
        );
        assert_eq!(
            get(Some("vendor/nemotron-x")).read_timeout,
            Duration::from_secs(45)
        );
        assert_eq!(get(Some("vendor/kimi-k2")).name, "kimi");
        assert_eq!(get(Some("vendor/unlisted")).name, "default");
        assert_eq!(get(None).name, "default");
        assert_eq!(get(Some("   ")).name, "default");
        assert_eq!(get(Some("openvidia/openvidia")).name, "default");
        // Case-insensitive exact override.
        assert!(get(Some("NVIDIA/NEMOTRON-3-ULTRA-550B-A55B")).supports_thinking);
    }

    fn normalized(model: &str, mut payload: Value) -> Value {
        normalize_payload(&get(Some(model)), &mut payload);
        payload
    }

    #[test]
    fn mistral_drops_tool_choice_only_with_a_tool_message() {
        let with_tool = json!({
            "model": "mistralai/mistral-large-4-1t-a52b",
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "tool_calls": [{"id": "c1"}]},
                {"role": "tool", "tool_call_id": "c1", "content": "ok"}
            ],
            "tools": [{"type": "function", "function": {"name": "f"}}],
            "tool_choice": "none"
        });
        let out = normalized("mistralai/mistral-large-4-1t-a52b", with_tool.clone());
        assert!(out.get("tool_choice").is_none());
        assert_eq!(out["messages"].as_array().map(Vec::len), Some(3));
        assert_eq!(out["tools"].as_array().map(Vec::len), Some(1));
        assert_eq!(with_tool["tool_choice"], json!("none"), "input untouched");

        let no_tool = json!({
            "model": "mistralai/mistral-large-4-1t-a52b",
            "messages": [{"role": "user", "content": "hi"}],
            "tool_choice": "required"
        });
        assert_eq!(
            normalized("mistralai/mistral-large-4-1t-a52b", no_tool)["tool_choice"],
            json!("required")
        );

        let google = json!({
            "model": "google/gemma-2-27b-it",
            "messages": [{"role": "tool", "content": "result"}],
            "tool_choice": "none"
        });
        assert_eq!(
            normalized("google/gemma-2-27b-it", google)["tool_choice"],
            json!("none")
        );
    }

    #[test]
    fn thinking_flags_follow_support() {
        for ctk in [
            json!({"enable_thinking": false}),
            json!({"enable_thinking": true}),
            json!({}),
            json!({"other": 1, "enable_thinking": true}),
            json!("not-an-object"),
        ] {
            let payload = json!({
                "model": "mistralai/mistral-large-4-1t-a52b",
                "chat_template_kwargs": ctk,
                "messages": [{"role": "user", "content": "hi"}]
            });
            let out = normalized("mistralai/mistral-large-4-1t-a52b", payload);
            assert!(out.get("chat_template_kwargs").is_none(), "{out}");
        }

        let kept = json!({
            "model": "nvidia/nemotron-3-ultra-550b-a55b",
            "chat_template_kwargs": {"enable_thinking": false},
            "messages": []
        });
        assert_eq!(
            normalized("nvidia/nemotron-3-ultra-550b-a55b", kept)["chat_template_kwargs"],
            json!({"enable_thinking": false})
        );
    }

    #[test]
    fn non_objects_and_missing_messages_are_left_alone() {
        let mut value = json!("text");
        normalize_payload(&DEFAULT_PROFILE, &mut value);
        assert_eq!(value, json!("text"));

        let payload = json!({"messages": "not-a-list"});
        assert_eq!(normalized("vendor/x", payload.clone()), payload);
        let payload = json!({"messages": [null, 123, "hello"]});
        assert_eq!(normalized("vendor/x", payload.clone()), payload);
        assert_eq!(normalized("vendor/x", json!({})), json!({}));
    }
}

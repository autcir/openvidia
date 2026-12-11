//! `model_options.json`: the thinking / reasoning toggle and the fallback settings.
//! Port of `config.model_options`, `_fill_missing` and `apply_model_options`
//! (`openvidia/config.py:189-264`). The file is read, never rewritten.

use std::path::Path;

use serde_json::{Map, Value, json};

/// `_MODEL_OPTIONS_DEFAULTS` (`config.py:131-182`).
pub fn defaults() -> Value {
    json!({
        "thinking": "auto",
        "thinking_off_payload": {"chat_template_kwargs": {"enable_thinking": false}},
        "thinking_on_payload": {"chat_template_kwargs": {"enable_thinking": true}},
        "reasoning_effort": "auto",
        "effort_payloads": {
            "low": {"chat_template_kwargs": {"enable_thinking": false}, "temperature": 0.7},
            "medium": {"chat_template_kwargs": {"enable_thinking": true}, "temperature": 0.5},
            "high": {"chat_template_kwargs": {"enable_thinking": true}, "temperature": 0.2},
            "max": {"chat_template_kwargs": {"enable_thinking": true}, "temperature": 0.2}
        },
        "fallback": "off",
        "model_classes": {},
        "per_model": {
            "moonshotai/kimi-k3.1-pro": {
                "fallback_to": ["stepfun-ai/step-5-preview"],
                "reasoning_effort": "max"
            },
            "nvidia/nemotron-3-ultra-550b-a55b": {
                "thinking": "off",
                "extra_payload": {
                    "chat_template_kwargs": {"enable_thinking": false},
                    "temperature": 1.0,
                    "top_p": 0.95
                }
            },
            "poolside/laguna-xs-2.1": {
                "thinking": "off",
                "extra_payload": {"chat_template_kwargs": {"enable_thinking": false}}
            }
        }
    })
}

/// `_fill_missing` (`config.py:211-223`): add keys `src` has and `dst` lacks, never overwrite.
pub fn fill_missing(dst: &mut Map<String, Value>, src: &Map<String, Value>) {
    for (k, v) in src {
        match (dst.get_mut(k), v) {
            (Some(Value::Object(d)), Value::Object(s)) => fill_missing(d, s),
            (Some(_), _) => {}
            (None, _) => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

/// `model_options()` (`config.py:193-204`): the saved file with defaults filled in, or the
/// defaults when the file is missing, unreadable or not a JSON object.
pub fn load(dir: &Path) -> Value {
    let defaults = defaults();
    let saved = std::fs::read_to_string(dir.join("model_options.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    match (saved, defaults) {
        (Some(Value::Object(mut saved)), Value::Object(d)) => {
            fill_missing(&mut saved, &d);
            Value::Object(saved)
        }
        (_, d) => d,
    }
}

fn truthy_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn kimi_native_effort(effort: &str) -> Option<&'static str> {
    // Kimi K3.1 exposes only low, high and max. OpenCode and Responses clients
    // also use none, minimal and xhigh, so normalize those at the model boundary.
    match effort {
        "none" | "minimal" | "low" => Some("low"),
        "medium" | "high" => Some("high"),
        "xhigh" | "max" => Some("max"),
        _ => None,
    }
}

fn glm_native_effort(effort: &str) -> Option<&'static str> {
    // GLM-5.3's template has low and high branches; any other value falls back
    // to its maximum. Unknown client values are left untouched.
    match effort {
        "none" | "minimal" | "low" => Some("low"),
        "medium" | "high" => Some("high"),
        "xhigh" | "max" => Some("max"),
        _ => None,
    }
}

fn inkling_native_effort(effort: &str) -> Option<&'static str> {
    // Inkling accepts the full range, including none and numeric values; the
    // named levels are enough for the dashboard and the adapters.
    match effort {
        "none" => Some("none"),
        "minimal" => Some("minimal"),
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}

fn minimax_native_effort(effort: &str) -> Option<&'static str> {
    // MiniMax M3.1 documents low, medium, high, xhigh and max; it has no off
    // level, so none and minimal settle on the cheapest documented one.
    match effort {
        "none" | "minimal" | "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}

fn step_native_effort(effort: &str) -> Option<&'static str> {
    // Step 5 Preview exposes low, medium and high; high is its maximum.
    match effort {
        "none" | "minimal" | "low" => Some("low"),
        "medium" => Some("medium"),
        "high" | "xhigh" | "max" => Some("high"),
        _ => None,
    }
}

/// Models that accept `reasoning_effort` directly instead of the generic
/// chat-template payloads. Returns the level to send for a requested effort.
fn native_effort(model: &str, effort: &str) -> Option<&'static str> {
    match model {
        "moonshotai/kimi-k3.1-pro" => kimi_native_effort(effort),
        "z-ai/glm-5.3-flash" => glm_native_effort(effort),
        "thinkingmachines/inkling-2-small" => inkling_native_effort(effort),
        "minimaxai/minimax-m3.1-flash" => minimax_native_effort(effort),
        "stepfun-ai/step-5-preview" => step_native_effort(effort),
        _ => None,
    }
}

/// Models whose "thinking off" is a native `reasoning_effort` level instead of
/// the chat-template toggle. The generic toggle does nothing for them.
fn native_off_level(model: &str) -> Option<&'static str> {
    match model {
        "thinkingmachines/inkling-2-small" => Some("none"),
        _ => None,
    }
}

/// Shipped per-model defaults for `thinking` and `reasoning_effort`. They follow the
/// model the proxy actually serves, so an alias routed elsewhere gets that model's
/// setting instead of one global switch for every model. A per-model entry wins;
/// the global value applies only to models without a policy.
pub fn policy(model: &str) -> (&'static str, &'static str) {
    let lower = model.to_lowercase();
    if lower == "moonshotai/kimi-k3.1-pro" {
        // Kimi exposes native reasoning levels and nothing else: its default is max.
        return ("auto", "max");
    }
    if lower == "z-ai/glm-5.3-flash" {
        // GLM-5.3 reads reasoning_effort only; enable_thinking is ignored by its
        // template. The upstream first byte is slow either way, but low keeps the
        // generated reasoning short instead of the model's max default.
        return ("auto", "low");
    }
    if lower == "thinkingmachines/inkling-2-small" {
        // Inkling ignores the chat-template flags; only reasoning_effort turns its
        // reasoning off. Off measured 3.4 s total against 15.6 s on the default.
        return ("off", "auto");
    }
    if lower.starts_with("nvidia/") || lower.starts_with("poolside/") {
        // NVIDIA and poolside models accept the chat-template toggle; off is the
        // low-latency default, and hard work can still ask for it per model.
        return ("off", "auto");
    }
    ("auto", "auto")
}

fn policy_value(model: &str, key: &str) -> &'static str {
    let (thinking, effort) = policy(model);
    match key {
        "thinking" => thinking,
        "reasoning_effort" => effort,
        _ => "auto",
    }
}

/// One setting resolved for a model: per-model entry, then the model policy, then
/// the global value. `inherit` is true when no per-model entry exists.
fn resolve(opts: &Value, model: &str, key: &str, default: &str) -> (String, bool) {
    let per = opts.get("per_model").and_then(|m| m.get(model));
    let own = truthy_str(per.and_then(|p| p.get(key))).filter(|v| *v != "auto");
    let from_policy = policy_value(model, key);
    let from_global = truthy_str(opts.get(key)).filter(|v| *v != "auto");
    let value = own
        .or((from_policy != "auto").then_some(from_policy))
        .or(from_global)
        .unwrap_or(default)
        .to_string();
    let inherited = per.and_then(|p| p.get(key)).is_none();
    (value, inherited)
}

/// `apply_model_options` (`config.py:226-264`) with the options already loaded.
/// Never overwrites something the client set. Priority: `per_model.extra_payload`,
/// then the reasoning effort, then the binary thinking toggle.
pub fn apply_with(opts: &Value, payload: &mut Value) {
    let Some(obj) = payload.as_object_mut() else {
        return;
    };
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let per = opts
        .get("per_model")
        .and_then(|m| m.get(&model))
        .cloned()
        .unwrap_or(Value::Null);

    if let Some(Value::Object(extra)) = per.get("extra_payload") {
        fill_missing(obj, extra);
    }

    let (effort, _) = resolve(opts, &model, "reasoning_effort", "auto");
    let client_effort = obj
        .get("reasoning_effort")
        .and_then(Value::as_str)
        .map(str::to_string);
    if effort != "auto"
        && let Some(configured_effort) = native_effort(&model, &effort)
    {
        // These models accept reasoning_effort directly. Generic chat-template and
        // temperature payloads would either be stripped or rejected by NVIDIA.
        let chosen = match client_effort.as_deref() {
            Some(client) => native_effort(&model, client).unwrap_or(client),
            None => configured_effort,
        };
        obj.insert(
            "reasoning_effort".to_string(),
            Value::String(chosen.to_string()),
        );
        return;
    }
    if effort != "auto"
        && let Some(Value::Object(extra)) = opts.get("effort_payloads").and_then(|e| e.get(&effort))
    {
        fill_missing(obj, extra);
        return;
    }

    let (mode, _) = resolve(opts, &model, "thinking", "auto");
    if let Some(level) = native_off_level(&model) {
        // The chat-template toggle is inert on these models: off is the native
        // level, and on leaves the model default alone. A client value wins.
        if mode == "off" {
            obj.entry("reasoning_effort")
                .or_insert_with(|| Value::String(level.to_string()));
        }
        return;
    }
    let key = match mode.as_str() {
        "off" => "thinking_off_payload",
        "on" => "thinking_on_payload",
        _ => return,
    };
    if let Some(Value::Object(extra)) = opts.get(key) {
        fill_missing(obj, extra);
    }
}

/// `apply_model_options(payload)`: loads the file, then applies it.
pub fn apply(dir: &Path, payload: &mut Value) {
    if payload.is_object() {
        apply_with(&load(dir), payload);
    }
}

/// `GET /api/thinking|reasoning-effort|fallback` (`webui.py:253-345`): the value for `model`
/// (per-model first, then the model policy, then the global setting) and whether it is
/// inherited rather than set on that model.
pub fn read_setting(opts: &Value, model: &str, key: &str, default: &str) -> (String, bool) {
    resolve(opts, model, key, default)
}

/// `POST` of the same three settings: `auto_value` removes the per-model entry (the
/// thinking/effort "auto", the fallback "auto"); an empty `model` sets the global value.
/// Saves `model_options.json` (the one file this module writes, on an explicit dashboard action).
pub fn write_setting(
    dir: &Path,
    model: &str,
    key: &str,
    value: &str,
    auto_value: &str,
) -> std::io::Result<()> {
    let mut opts = load(dir);
    if model.is_empty() {
        opts[key] = Value::String(value.to_string());
    } else {
        let mut per = match opts.get("per_model") {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        };
        let mut entry = match per.get(model) {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        };
        if value == auto_value {
            entry.remove(key);
        } else {
            entry.insert(key.to_string(), Value::String(value.to_string()));
        }
        if entry.is_empty() {
            per.remove(model);
        } else {
            per.insert(model.to_string(), Value::Object(entry));
        }
        opts["per_model"] = Value::Object(per);
    }
    let text = serde_json::to_string_pretty(&opts).map_err(std::io::Error::other)?;
    crate::config::ensure_private_dir(dir);
    crate::config::write_private(&dir.join("model_options.json"), &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_with(opts: Option<&str>) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        if let Some(t) = opts {
            std::fs::write(d.path().join("model_options.json"), t).unwrap();
        }
        d
    }

    // tests/test_proxy.py:833 — a per-model setting beats the global one.
    #[test]
    fn per_model_beats_the_global_setting() {
        let d = tmp_with(Some(
            r#"{"thinking": "off", "per_model": {"vendor/keeps-thinking": {"thinking": "on"}}}"#,
        ));
        let mut p = json!({"model": "vendor/keeps-thinking", "messages": []});
        apply(d.path(), &mut p);
        assert_eq!(p["chat_template_kwargs"]["enable_thinking"], json!(true));
        let mut q = json!({"model": "vendor/other", "messages": []});
        apply(d.path(), &mut q);
        assert_eq!(q["chat_template_kwargs"]["enable_thinking"], json!(false));
    }

    // config.py:238-252 — the client's own value always wins, at every nesting level.
    #[test]
    fn client_values_are_never_overwritten() {
        let d = tmp_with(Some(r#"{"thinking": "off"}"#));
        let mut p = json!({
            "model": "m/x",
            "chat_template_kwargs": {"enable_thinking": true}
        });
        apply(d.path(), &mut p);
        assert_eq!(p["chat_template_kwargs"]["enable_thinking"], json!(true));
    }

    // config.py:246-252 — an effort other than "auto" wins over the thinking toggle.
    #[test]
    fn effort_beats_the_binary_toggle() {
        for effort in ["high", "max"] {
            let d = tmp_with(Some(&format!(
                r#"{{"thinking": "off", "reasoning_effort": "{effort}"}}"#
            )));
            let mut p = json!({"model": "m/x"});
            apply(d.path(), &mut p);
            assert_eq!(p["chat_template_kwargs"]["enable_thinking"], json!(true));
            assert_eq!(p["temperature"], json!(0.2));
        }
    }

    #[test]
    fn kimi_uses_native_effort_and_defaults_to_max() {
        let d = tmp_with(Some(r#"{"thinking": "off"}"#));
        let mut p = json!({"model": "moonshotai/kimi-k3.1-pro"});
        apply(d.path(), &mut p);
        assert_eq!(p["reasoning_effort"], json!("max"));
        assert!(p.get("chat_template_kwargs").is_none());
        assert!(p.get("temperature").is_none());

        for (client, native) in [
            ("none", "low"),
            ("minimal", "low"),
            ("low", "low"),
            ("medium", "high"),
            ("high", "high"),
            ("xhigh", "max"),
            ("max", "max"),
        ] {
            let mut explicit = json!({
                "model": "moonshotai/kimi-k3.1-pro",
                "reasoning_effort": client
            });
            apply(d.path(), &mut explicit);
            assert_eq!(explicit["reasoning_effort"], json!(native));
        }

        for (selected, native) in [
            ("low", "low"),
            ("medium", "high"),
            ("high", "high"),
            ("max", "max"),
        ] {
            write_setting(
                d.path(),
                "moonshotai/kimi-k3.1-pro",
                "reasoning_effort",
                selected,
                "auto",
            )
            .unwrap();
            let mut p = json!({"model": "moonshotai/kimi-k3.1-pro"});
            apply(d.path(), &mut p);
            assert_eq!(p["reasoning_effort"], json!(native));
        }
    }

    #[test]
    fn policy_defaults_follow_the_served_model() {
        assert_eq!(policy("moonshotai/kimi-k3.1-pro"), ("auto", "max"));
        assert_eq!(
            policy("nvidia/nemotron-3.5-lightning-30b-a3b"),
            ("off", "auto")
        );
        assert_eq!(policy("poolside/laguna-xs-2.1"), ("off", "auto"));
        assert_eq!(policy("vendor/unknown"), ("auto", "auto"));

        // The model beats the global switch: an alias routed to a Nemotron model
        // stays fast even when the global toggle says "on".
        let mut opts = defaults();
        opts["thinking"] = json!("on");
        let mut p = json!({"model": "nvidia/nemotron-3.5-lightning-30b-a3b"});
        apply_with(&opts, &mut p);
        assert_eq!(p["chat_template_kwargs"]["enable_thinking"], json!(false));

        // A per-model choice still wins over the policy.
        let mut opts = defaults();
        opts["per_model"]["nvidia/nemotron-3.5-lightning-30b-a3b"]["thinking"] = json!("on");
        let mut p = json!({"model": "nvidia/nemotron-3.5-lightning-30b-a3b"});
        apply_with(&opts, &mut p);
        assert_eq!(p["chat_template_kwargs"]["enable_thinking"], json!(true));
    }

    #[test]
    fn kimi_policy_never_inherits_the_generic_off_payload() {
        // The global "off" payload is allowed to carry reasoning_effort: none, which
        // Kimi does not accept (low/high/max only). The native policy must win.
        let opts = json!({
            "thinking": "off",
            "thinking_off_payload": {"reasoning_effort": "none",
                "chat_template_kwargs": {"enable_thinking": false}},
            "per_model": {}
        });
        let mut p = json!({"model": "moonshotai/kimi-k3.1-pro"});
        apply_with(&opts, &mut p);
        assert_eq!(p["reasoning_effort"], json!("max"));
        assert!(p.get("chat_template_kwargs").is_none());

        // read_setting agrees with the request path.
        assert_eq!(
            read_setting(
                &opts,
                "moonshotai/kimi-k3.1-pro",
                "reasoning_effort",
                "auto"
            ),
            ("max".to_string(), true)
        );
        assert_eq!(
            read_setting(
                &opts,
                "nvidia/nemotron-3.5-lightning-30b-a3b",
                "thinking",
                "auto"
            ),
            ("off".to_string(), true)
        );
    }

    #[test]
    fn glm_policy_sends_low_effort_without_the_thinking_toggle() {
        assert_eq!(policy("z-ai/glm-5.3-flash"), ("auto", "low"));

        let opts = defaults();
        let mut p = json!({"model": "z-ai/glm-5.3-flash"});
        apply_with(&opts, &mut p);
        assert_eq!(p["reasoning_effort"], json!("low"));
        assert!(p.get("chat_template_kwargs").is_none());

        // A client value always wins, even when it is not the policy value.
        let mut q = json!({"model": "z-ai/glm-5.3-flash", "reasoning_effort": "high"});
        apply_with(&opts, &mut q);
        assert_eq!(q["reasoning_effort"], json!("high"));
        assert!(q.get("chat_template_kwargs").is_none());

        // The dashboard shows the resolved value for the active model.
        assert_eq!(
            read_setting(&opts, "z-ai/glm-5.3-flash", "reasoning_effort", "auto"),
            ("low".to_string(), true)
        );
    }

    #[test]
    fn inkling_turns_reasoning_off_with_its_native_level() {
        assert_eq!(policy("thinkingmachines/inkling-2-small"), ("off", "auto"));

        // The shipped defaults carry no global toggle: the policy alone is enough.
        let opts = defaults();
        let mut p = json!({"model": "thinkingmachines/inkling-2-small"});
        apply_with(&opts, &mut p);
        assert_eq!(p["reasoning_effort"], json!("none"));
        assert!(p.get("chat_template_kwargs").is_none());

        // A global "off" asks for the same thing and still sends no inert toggle.
        let mut off = defaults();
        off["thinking"] = json!("off");
        let mut q = json!({"model": "thinkingmachines/inkling-2-small"});
        apply_with(&off, &mut q);
        assert_eq!(q["reasoning_effort"], json!("none"));
        assert!(q.get("chat_template_kwargs").is_none());

        // A client value always wins.
        let mut r = json!({"model": "thinkingmachines/inkling-2-small",
            "reasoning_effort": "high"});
        apply_with(&opts, &mut r);
        assert_eq!(r["reasoning_effort"], json!("high"));
        assert!(r.get("chat_template_kwargs").is_none());

        // Thinking on restores the model default: no effort and no toggle.
        let mut on = defaults();
        on["per_model"]["thinkingmachines/inkling-2-small"] = json!({"thinking": "on"});
        let mut s = json!({"model": "thinkingmachines/inkling-2-small"});
        apply_with(&on, &mut s);
        assert!(s.get("reasoning_effort").is_none());
        assert!(s.get("chat_template_kwargs").is_none());

        // A per-model effort raises it through the native levels.
        let mut raised = defaults();
        raised["per_model"]["thinkingmachines/inkling-2-small"] =
            json!({"reasoning_effort": "medium"});
        let mut t = json!({"model": "thinkingmachines/inkling-2-small"});
        apply_with(&raised, &mut t);
        assert_eq!(t["reasoning_effort"], json!("medium"));
    }

    #[test]
    fn workhorse_models_get_native_effort_only_when_configured() {
        // MiniMax and Step are already fast on their defaults: nothing is sent.
        let opts = defaults();
        for model in ["minimaxai/minimax-m3.1-flash", "stepfun-ai/step-5-preview"] {
            let mut p = json!({"model": model});
            apply_with(&opts, &mut p);
            assert_eq!(p, json!({"model": model}));
        }

        // An effort entry reaches each model in the levels it documents.
        let mut opts = defaults();
        opts["per_model"]["stepfun-ai/step-5-preview"] = json!({"reasoning_effort": "max"});
        let mut p = json!({"model": "stepfun-ai/step-5-preview"});
        apply_with(&opts, &mut p);
        assert_eq!(p["reasoning_effort"], json!("high"));

        opts["per_model"]["minimaxai/minimax-m3.1-flash"] = json!({"reasoning_effort": "none"});
        let mut q = json!({"model": "minimaxai/minimax-m3.1-flash"});
        apply_with(&opts, &mut q);
        assert_eq!(q["reasoning_effort"], json!("low"));
    }

    // config.py:256-257 — "auto" sends nothing for a model without a policy.
    #[test]
    fn auto_sends_nothing() {
        let d = tmp_with(None);
        let mut p = json!({"model": "m/x"});
        apply(d.path(), &mut p);
        assert_eq!(p, json!({"model": "m/x"}));
    }

    // config.py:239-244 — shipped per-model extra payload for Nemotron Ultra.
    #[test]
    fn shipped_per_model_extra_payload_applies() {
        let d = tmp_with(None);
        let mut p = json!({"model": "nvidia/nemotron-3-ultra-550b-a55b"});
        apply(d.path(), &mut p);
        assert_eq!(p["temperature"], json!(1.0));
        assert_eq!(p["top_p"], json!(0.95));
        assert_eq!(p["chat_template_kwargs"]["enable_thinking"], json!(false));
    }

    // config.py:202-204 — a corrupt file falls back to the defaults.
    #[test]
    fn corrupt_file_falls_back_to_defaults() {
        let d = tmp_with(Some("{not json"));
        assert_eq!(load(d.path()), defaults());
    }

    // webui.py:271-293 — a per-model thinking switch is written and read back as not inherited.
    #[test]
    fn thinking_switch_round_trips() {
        let d = tmp_with(None);
        write_setting(d.path(), "a/b", "thinking", "off", "auto").unwrap();
        let o = load(d.path());
        assert_eq!(
            read_setting(&o, "a/b", "thinking", "auto"),
            ("off".into(), false)
        );
        assert_eq!(
            read_setting(&o, "c/d", "thinking", "auto"),
            ("auto".into(), true)
        );
        // "auto" removes the per-model entry again.
        write_setting(d.path(), "a/b", "thinking", "auto", "auto").unwrap();
        let o = load(d.path());
        assert_eq!(
            read_setting(&o, "a/b", "thinking", "auto"),
            ("auto".into(), true)
        );
        // No model: the global value.
        write_setting(d.path(), "", "thinking", "on", "auto").unwrap();
        assert_eq!(load(d.path())["thinking"], json!("on"));
    }
}

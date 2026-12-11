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

    let effort = truthy_str(per.get("reasoning_effort"))
        .or_else(|| truthy_str(opts.get("reasoning_effort")))
        .unwrap_or("auto");
    if effort != "auto"
        && model == "moonshotai/kimi-k3.1-pro"
        && let Some(configured_effort) = kimi_native_effort(effort)
    {
        // Kimi K3.1 accepts reasoning_effort directly. Generic chat-template and
        // temperature payloads would either be stripped or rejected by NVIDIA.
        let client_effort = obj
            .get("reasoning_effort")
            .and_then(Value::as_str)
            .map(str::to_string);
        let native_effort = match client_effort.as_deref() {
            Some(client) => kimi_native_effort(client).unwrap_or(client),
            None => configured_effort,
        };
        obj.insert(
            "reasoning_effort".to_string(),
            Value::String(native_effort.to_string()),
        );
        return;
    }
    if effort != "auto"
        && let Some(Value::Object(extra)) = opts.get("effort_payloads").and_then(|e| e.get(effort))
    {
        fill_missing(obj, extra);
        return;
    }

    let mode = truthy_str(per.get("thinking"))
        .or_else(|| truthy_str(opts.get("thinking")))
        .unwrap_or("auto");
    let key = match mode {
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
/// (per-model first) and whether it is inherited from the global setting.
pub fn read_setting(opts: &Value, model: &str, key: &str, default: &str) -> (String, bool) {
    let per = opts.get("per_model").and_then(|m| m.get(model));
    let own = truthy_str(per.and_then(|p| p.get(key)));
    let value = own
        .or_else(|| truthy_str(opts.get(key)))
        .unwrap_or(default)
        .to_string();
    let inherited = per.and_then(|p| p.get(key)).is_none();
    (value, inherited)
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

    // config.py:256-257 — "auto" sends nothing.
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

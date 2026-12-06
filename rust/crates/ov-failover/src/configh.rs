//! The small slice of `openvidia/config.py` that `failover.py` imports.
//!
//! Duplicated here instead of depending on the `ov-config` crate: each generated crate
//! exports a `PyInit__native` symbol, and a cdylib linking another cdylib's rlib fails on
//! the duplicate module symbol. The functions are small and behave exactly like their
//! `ov-config` counterparts; `ov-config` owns the full surface.

#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;

use serde_json::Value;

fn env(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

fn home() -> PathBuf {
    if let Some(h) = env("HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    PathBuf::from(".")
}

fn resolve_config_dir() -> PathBuf {
    if cfg!(windows) {
        env("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(home)
            .join("openvidia")
    } else if cfg!(target_os = "macos") {
        home()
            .join("Library")
            .join("Application Support")
            .join("openvidia")
    } else {
        match env("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
            Some(xdg) => PathBuf::from(xdg).join("openvidia"),
            None => home().join(".config").join("openvidia"),
        }
    }
}

/// `data_dir()` as a path; returns the `$repr`-free path for internal use.
pub fn data_dir() -> Result<Value, String> {
    let dir = if cfg!(windows) {
        env("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join("AppData/Local"))
            .join("openvidia")
    } else if cfg!(target_os = "macos") {
        home()
            .join("Library")
            .join("Application Support")
            .join("openvidia")
    } else {
        let base = match env("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
            Some(xdg) => PathBuf::from(xdg),
            None => home().join(".local").join("share"),
        };
        base.join("openvidia")
    };
    Ok(Value::String(dir.to_string_lossy().into_owned()))
}

fn default_model_options() -> Value {
    serde_json::json!({
        "thinking": "auto",
        "thinking_off_payload": {"chat_template_kwargs": {"enable_thinking": false}},
        "thinking_on_payload": {"chat_template_kwargs": {"enable_thinking": true}},
        "reasoning_effort": "auto",
        "effort_payloads": {
            "low": {"chat_template_kwargs": {"enable_thinking": false}, "temperature": 0.7},
            "medium": {"chat_template_kwargs": {"enable_thinking": true}, "temperature": 0.5},
            "high": {"chat_template_kwargs": {"enable_thinking": true}, "temperature": 0.2}
        },
        "fallback": "off",
        "model_classes": {},
        "per_model": {
            "moonshotai/kimi-k3.1-pro": {"fallback_to": ["z-ai/glm-5.3-flash"]},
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

fn fill_missing(dst: &mut Value, src: &Value) {
    if let (Value::Object(dst_map), Value::Object(src_map)) = (dst, src) {
        for (k, v) in src_map {
            if let Some(child) = dst_map.get_mut(k) {
                if child.is_object() && v.is_object() {
                    fill_missing(child, v);
                }
            } else {
                dst_map.insert(k.clone(), v.clone());
            }
        }
    }
}

pub fn model_options() -> Result<Value, String> {
    let opts = default_model_options();
    let p = resolve_config_dir().join("model_options.json");
    if p.exists() {
        if let Ok(text) = fs::read_to_string(&p) {
            if let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) {
                let mut saved_value = Value::Object(saved);
                fill_missing(&mut saved_value, &opts);
                return Ok(saved_value);
            }
        }
    }
    Ok(opts)
}

/// `^[A-Za-z0-9][A-Za-z0-9._/-]{0,127}$` anchored at both ends.
pub fn is_valid_model_id(s: &str) -> Result<bool, String> {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return Ok(false),
    }
    let mut count = 0usize;
    for c in chars {
        if !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-')) {
            return Ok(false);
        }
        count += 1;
        if count > 127 {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn load_saved_presets() -> Result<Vec<Value>, String> {
    let p = resolve_config_dir().join("presets.json");
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(_) => return Ok(Vec::new()),
    };
    let data: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Ok(Vec::new()),
    };
    let Value::Array(items) = data else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter(|v| match v {
            Value::String(s) => is_valid_model_id(s).unwrap_or(false),
            _ => false,
        })
        .collect())
}

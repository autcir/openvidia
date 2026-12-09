use std::path::Path;

use serde_json::Value;

use crate::atomic_write;
use crate::error::ConfigError;

pub fn default_model_options() -> Value {
    serde_json::json!({
        "thinking": "auto",
        "thinking_off_payload": {
            "chat_template_kwargs": {"enable_thinking": false}
        },
        "thinking_on_payload": {
            "chat_template_kwargs": {"enable_thinking": true}
        },
        "reasoning_effort": "auto",
        "effort_payloads": {
            "low": {
                "chat_template_kwargs": {"enable_thinking": false},
                "temperature": 0.7
            },
            "medium": {
                "chat_template_kwargs": {"enable_thinking": true},
                "temperature": 0.5
            },
            "high": {
                "chat_template_kwargs": {"enable_thinking": true},
                "temperature": 0.2
            }
        },
        "fallback": "off",
        "model_classes": {},
        "per_model": {
            "moonshotai/kimi-k3.1-pro": {
                "fallback_to": ["z-ai/glm-5.3-flash"]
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
                "extra_payload": {
                    "chat_template_kwargs": {"enable_thinking": false}
                }
            }
        }
    })
}

pub fn load_model_options(config_dir: &Path) -> Result<Value, ConfigError> {
    let path = config_dir.join("model_options.json");
    let defaults = default_model_options();

    if !path.is_file() {
        return Ok(defaults);
    }

    let text = std::fs::read_to_string(&path).map_err(|source| ConfigError::io(&path, source))?;
    let saved: Value =
        serde_json::from_str(&text).map_err(|source| ConfigError::parse(&path, source))?;

    if !saved.is_object() {
        return Ok(defaults);
    }

    let mut result = saved;
    fill_missing(&mut result, &defaults);
    Ok(result)
}

pub fn save_model_options(config_dir: &Path, options: &Value) -> Result<(), ConfigError> {
    let path = config_dir.join("model_options.json");
    let serialized = serde_json::to_string_pretty(options)
        .map_err(|source| ConfigError::Serialize { source })?;

    atomic_write::atomic_write(&path, &serialized, 0o600)
}

pub fn apply_model_options(config_dir: &Path, payload: Value) -> Result<Value, ConfigError> {
    if !payload.is_object() {
        return Ok(payload);
    }

    let options = load_model_options(config_dir)?;
    let mut payload = payload;
    let model = payload
        .get("model")
        .map(value_to_string)
        .unwrap_or_default();

    let per_model = options
        .get("per_model")
        .and_then(Value::as_object)
        .and_then(|models| models.get(&model))
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));

    if let Some(extra) = per_model
        .get("extra_payload")
        .filter(|value| value.is_object())
    {
        fill_missing(&mut payload, extra);
    }

    let effort = per_model
        .get("reasoning_effort")
        .filter(|value| truthy(value))
        .map(value_to_string)
        .or_else(|| {
            options
                .get("reasoning_effort")
                .filter(|value| truthy(value))
                .map(value_to_string)
        })
        .unwrap_or_else(|| "auto".to_string());

    if effort != "auto" {
        if let Some(extra) = options
            .get("effort_payloads")
            .and_then(Value::as_object)
            .and_then(|payloads| payloads.get(&effort))
            .filter(|value| value.is_object())
        {
            fill_missing(&mut payload, extra);
            return Ok(payload);
        }
    }

    let thinking = per_model
        .get("thinking")
        .filter(|value| truthy(value))
        .map(value_to_string)
        .or_else(|| {
            options
                .get("thinking")
                .filter(|value| truthy(value))
                .map(value_to_string)
        })
        .unwrap_or_else(|| "auto".to_string());

    let thinking_payload = match thinking.as_str() {
        "off" => options.get("thinking_off_payload"),
        "on" => options.get("thinking_on_payload"),
        _ => None,
    };

    if let Some(extra) = thinking_payload.filter(|value| value.is_object()) {
        fill_missing(&mut payload, extra);
    }

    Ok(payload)
}

pub fn fill_missing(destination: &mut Value, source: &Value) {
    if let (Value::Object(destination_map), Value::Object(source_map)) = (destination, source) {
        for (key, value) in source_map {
            match destination_map.get_mut(key) {
                Some(child) if child.is_object() && value.is_object() => {
                    fill_missing(child, value);
                }
                Some(_) => {}
                None => {
                    destination_map.insert(key.clone(), value.clone());
                }
            }
        }
    }
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => true,
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_missing_never_overwrites_existing_values() {
        let mut destination = serde_json::json!({"a": 1, "nested": {"x": 1}});
        let source = serde_json::json!({"a": 2, "b": 3, "nested": {"x": 2, "y": 4}});

        fill_missing(&mut destination, &source);

        assert_eq!(
            destination,
            serde_json::json!({"a": 1, "b": 3, "nested": {"x": 1, "y": 4}})
        );
    }

    #[test]
    fn model_options_fill_defaults() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("model_options.json");
        std::fs::write(&path, r#"{"thinking": "off"}"#).unwrap();

        let options = load_model_options(temp.path()).unwrap();
        assert_eq!(options["thinking"], "off");
        assert!(options.get("reasoning_effort").is_some());
    }

    #[test]
    fn thinking_off_adds_payload() {
        let temp = tempfile::tempdir().unwrap();
        let options = serde_json::json!({
            "thinking": "off",
            "thinking_off_payload": {
                "chat_template_kwargs": {"enable_thinking": false}
            }
        });
        save_model_options(temp.path(), &options).unwrap();

        let payload =
            apply_model_options(temp.path(), serde_json::json!({"model": "test-model"})).unwrap();

        assert_eq!(
            payload["chat_template_kwargs"]["enable_thinking"],
            serde_json::json!(false)
        );
    }
}

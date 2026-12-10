//! Port of the request side of `mapGeminiToOpenAI`: an Antigravity
//! "Cloud Code" generation request (Gemini-style JSON) -> an OpenAI
//! chat/completions request body.
//!
//! Stateful native-tool renaming, reasoning replay and subagent routing are
//! not part of this module.

use std::collections::HashMap;

use serde_json::{Value, json};

/// `{"project":..,"model":..,"request":{..}}` -> (model, inner request).
/// Returns `None` when the envelope shape is wrong.
pub fn unwrap_envelope(envelope: &Value) -> Option<(String, &Value)> {
    let obj = envelope.as_object()?;
    let model = obj.get("model").and_then(Value::as_str)?;
    let request = obj.get("request")?;
    if !request.is_object() {
        return None;
    }
    Some((model.to_string(), request))
}

fn thought_dropped(part: &Value) -> bool {
    part.get("thought").and_then(Value::as_bool) == Some(true)
}

fn image_part_for(inline_data: &Value) -> Result<Value, String> {
    let mime = inline_data
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !mime.to_ascii_lowercase().starts_with("image/") {
        return Err(format!("unsupported inline data type: {mime}"));
    }
    let data = inline_data
        .get("data")
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(json!({"type": "image_url", "image_url": {"url": format!("data:{mime};base64,{data}")}}))
}

fn user_content_parts(parts: &[&Value]) -> Result<Value, String> {
    let mut content: Vec<Value> = Vec::new();
    for part in parts {
        if thought_dropped(part) {
            continue;
        }
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            content.push(json!({"type": "text", "text": text}));
        } else if let Some(inline_data) = part.get("inlineData") {
            content.push(image_part_for(inline_data)?);
        } else {
            return Err("unsupported part type".to_string());
        }
    }
    if content.iter().any(|p| p["type"] == "image_url") {
        Ok(Value::Array(content))
    } else {
        let text: String = content
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect();
        Ok(Value::String(text))
    }
}

/// Gemini request body -> OpenAI chat body for `model`.
/// `Err(message)` for input we refuse (for example an unsupported part type).
pub fn gemini_to_openai(body: &Value, model: &str, stream: bool) -> Result<Value, String> {
    let mut messages: Vec<Value> = Vec::new();
    let mut history: HashMap<String, Vec<String>> = HashMap::new();
    let mut next_call = 0u32;

    if let Some(sys) = body.get("systemInstruction")
        && let Some(parts) = sys.get("parts").and_then(Value::as_array)
    {
        let mut text = String::new();
        for part in parts {
            if thought_dropped(part) {
                continue;
            }
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                text.push_str(t);
            } else {
                return Err("unsupported system instruction part type".to_string());
            }
        }
        if !text.is_empty() {
            messages.push(json!({"role": "system", "content": text}));
        }
    }

    let empty = Vec::new();
    let contents = body
        .get("contents")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    for item in contents {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
        let raw_parts = item
            .get("parts")
            .and_then(Value::as_array)
            .unwrap_or(&empty);
        let parts: Vec<&Value> = raw_parts.iter().filter(|p| !thought_dropped(p)).collect();
        let has_function_call = parts.iter().any(|p| p.get("functionCall").is_some());
        let has_function_response = parts.iter().any(|p| p.get("functionResponse").is_some());

        if has_function_call && role == "model" {
            let mut content = String::new();
            let mut tool_calls: Vec<Value> = Vec::new();
            for part in &parts {
                if let Some(fc) = part.get("functionCall") {
                    let name = fc
                        .get("name")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "functionCall is missing a name".to_string())?
                        .to_string();
                    let id = match fc.get("id").and_then(Value::as_str) {
                        Some(id) => id.to_string(),
                        None => {
                            let id = format!("call_{next_call}");
                            next_call += 1;
                            id
                        }
                    };
                    let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                    let arguments = match &args {
                        Value::String(s) => s.clone(),
                        other => serde_json::to_string(other)
                            .map_err(|e| format!("invalid functionCall arguments: {e}"))?,
                    };
                    history.entry(name.clone()).or_default().push(id.clone());
                    tool_calls.push(json!({
                        "id": id,
                        "type": "function",
                        "function": {"name": name, "arguments": arguments},
                    }));
                } else if let Some(t) = part.get("text").and_then(Value::as_str) {
                    content.push_str(t);
                } else {
                    return Err("unsupported model part type".to_string());
                }
            }
            let mut msg = json!({"role": "assistant", "tool_calls": tool_calls});
            if !content.is_empty() {
                msg["content"] = Value::String(content);
            } else {
                msg["content"] = Value::Null;
            }
            messages.push(msg);
        } else if has_function_response {
            let mut trailing: Vec<Value> = Vec::new();
            for part in &parts {
                if let Some(fr) = part.get("functionResponse") {
                    let name = fr
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let id = match fr.get("id").and_then(Value::as_str) {
                        Some(id) => {
                            if let Some(ids) = history.get_mut(&name)
                                && let Some(pos) = ids.iter().position(|x| x == id)
                            {
                                ids.remove(pos);
                            }
                            id.to_string()
                        }
                        None => {
                            let mut id = None;
                            if let Some(ids) = history.get_mut(&name)
                                && !ids.is_empty()
                            {
                                id = Some(ids.remove(0));
                            }
                            id.unwrap_or_else(|| format!("call_{name}"))
                        }
                    };
                    let response = fr.get("response").cloned().unwrap_or_else(|| json!({}));
                    let content = match &response {
                        Value::String(s) => s.clone(),
                        other => serde_json::to_string(other)
                            .map_err(|e| format!("invalid functionResponse: {e}"))?,
                    };
                    messages.push(json!({"role": "tool", "content": content, "tool_call_id": id}));
                } else if part.get("text").is_some() || part.get("inlineData").is_some() {
                    if let Some(p) = part.get("inlineData") {
                        trailing.push(image_part_for(p)?);
                    } else if let Some(t) = part.get("text").and_then(Value::as_str) {
                        trailing.push(json!({"type": "text", "text": t}));
                    }
                } else {
                    return Err("unsupported tool-response part type".to_string());
                }
            }
            if !trailing.is_empty() {
                let content = if trailing.iter().any(|p| p["type"] == "image_url") {
                    Value::Array(trailing)
                } else {
                    Value::String(
                        trailing
                            .iter()
                            .filter_map(|p| p.get("text").and_then(Value::as_str))
                            .collect(),
                    )
                };
                messages.push(json!({"role": "user", "content": content}));
            }
        } else if role == "model" {
            let mut content = String::new();
            for part in &parts {
                if let Some(t) = part.get("text").and_then(Value::as_str) {
                    content.push_str(t);
                } else {
                    return Err("unsupported model part type".to_string());
                }
            }
            let content_value = if content.is_empty() {
                Value::Null
            } else {
                Value::String(content)
            };
            messages.push(json!({"role": "assistant", "content": content_value}));
        } else {
            let content = user_content_parts(&parts)?;
            messages.push(json!({"role": "user", "content": content}));
        }
    }

    let mut payload = json!({"model": model, "messages": messages});

    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let mut mapped = Vec::new();
        for group in tools {
            if let Some(decls) = group.get("functionDeclarations").and_then(Value::as_array) {
                for decl in decls {
                    let name = decl
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if name.is_empty() {
                        return Err("function declaration is missing a name".to_string());
                    }
                    let parameters = decl
                        .get("parametersJsonSchema")
                        .or_else(|| decl.get("parameters"))
                        .map(normalize_schema)
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
                    let description = decl
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    mapped.push(json!({
                        "type": "function",
                        "function": {"name": name, "description": description, "parameters": parameters},
                    }));
                }
            }
        }
        if !mapped.is_empty() {
            payload["tools"] = Value::Array(mapped);
        }
    }

    if let Some(config) = body.get("generationConfig") {
        if let Some(temperature) = config.get("temperature") {
            payload["temperature"] = temperature.clone();
        }
        if let Some(top_p) = config.get("topP") {
            payload["top_p"] = top_p.clone();
        }
        if let Some(max_tokens) = config.get("maxOutputTokens") {
            payload["max_tokens"] = max_tokens.clone();
        }
        if let Some(stop) = config.get("stopSequences") {
            payload["stop"] = stop.clone();
        }
    }

    if stream {
        payload["stream"] = Value::Bool(true);
        payload["stream_options"] = json!({"include_usage": true});
    }

    Ok(payload)
}

/// Keywords whose value must be a number; Gemini's JSON encoding of int64 fields sends them as strings (`"12"`).
const NUMERIC_KEYWORDS: &[&str] = &[
    "minItems",
    "maxItems",
    "minLength",
    "maxLength",
    "minProperties",
    "maxProperties",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
];

/// Gemini schemas use upper-case type names (`OBJECT`, `STRING`) and a few Gemini-only keywords; OpenAI-style
/// providers (Anthropic included) need JSON Schema: lower-case types, no `nullable` or `propertyOrdering`.
/// Names inside a `properties` map are property names, never keywords, and are kept as they are.
pub fn normalize_schema(schema: &Value) -> Value {
    fn walk(value: &Value, names: bool) -> Value {
        match value {
            Value::Object(map) => {
                let mut out = serde_json::Map::new();
                for (key, inner) in map {
                    if !names && (key == "nullable" || key == "propertyOrdering") {
                        continue;
                    }
                    let converted = match (key.as_str(), inner) {
                        (k, Value::String(s)) if !names && NUMERIC_KEYWORDS.contains(&k) => s
                            .parse::<i64>()
                            .map(Value::from)
                            .or_else(|_| {
                                s.parse::<f64>()
                                    .ok()
                                    .and_then(serde_json::Number::from_f64)
                                    .map(Value::Number)
                                    .ok_or(())
                            })
                            .unwrap_or_else(|()| inner.clone()),
                        ("type", Value::String(s)) if !names => {
                            Value::String(s.to_ascii_lowercase())
                        }
                        ("type", Value::Array(items)) if !names => Value::Array(
                            items
                                .iter()
                                .map(|item| match item {
                                    Value::String(s) => Value::String(s.to_ascii_lowercase()),
                                    other => other.clone(),
                                })
                                .collect(),
                        ),
                        ("properties", Value::Object(_)) if !names => walk(inner, true),
                        _ => walk(inner, false),
                    };
                    out.insert(key.clone(), converted);
                }
                Value::Object(out)
            }
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| walk(item, false)).collect())
            }
            other => other.clone(),
        }
    }
    walk(schema, false)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn ok(r: Result<Value, String>) -> Value {
        r.unwrap()
    }

    fn envelope_ok(r: Option<(String, &Value)>) -> (String, Value) {
        let (m, v) = r.unwrap();
        (m, v.clone())
    }

    #[test]
    fn unwrap_envelope_good_and_bad() {
        let good = json!({"project": "p", "model": "m", "request": {"contents": []}});
        let (model, request) = envelope_ok(unwrap_envelope(&good));
        assert_eq!(model, "m");
        assert_eq!(request["contents"], json!([]));

        assert!(unwrap_envelope(&json!({"model": "m"})).is_none());
        assert!(unwrap_envelope(&json!({"model": "m", "request": "nope"})).is_none());
        assert!(unwrap_envelope(&json!({"request": {}})).is_none());
        assert!(unwrap_envelope(&json!("junk")).is_none());
    }

    #[test]
    fn system_plus_user_text() {
        let body = json!({
            "systemInstruction": {"parts": [{"text": "You are helpful."}, {"text": " Be brief."}]},
            "contents": [{"role": "user", "parts": [{"text": "Hello"}]}],
        });
        let out = ok(gemini_to_openai(&body, "gpt-4o", false));
        assert_eq!(
            out["messages"][0],
            json!({"role": "system", "content": "You are helpful. Be brief."})
        );
        assert_eq!(
            out["messages"][1],
            json!({"role": "user", "content": "Hello"})
        );
    }

    #[test]
    fn full_tool_round_trip() {
        let body = json!({
            "contents": [
                {"role": "user", "parts": [{"text": "search for X"}]},
                {"role": "model", "parts": [{"functionCall": {"name": "search", "args": {"query": "test"}}}]},
                {"role": "user", "parts": [{"functionResponse": {"name": "search", "response": {"answer": "42"}}}]},
            ],
        });
        let out = ok(gemini_to_openai(&body, "gpt-4o", false));
        let messages = out["messages"].as_array().cloned().unwrap_or_default();
        let messages = messages.as_slice();
        assert_eq!(
            messages[0],
            json!({"role": "user", "content": "search for X"})
        );
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"], Value::Null);
        assert_eq!(messages[1]["tool_calls"][0]["id"], "call_0");
        assert_eq!(messages[1]["tool_calls"][0]["function"]["name"], "search");
        assert_eq!(
            messages[1]["tool_calls"][0]["function"]["arguments"],
            "{\"query\":\"test\"}"
        );
        assert_eq!(messages[2]["role"], "tool");
        assert_eq!(messages[2]["tool_call_id"], "call_0");
        assert!(messages[2]["content"].as_str().unwrap_or("").contains("42"));
    }

    #[test]
    fn image_part_becomes_data_url() {
        let body = json!({
            "contents": [
                {"role": "user", "parts": [
                    {"text": "what is this?"},
                    {"inlineData": {"mimeType": "image/png", "data": "AAAA"}},
                ]},
            ],
        });
        let out = ok(gemini_to_openai(&body, "gpt-4o", false));
        let content = &out["messages"][0]["content"];
        assert_eq!(content[0], json!({"type": "text", "text": "what is this?"}));
        assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,AAAA");
    }

    #[test]
    fn tools_mapping() {
        let body = json!({
            "contents": [],
            "tools": [{"functionDeclarations": [
                {"name": "search", "description": "search things", "parameters": {"type": "object", "properties": {"q": {"type": "string"}}}},
                {"name": "lookup", "parametersJsonSchema": {"type": "object"}},
            ]}],
        });
        let out = ok(gemini_to_openai(&body, "gpt-4o", false));
        assert_eq!(out["tools"][0]["type"], "function");
        assert_eq!(out["tools"][0]["function"]["name"], "search");
        assert_eq!(
            out["tools"][0]["function"]["parameters"],
            json!({"type": "object", "properties": {"q": {"type": "string"}}})
        );
        assert_eq!(out["tools"][1]["function"]["name"], "lookup");
        assert_eq!(
            out["tools"][1]["function"]["parameters"],
            json!({"type": "object"})
        );
    }

    #[test]
    fn generation_config_mapping() {
        let body = json!({
            "contents": [],
            "generationConfig": {"temperature": 0.5, "topP": 0.9, "maxOutputTokens": 1234, "stopSequences": ["END"]},
        });
        let out = ok(gemini_to_openai(&body, "gpt-4o", false));
        assert_eq!(out["temperature"], json!(0.5));
        assert_eq!(out["top_p"], json!(0.9));
        assert_eq!(out["max_tokens"], json!(1234));
        assert_eq!(out["stop"], json!(["END"]));
    }

    #[test]
    fn stream_flag_and_usage() {
        let body = json!({"contents": []});
        let out = ok(gemini_to_openai(&body, "gpt-4o", true));
        assert_eq!(out["stream"], json!(true));
        assert_eq!(out["stream_options"], json!({"include_usage": true}));
        let off = ok(gemini_to_openai(&body, "gpt-4o", false));
        assert_eq!(off.get("stream"), None);
        assert_eq!(off.get("stream_options"), None);
    }

    #[test]
    fn refused_part_type_and_thought_drop() {
        let body = json!({
            "contents": [{"role": "user", "parts": [{"fileData": {"mimeType": "image/png", "fileUri": "file:///tmp/a.png"}}]}],
        });
        assert!(gemini_to_openai(&body, "gpt-4o", false).is_err());

        let thought = json!({
            "contents": [{"role": "model", "parts": [{"text": "keep"}, {"text": "hidden", "thought": true}]}],
        });
        let out = ok(gemini_to_openai(&thought, "gpt-4o", false));
        assert_eq!(out["messages"][0]["content"], "keep");
    }

    #[test]
    fn normalize_schema_lowercases_types_and_keeps_property_names() {
        let schema = json!({
            "type": "OBJECT",
            "properties": {
                "type": {"type": "STRING", "nullable": true},
                "items": {"type": "ARRAY", "items": {"type": "INTEGER"}},
            },
            "required": ["type"],
            "propertyOrdering": ["type", "items"],
        });
        let out = normalize_schema(&schema);
        assert_eq!(out["type"], "object");
        assert_eq!(out["properties"]["type"]["type"], "string");
        assert!(out["properties"]["type"].get("nullable").is_none());
        assert_eq!(out["properties"]["items"]["type"], "array");
        assert_eq!(out["properties"]["items"]["items"]["type"], "integer");
        assert_eq!(out["required"], json!(["type"]));
        assert!(out.get("propertyOrdering").is_none());
    }

    #[test]
    fn declared_tools_get_normalised_schemas() {
        let body = json!({
            "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
            "tools": [{"functionDeclarations": [
                {"name": "ora", "description": "d", "parameters": {"type": "OBJECT", "properties": {"citta": {"type": "STRING"}}}}
            ]}],
        });
        let out = gemini_to_openai(&body, "m", false).unwrap();
        assert_eq!(out["tools"][0]["function"]["parameters"]["type"], "object");
        assert_eq!(
            out["tools"][0]["function"]["parameters"]["properties"]["citta"]["type"],
            "string"
        );
    }

    #[test]
    fn normalize_schema_turns_string_limits_into_numbers() {
        let schema = json!({
            "type": "OBJECT",
            "properties": {
                "maxItems": {"type": "STRING", "description": "a property named like a keyword"},
                "steps": {"type": "ARRAY", "maxItems": "12", "minItems": "1",
                          "items": {"type": "STRING", "minLength": "2", "maximum": "2.5"}},
            },
        });
        let out = normalize_schema(&schema);
        assert_eq!(out["properties"]["steps"]["maxItems"], json!(12));
        assert_eq!(out["properties"]["steps"]["minItems"], json!(1));
        assert_eq!(out["properties"]["steps"]["items"]["minLength"], json!(2));
        assert_eq!(out["properties"]["steps"]["items"]["maximum"], json!(2.5));
        assert_eq!(out["properties"]["maxItems"]["type"], "string");
    }
}

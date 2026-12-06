//! Port of the request side of `anthropic_shim.py`: Anthropic Messages ->
//! chat/completions messages and tools.
//!
//! Wave 4 change: images are passed on as `image_url` parts when the target
//! model has a "vision: yes" proof; otherwise the old placeholder text is kept.

use serde_json::{Map, Value, json};

pub const IMAGE_PLACEHOLDER: &str = "[image omitted: the model does not support vision]";

fn text_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Anthropic image block -> chat `image_url` part. `None` for shapes we cannot forward.
pub fn image_part(block: &Value) -> Option<Value> {
    let source = block.get("source")?;
    let url = match source.get("type").and_then(Value::as_str) {
        Some("base64") => {
            let media = source.get("media_type").and_then(Value::as_str)?;
            let data = source.get("data").and_then(Value::as_str)?;
            format!("data:{media};base64,{data}")
        }
        Some("url") => source.get("url").and_then(Value::as_str)?.to_string(),
        _ => return None,
    };
    Some(json!({"type": "image_url", "image_url": {"url": url}}))
}

enum Part {
    Text(String),
    Image(Value),
}

fn user_content(parts: Vec<Part>) -> Value {
    if parts.iter().any(|p| matches!(p, Part::Image(_))) {
        let arr: Vec<Value> = parts
            .into_iter()
            .map(|p| match p {
                Part::Text(t) => json!({"type": "text", "text": t}),
                Part::Image(v) => v,
            })
            .collect();
        Value::Array(arr)
    } else {
        let texts: Vec<String> = parts
            .into_iter()
            .filter_map(|p| match p {
                Part::Text(t) => Some(t),
                Part::Image(_) => None,
            })
            .collect();
        Value::String(texts.join("\n"))
    }
}

/// Port of `_anthropic_to_chat_messages`. `new_call_id` supplies ids for tool_use
/// blocks that have none (Python: `call_` + 24 hex chars).
pub fn to_chat_messages(
    body: &Value,
    vision: bool,
    new_call_id: &mut dyn FnMut() -> String,
) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();
    let system = match body.get("system") {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .map(|b| text_of(b.get("text")))
            .collect::<Vec<_>>()
            .join("\n"),
        other => text_of(other),
    };
    if !system.is_empty() {
        messages.push(json!({"role": "system", "content": system}));
    }
    let empty = Vec::new();
    let list = body
        .get("messages")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    for msg in list {
        let role = msg
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .to_string();
        let content = msg
            .get("content")
            .cloned()
            .unwrap_or_else(|| Value::String(String::new()));
        let blocks = match content {
            Value::String(s) => {
                messages.push(json!({"role": role, "content": s}));
                continue;
            }
            Value::Array(b) => b,
            other => {
                messages.push(json!({"role": role, "content": text_of(Some(&other))}));
                continue;
            }
        };
        let mut parts: Vec<Part> = Vec::new();
        let mut tool_calls: Vec<Value> = Vec::new();
        let mut tool_results: Vec<Value> = Vec::new();
        for block in &blocks {
            let btype = block.get("type").and_then(Value::as_str).unwrap_or("text");
            match btype {
                "text" => parts.push(Part::Text(text_of(block.get("text")))),
                "tool_use" => {
                    let id = block
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(&mut *new_call_id);
                    let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                    tool_calls.push(json!({
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": text_of(block.get("name")),
                            "arguments": py_json_dumps(&input),
                        }
                    }));
                }
                "tool_result" => {
                    let content = match block.get("content") {
                        Some(Value::Array(items)) => items
                            .iter()
                            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                            .map(|b| text_of(b.get("text")))
                            .collect::<Vec<_>>()
                            .join("\n"),
                        Some(v @ Value::Object(_)) => py_json_dumps(v),
                        other => text_of(other),
                    };
                    tool_results.push(json!({
                        "role": "tool",
                        "tool_call_id": text_of(block.get("tool_use_id")),
                        "content": content,
                    }));
                }
                "image" => match vision.then(|| image_part(block)).flatten() {
                    Some(part) => parts.push(Part::Image(part)),
                    None => parts.push(Part::Text(IMAGE_PLACEHOLDER.to_string())),
                },
                _ => {}
            }
        }
        match role.as_str() {
            "assistant" => {
                let mut m = Map::new();
                m.insert("role".into(), json!("assistant"));
                if !parts.is_empty() {
                    m.insert("content".into(), user_content(parts));
                }
                if !tool_calls.is_empty() {
                    let no_text = !m.contains_key("content");
                    m.insert("tool_calls".into(), Value::Array(tool_calls));
                    if no_text {
                        m.insert("content".into(), Value::Null);
                    }
                }
                messages.push(Value::Object(m));
            }
            "user" => {
                messages.extend(tool_results);
                if !parts.is_empty() {
                    messages.push(json!({"role": "user", "content": user_content(parts)}));
                }
            }
            _ => {
                if !parts.is_empty() {
                    messages.push(json!({"role": role, "content": user_content(parts)}));
                }
            }
        }
    }
    messages
}

/// `json.dumps(value)` with Python's default separators (`", "`, `": "`).
pub fn py_json_dumps(v: &Value) -> String {
    dumps(v, true)
}

/// `json.dumps(value, ensure_ascii=False)`.
pub fn py_json_dumps_utf8(v: &Value) -> String {
    dumps(v, false)
}

fn dumps(v: &Value, ascii: bool) -> String {
    match v {
        Value::Array(a) => format!(
            "[{}]",
            a.iter()
                .map(|x| dumps(x, ascii))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", escape(k, ascii), dumps(v, ascii)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::String(s) => escape(s, ascii),
        other => other.to_string(),
    }
}

/// A JSON string with `ensure_ascii=True` escaping.
fn escape(s: &str, ascii: bool) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (ascii && (c as u32) > 0x7e) => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Port of `_anthropic_tools_to_chat_tools`: only plain function tools survive.
pub fn to_chat_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter(|t| match t.get("type").and_then(Value::as_str) {
            None | Some("") | Some("custom") => true,
            Some(_) => false,
        })
        .filter_map(|t| {
            let name = t
                .get("name")
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty())?;
            Some(json!({
                "type": "function",
                "function": {
                    "name": name,
                    "description": text_of(t.get("description")),
                    "parameters": t.get("input_schema").cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                }
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(body: Value, vision: bool) -> Vec<Value> {
        let mut n = 0;
        to_chat_messages(&body, vision, &mut || {
            n += 1;
            format!("call_{n}")
        })
    }

    fn image_body() -> Value {
        json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "what is this?"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}}
        ]}]})
    }

    #[test]
    fn image_is_forwarded_only_with_a_vision_proof() {
        let with = conv(image_body(), true);
        assert_eq!(
            with[0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AAAA"
        );
        assert_eq!(with[0]["content"][0]["text"], "what is this?");
        let without = conv(image_body(), false);
        assert_eq!(
            without[0]["content"],
            format!("what is this?\n{IMAGE_PLACEHOLDER}")
        );
    }

    #[test]
    fn unforwardable_image_falls_back_to_the_placeholder() {
        let body = json!({"messages": [{"role": "user", "content": [
            {"type": "image", "source": {"type": "file", "file_id": "f"}}]}]});
        assert_eq!(conv(body, true)[0]["content"], IMAGE_PLACEHOLDER);
    }

    #[test]
    fn system_string_and_blocks() {
        let a = conv(json!({"system": "be brief", "messages": []}), false);
        assert_eq!(a, [json!({"role": "system", "content": "be brief"})]);
        let b = conv(
            json!({"system": [{"type":"text","text":"a"},{"type":"x"},{"type":"text","text":"b"}], "messages": []}),
            false,
        );
        assert_eq!(b[0]["content"], "a\nb");
    }

    #[test]
    fn tool_use_and_tool_result_round_trip() {
        let body = json!({"messages": [
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "t1", "name": "read", "input": {"path": "é.md"}},
                {"type": "tool_use", "name": "ls", "input": {}}]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": [{"type":"text","text":"x"},{"type":"text","text":"y"}]},
                {"type": "text", "text": "go on"}]}]});
        let out = conv(body, false);
        assert_eq!(out[0]["content"], Value::Null);
        assert_eq!(
            out[0]["tool_calls"][0]["function"]["arguments"],
            "{\"path\": \"\\u00e9.md\"}"
        );
        assert_eq!(out[0]["tool_calls"][1]["id"], "call_1");
        assert_eq!(
            out[1],
            json!({"role": "tool", "tool_call_id": "t1", "content": "x\ny"})
        );
        assert_eq!(out[2], json!({"role": "user", "content": "go on"}));
    }

    #[test]
    fn non_function_tools_are_skipped() {
        let tools = vec![
            json!({"name": "f", "description": "d", "input_schema": {"type":"object"}}),
            json!({"type": "bash_20250124", "name": "bash"}),
            json!({"type": "custom", "name": "g"}),
            json!({"description": "no name"}),
        ];
        let out = to_chat_tools(&tools);
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[1]["function"]["parameters"],
            json!({"type":"object","properties":{}})
        );
    }

    #[test]
    fn python_dumps_separators() {
        assert_eq!(
            py_json_dumps(&json!({"a": [1, 2], "b": "x"})),
            r#"{"a": [1, 2], "b": "x"}"#
        );
        assert_eq!(py_json_dumps(&json!("😀")), "\"\\ud83d\\ude00\"");
    }
}

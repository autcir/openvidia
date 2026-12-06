//! Port of `_sanitize_chat_messages` (`responses_shim.py:567`): make every message a
//! valid chat/completions message. Wave 4 change: with `keep_images`, a user message
//! whose content has `image_url` parts keeps its parts array instead of being
//! flattened to text (flattening would silently drop a vision input).

use serde_json::{Value, json};

use crate::messages::py_json_dumps_utf8;

fn flatten(content: &Value) -> String {
    match content {
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p {
                Value::String(s) => Some(s.clone()),
                Value::Object(o) => match o.get("type").and_then(Value::as_str) {
                    Some("text" | "input_text" | "output_text") => Some(match o.get("text") {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Null) | None => String::new(),
                        Some(other) => py_json_dumps_utf8(other),
                    }),
                    _ => Some(py_json_dumps_utf8(p)),
                },
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => py_json_dumps_utf8(content),
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn has_image(content: &Value) -> bool {
    content.as_array().is_some_and(|a| {
        a.iter()
            .any(|p| p.get("type").and_then(Value::as_str) == Some("image_url"))
    })
}

pub fn sanitize_chat_messages(
    messages: &[Value],
    keep_images: bool,
    new_call_id: &mut dyn FnMut() -> String,
) -> Vec<Value> {
    let mut out = Vec::new();
    for m in messages {
        let Some(obj) = m.as_object() else { continue };
        let role = obj.get("role").and_then(Value::as_str).unwrap_or_default();
        if !matches!(role, "system" | "user" | "assistant" | "tool") {
            continue;
        }
        let raw = obj.get("content").cloned().unwrap_or(Value::Null);
        if keep_images && role == "user" && has_image(&raw) {
            out.push(json!({"role": "user", "content": raw}));
            continue;
        }
        let content = flatten(&raw);
        if role == "tool" {
            let id = obj
                .get("tool_call_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(&mut *new_call_id);
            let content = if content.is_empty() {
                " ".to_string()
            } else {
                content
            };
            out.push(json!({"role": "tool", "tool_call_id": id, "content": content}));
            continue;
        }
        let calls = obj
            .get("tool_calls")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty());
        if let (true, Some(calls)) = (role == "assistant", calls) {
            let mut clean = Vec::new();
            for tc in calls.iter().filter(|t| t.is_object()) {
                let f = tc
                    .get("function")
                    .filter(|f| f.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let args = match f.get("arguments") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => py_json_dumps_utf8(other),
                };
                let args = if args.is_empty() {
                    "{}".to_string()
                } else {
                    args
                };
                let id = tc
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(&mut *new_call_id);
                clean.push(json!({
                    "id": id,
                    "type": "function",
                    "function": {"name": f.get("name").cloned().unwrap_or_else(|| json!("")), "arguments": args},
                }));
            }
            if clean.is_empty() {
                out.push(json!({"role": "assistant", "content": if content.is_empty() { " ".to_string() } else { content }}));
            } else {
                out.push(json!({"role": "assistant", "content": content, "tool_calls": clean}));
            }
            continue;
        }
        out.push(json!({"role": role, "content": if content.is_empty() { " ".to_string() } else { content }}));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(v: Value, images: bool) -> Vec<Value> {
        let mut n = 0;
        sanitize_chat_messages(v.as_array().map_or(&[], Vec::as_slice), images, &mut || {
            n += 1;
            format!("call_{n}")
        })
    }

    #[test]
    fn content_is_flattened_and_empty_becomes_a_space() {
        let out = run(
            json!([
                {"role": "user", "content": [{"type": "input_text", "text": "a"}, "b", {"type": "x", "k": 1}]},
                {"role": "user", "content": null},
                {"role": "weird", "content": "dropped"},
                "junk"
            ]),
            false,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["content"], "a\nb\n{\"type\": \"x\", \"k\": 1}");
        assert_eq!(out[1]["content"], " ");
    }

    #[test]
    fn tool_messages_get_an_id_and_non_empty_content() {
        let out = run(json!([{"role": "tool", "content": ""}]), false);
        assert_eq!(
            out[0],
            json!({"role": "tool", "tool_call_id": "call_1", "content": " "})
        );
    }

    #[test]
    fn assistant_tool_calls_are_cleaned_never_null_content() {
        let out = run(
            json!([{"role": "assistant", "content": null, "tool_calls": [
            {"function": {"name": "f", "arguments": {"a": 1}}}, "bad"]}]),
            false,
        );
        assert_eq!(out[0]["content"], "");
        assert_eq!(out[0]["tool_calls"][0]["id"], "call_1");
        assert_eq!(
            out[0]["tool_calls"][0]["function"]["arguments"],
            "{\"a\": 1}"
        );
        let bad = run(
            json!([{"role": "assistant", "content": "", "tool_calls": ["x"]}]),
            false,
        );
        assert_eq!(bad[0], json!({"role": "assistant", "content": " "}));
    }

    #[test]
    fn images_survive_only_when_asked() {
        let msg = json!([{"role": "user", "content": [
            {"type": "text", "text": "q"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA"}}]}]);
        assert!(run(msg.clone(), true)[0]["content"].is_array());
        assert!(run(msg, false)[0]["content"].is_string());
    }
}

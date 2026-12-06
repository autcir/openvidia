//! The Anthropic Messages shim, pure parts: request -> chat payload, chat response ->
//! Messages response, and the chat-SSE -> Messages-SSE translator.

use bytes::Bytes;
use serde_json::{Map, Value, json};

use crate::messages::{py_json_dumps, to_chat_messages, to_chat_tools};
use crate::sanitize::sanitize_chat_messages;

pub type IdGen<'a> = &'a mut dyn FnMut(&str) -> String;

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Port of `_build_chat_payload`; `model` is the already resolved effective model.
pub fn build_chat_payload(body: &Value, model: &str, vision: bool, ids: IdGen<'_>) -> Value {
    let mut call_id = || ids("call_");
    let messages = to_chat_messages(body, vision, &mut call_id);
    let mut payload = Map::new();
    payload.insert("model".into(), json!(model));
    if let Some(tools) = body
        .get("tools")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty())
    {
        payload.insert("tools".into(), Value::Array(to_chat_tools(tools)));
        if let Some(tc) = body.get("tool_choice").filter(|t| truthy(t)) {
            match tc.get("type").and_then(Value::as_str) {
                Some("auto") => {
                    payload.insert("tool_choice".into(), json!("auto"));
                }
                Some("any") => {
                    payload.insert("tool_choice".into(), json!("required"));
                }
                Some("tool") => {
                    let name = tc.get("name").cloned().unwrap_or_else(|| json!(""));
                    payload.insert(
                        "tool_choice".into(),
                        json!({"type": "function", "function": {"name": name}}),
                    );
                }
                _ => {}
            }
        }
    }
    if let Some(mt) = body.get("max_tokens").filter(|v| truthy(v)) {
        payload.insert("max_tokens".into(), mt.clone());
    }
    for k in ["temperature", "top_p", "stream"] {
        if let Some(v) = body.get(k).filter(|v| !v.is_null()) {
            payload.insert(k.into(), v.clone());
        }
    }
    if let Some(stop) = body.get("stop_sequences").filter(|v| truthy(v)) {
        payload.insert("stop".into(), stop.clone());
    }
    let mut sanitize_id = || ids("call_");
    payload.insert(
        "messages".into(),
        Value::Array(sanitize_chat_messages(&messages, vision, &mut sanitize_id)),
    );
    // Python builds `model`, `messages` first; keep that key order for the wire.
    let mut ordered = Map::new();
    ordered.insert(
        "model".into(),
        payload.remove("model").unwrap_or(Value::Null),
    );
    ordered.insert(
        "messages".into(),
        payload.remove("messages").unwrap_or(Value::Null),
    );
    ordered.extend(payload);
    Value::Object(ordered)
}

pub fn stop_reason(finish: &str) -> &'static str {
    match finish {
        "length" => "max_tokens",
        "tool_calls" => "tool_use",
        _ => "end_turn",
    }
}

/// Port of `_chat_to_anthropic_response`.
pub fn chat_to_response(chat: &Value, model: &str, ids: IdGen<'_>) -> Value {
    let choice = chat
        .get("choices")
        .and_then(|c| c.get(0))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let msg = choice.get("message").cloned().unwrap_or_else(|| json!({}));
    let mut blocks: Vec<Value> = Vec::new();
    for tc in msg
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let f = tc.get("function").cloned().unwrap_or_else(|| json!({}));
        let input = f.get("arguments").and_then(Value::as_str).map_or_else(
            || json!({}),
            |s| serde_json::from_str(s).unwrap_or_else(|_| json!({})),
        );
        let id = tc
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| ids("toolu_"));
        blocks.push(json!({"type": "tool_use", "id": id, "name": f.get("name").cloned().unwrap_or_else(|| json!("")), "input": input}));
    }
    if let Some(Value::String(t)) = msg.get("content").filter(|v| truthy(v)) {
        blocks.push(json!({"type": "text", "text": t}));
    }
    let finish = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .unwrap_or("stop");
    let usage = chat.get("usage").cloned().unwrap_or_else(|| json!({}));
    let n = |k: &str| usage.get(k).cloned().unwrap_or_else(|| json!(0));
    json!({
        "id": ids("msg_"),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": blocks,
        "stop_reason": stop_reason(finish),
        "stop_sequence": null,
        "usage": {"input_tokens": n("prompt_tokens"), "output_tokens": n("completion_tokens")},
    })
}

/// One SSE event as the Anthropic protocol frames it.
pub fn sse_event(kind: &str, data: &Value) -> Bytes {
    Bytes::from(format!("event: {kind}\ndata: {}\n\n", py_json_dumps(data)))
}

struct ToolBlock {
    index: i64,
}

/// Chat SSE chunks -> Messages SSE events (`_stream_anthropic`).
pub struct StreamTranslator {
    text_started: bool,
    text_index: i64,
    text_len: usize,
    tools: Vec<(i64, ToolBlock)>, // upstream tool index -> block
    next_index: i64,
    closed: bool,
    stop: &'static str,
    usage_out: i64,
}

impl StreamTranslator {
    pub fn new() -> Self {
        Self {
            text_started: false,
            text_index: 0,
            text_len: 0,
            tools: Vec::new(),
            next_index: 0,
            closed: false,
            stop: "end_turn",
            usage_out: 0,
        }
    }

    pub fn start(model: &str, msg_id: &str) -> Bytes {
        sse_event(
            "message_start",
            &json!({"type": "message_start", "message": {
                "id": msg_id, "type": "message", "role": "assistant", "model": model,
                "content": [], "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 0, "output_tokens": 0}}}),
        )
    }

    fn close_blocks(&self) -> Vec<Bytes> {
        let mut ev = Vec::new();
        if self.text_started {
            ev.push(sse_event(
                "content_block_stop",
                &json!({"type": "content_block_stop", "index": self.text_index}),
            ));
        }
        for (_, t) in &self.tools {
            ev.push(sse_event(
                "content_block_stop",
                &json!({"type": "content_block_stop", "index": t.index}),
            ));
        }
        ev
    }

    /// Feed one parsed `data:` JSON chunk.
    pub fn on_chunk(&mut self, chunk: &Value, ids: IdGen<'_>) -> Vec<Bytes> {
        let mut out = Vec::new();
        if let Some(n) = chunk
            .get("usage")
            .and_then(|u| u.get("completion_tokens"))
            .and_then(Value::as_i64)
            .filter(|n| *n != 0)
        {
            self.usage_out = n;
        }
        let choice = chunk
            .get("choices")
            .and_then(|c| c.get(0))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let delta = choice.get("delta").cloned().unwrap_or_else(|| json!({}));
        if let Some(text) = delta
            .get("content")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
        {
            if !self.text_started {
                self.text_started = true;
                self.text_index = self.next_index;
                self.next_index += 1;
                out.push(sse_event("content_block_start", &json!({"type": "content_block_start", "index": self.text_index, "content_block": {"type": "text", "text": ""}})));
            }
            out.push(sse_event("content_block_delta", &json!({"type": "content_block_delta", "index": self.text_index, "delta": {"type": "text_delta", "text": text}})));
            self.text_len += text.chars().count();
        }
        for tc in delta
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let up = tc.get("index").and_then(Value::as_i64).unwrap_or(0);
            let name = tc
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let block = match self.tools.iter().find(|(i, _)| *i == up) {
                Some((_, b)) => b.index,
                None => {
                    let index = self.next_index;
                    self.next_index += 1;
                    self.tools.push((up, ToolBlock { index }));
                    out.push(sse_event("content_block_start", &json!({"type": "content_block_start", "index": index,
                        "content_block": {"type": "tool_use", "id": ids("toolu_"), "name": name, "input": {}}})));
                    index
                }
            };
            if let Some(args) = tc
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty())
            {
                out.push(sse_event(
                    "content_block_delta",
                    &json!({"type": "content_block_delta", "index": block,
                    "delta": {"type": "input_json_delta", "partial_json": args}}),
                ));
            }
        }
        if let Some(finish) = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .filter(|f| !f.is_empty())
        {
            if !self.closed {
                self.closed = true;
                out.extend(self.close_blocks());
                self.stop = stop_reason(finish);
            }
        }
        out
    }

    /// One terminator, always, whatever the upstream did.
    pub fn finish(&mut self) -> Vec<Bytes> {
        let mut out = Vec::new();
        if !self.closed {
            self.closed = true;
            out.extend(self.close_blocks());
        }
        let tokens = if self.usage_out != 0 {
            self.usage_out
        } else {
            (self.text_len / 4) as i64
        };
        out.push(sse_event("message_delta", &json!({"type": "message_delta",
            "delta": {"stop_reason": self.stop, "stop_sequence": null}, "usage": {"output_tokens": tokens}})));
        out.push(sse_event("message_stop", &json!({"type": "message_stop"})));
        out
    }
}

impl Default for StreamTranslator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> impl FnMut(&str) -> String {
        let mut n = 0;
        move |p| {
            n += 1;
            format!("{p}{n}")
        }
    }

    fn text(b: &[Bytes]) -> String {
        b.iter()
            .map(|x| String::from_utf8_lossy(x).into_owned())
            .collect()
    }

    #[test]
    fn payload_maps_tools_choice_and_params() {
        let body = json!({"model": "claude", "max_tokens": 100, "temperature": 0.2, "stream": true,
            "stop_sequences": ["X"], "system": "s",
            "tools": [{"name": "f", "input_schema": {"type": "object"}}], "tool_choice": {"type": "any"},
            "messages": [{"role": "user", "content": "hi"}]});
        let mut g = ids();
        let p = build_chat_payload(&body, "a/b", false, &mut g);
        assert_eq!(p["model"], "a/b");
        assert_eq!(p["tool_choice"], "required");
        assert_eq!(p["max_tokens"], 100);
        assert_eq!(p["stop"], json!(["X"]));
        assert_eq!(p["messages"][0], json!({"role": "system", "content": "s"}));
        let keys: Vec<&String> = p
            .as_object()
            .map(|o| o.keys().collect())
            .unwrap_or_default();
        assert_eq!(&keys[..2], [&"model".to_string(), &"messages".to_string()]);
    }

    #[test]
    fn named_tool_choice_and_vision_image() {
        let body = json!({"tools": [{"name": "f"}], "tool_choice": {"type": "tool", "name": "f"},
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "see"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AA"}}]}]});
        let mut g = ids();
        let p = build_chat_payload(&body, "m", true, &mut g);
        assert_eq!(p["tool_choice"]["function"]["name"], "f");
        assert_eq!(
            p["messages"][0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AA"
        );
    }

    #[test]
    fn response_has_tool_use_text_and_usage() {
        let chat = json!({"choices": [{"message": {"content": "hello", "tool_calls": [
            {"id": "c1", "function": {"name": "f", "arguments": "{\"a\": 1}"}},
            {"function": {"name": "g", "arguments": "not json"}}]}, "finish_reason": "tool_calls"}],
            "usage": {"prompt_tokens": 3, "completion_tokens": 4}});
        let mut g = ids();
        let r = chat_to_response(&chat, "m", &mut g);
        assert_eq!(r["stop_reason"], "tool_use");
        assert_eq!(r["content"][0]["input"], json!({"a": 1}));
        assert_eq!(r["content"][1]["id"], "toolu_1");
        assert_eq!(r["content"][1]["input"], json!({}));
        assert_eq!(r["content"][2]["text"], "hello");
        assert_eq!(r["usage"], json!({"input_tokens": 3, "output_tokens": 4}));
        assert_eq!(r["id"], "msg_2");
    }

    #[test]
    fn stream_tool_only_reply_starts_at_block_zero_and_ends_with_tool_use() {
        let mut t = StreamTranslator::new();
        let mut g = ids();
        let mut all = Vec::new();
        all.extend(t.on_chunk(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"name": "f", "arguments": "{\"a\""}}]}}]}), &mut g));
        all.extend(t.on_chunk(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": ":1}"}}]}, "finish_reason": "tool_calls"}]}), &mut g));
        all.extend(t.on_chunk(
            &json!({"choices": [], "usage": {"completion_tokens": 9}}),
            &mut g,
        ));
        all.extend(t.finish());
        let s = text(&all);
        assert!(s.contains("\"index\": 0"));
        assert_eq!(s.matches("event: content_block_stop").count(), 1);
        assert!(s.contains("\"stop_reason\": \"tool_use\""));
        assert!(s.contains("\"output_tokens\": 9"));
        assert!(s.ends_with("event: message_stop\ndata: {\"type\": \"message_stop\"}\n\n"));
    }

    #[test]
    fn stream_without_finish_still_terminates_once() {
        let mut t = StreamTranslator::new();
        let mut g = ids();
        let mut all = t.on_chunk(
            &json!({"choices": [{"delta": {"content": "abcdefgh"}}]}),
            &mut g,
        );
        all.extend(t.finish());
        let s = text(&all);
        assert_eq!(s.matches("message_stop").count(), 2); // event line and data type
        assert!(s.contains("\"output_tokens\": 2"));
        assert!(s.contains("\"stop_reason\": \"end_turn\""));
    }
}

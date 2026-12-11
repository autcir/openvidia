//! The Responses (Codex) shim, pure parts: request -> chat payload, chat response ->
//! Responses object, and the chat-SSE -> Responses-SSE translator.

use bytes::Bytes;
use serde_json::{Map, Value, json};

use crate::messages::py_json_dumps;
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

fn s(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Null) | None => String::new(),
        Some(o) => o.to_string(),
    }
}

/// Port of `_input_to_messages` for text-only callers.
pub fn input_to_messages(input: &Value) -> Vec<Value> {
    input_to_messages_with_vision(input, false)
}

fn input_image_url(p: &Value) -> Option<String> {
    match p.get("image_url") {
        Some(Value::String(url)) => Some(url.clone()),
        Some(v) => v.get("url").and_then(Value::as_str).map(str::to_string),
        None => None,
    }
}

/// `_input_to_messages` with the target model's vision proof. An `input_image`
/// is forwarded as a chat `image_url` part only when `vision` is true; otherwise
/// the text placeholder is used, matching the Anthropic shim.
pub fn input_to_messages_with_vision(input: &Value, vision: bool) -> Vec<Value> {
    if let Value::String(t) = input {
        return vec![json!({"role": "user", "content": t})];
    }
    let mut out = Vec::new();
    for item in input.as_array().into_iter().flatten() {
        match item
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("message")
        {
            "message" => {
                let mut role = item
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("user")
                    .to_string();
                if role == "developer" {
                    role = "system".into();
                }
                let content = match item.get("content") {
                    Some(Value::Array(parts)) => {
                        let mut texts: Vec<String> = Vec::new();
                        let mut images: Vec<Value> = Vec::new();
                        for p in parts {
                            match p.get("type").and_then(Value::as_str) {
                                Some("text" | "input_text" | "output_text") => {
                                    let t = s(p.get("text"));
                                    if !t.is_empty() {
                                        texts.push(t);
                                    }
                                }
                                Some("input_image") => match input_image_url(p) {
                                    Some(url) if vision => images.push(json!({
                                        "type": "image_url", "image_url": {"url": url}
                                    })),
                                    _ => texts.push(crate::messages::IMAGE_PLACEHOLDER.to_string()),
                                },
                                _ => {}
                            }
                        }
                        if images.is_empty() {
                            Value::String(texts.join("\n"))
                        } else {
                            let mut out_parts: Vec<Value> = texts
                                .into_iter()
                                .map(|t| json!({"type": "text", "text": t}))
                                .collect();
                            out_parts.extend(images);
                            Value::Array(out_parts)
                        }
                    }
                    Some(v) => v.clone(),
                    None => json!(""),
                };
                out.push(json!({"role": role, "content": content}));
            }
            "function_call_output" => {
                let output = match item.get("output") {
                    Some(v @ Value::Object(_)) => py_json_dumps(v),
                    other => s(other),
                };
                out.push(json!({"role": "tool", "tool_call_id": s(item.get("call_id")), "content": output}));
            }
            "function_call" => {
                out.push(json!({"role": "assistant", "tool_calls": [{
                    "id": s(item.get("call_id")), "type": "function",
                    "function": {"name": s(item.get("name")), "arguments": item.get("arguments").cloned().unwrap_or_else(|| json!(""))}}]}));
            }
            _ => {}
        }
    }
    out
}

/// Port of `_tools_to_chat_tools` (flat and nested function shapes only).
pub fn tools_to_chat_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter(|t| t.get("type").and_then(Value::as_str) == Some("function"))
        .filter_map(|t| {
            let src = if t.get("name").is_some() {
                t
            } else {
                t.get("function")?
            };
            Some(json!({"type": "function", "function": {
                "name": s(src.get("name")), "description": s(src.get("description")),
                "parameters": src.get("parameters").cloned().unwrap_or_else(|| json!({}))}}))
        })
        .collect()
}

fn fill_missing(payload: &mut Map<String, Value>, key: &str, default: Value) {
    let entry = payload.entry(key.to_string()).or_insert_with(|| json!({}));
    if let (Some(obj), Some(def)) = (entry.as_object_mut(), default.as_object()) {
        for (k, v) in def {
            obj.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

/// Port of `_build_chat_payload` (the dashboard thinking toggle is not applied here).
pub fn build_chat_payload(body: &Value, model: &str, vision: bool, ids: IdGen<'_>) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(i) = body.get("instructions").filter(|v| truthy(v)) {
        messages.push(json!({"role": "system", "content": i}));
    }
    messages.extend(input_to_messages_with_vision(
        body.get("input").unwrap_or(&json!("")),
        vision,
    ));
    let mut p = Map::new();
    p.insert("model".into(), json!(model));
    p.insert("messages".into(), Value::Null);
    if let Some(t) = body
        .get("tools")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty())
    {
        p.insert("tools".into(), Value::Array(tools_to_chat_tools(t)));
    }
    match body.get("tool_choice") {
        Some(Value::String(c)) => {
            p.insert("tool_choice".into(), json!(c));
        }
        Some(tc @ Value::Object(_)) => match tc.get("type").and_then(Value::as_str) {
            Some(k @ ("auto" | "none" | "required")) => {
                p.insert("tool_choice".into(), json!(k));
            }
            Some("function") => {
                p.insert(
                    "tool_choice".into(),
                    json!({"type": "function", "function": {"name": s(tc.get("name"))}}),
                );
            }
            _ => {}
        },
        _ => {}
    }
    if let Some(v) = body.get("parallel_tool_calls") {
        p.insert("parallel_tool_calls".into(), v.clone());
    }
    for k in ["metadata", "stop", "stream_options"] {
        if let Some(v) = body.get(k).filter(|v| truthy(v)) {
            p.insert(k.into(), v.clone());
        }
    }
    for k in [
        "temperature",
        "top_p",
        "max_tokens",
        "max_completion_tokens",
        "stream",
        "seed",
        "presence_penalty",
        "frequency_penalty",
        "logit_bias",
        "user",
    ] {
        if let Some(v) = body.get(k).filter(|v| !v.is_null()) {
            p.insert(k.into(), v.clone());
        }
    }
    if let Some(v) = body.get("max_output_tokens").filter(|v| !v.is_null()) {
        p.entry("max_tokens".to_string())
            .or_insert_with(|| v.clone());
    }
    if let Some(rf) = body.get("response_format").filter(|v| truthy(v)) {
        p.insert("response_format".into(), rf.clone());
    } else if let Some(fmt) = body
        .get("text")
        .and_then(|t| t.get("format"))
        .filter(|f| f.get("type").is_some_and(truthy))
    {
        p.insert("response_format".into(), fmt.clone());
    }
    let mut call_id = || ids("call_");
    p.insert(
        "messages".into(),
        Value::Array(sanitize_chat_messages(&messages, vision, &mut call_id)),
    );
    let effort = body
        .get("reasoning")
        .and_then(|r| r.get("effort"))
        .and_then(Value::as_str)
        .filter(|e| !e.is_empty())
        .or_else(|| body.get("reasoning_effort").and_then(Value::as_str));
    if model == "moonshotai/kimi-k3.1-pro" {
        if let Some(effort) = effort {
            p.insert("reasoning_effort".into(), json!(effort));
        }
    } else {
        match effort {
            Some("low") => fill_missing(
                &mut p,
                "chat_template_kwargs",
                json!({"enable_thinking": false}),
            ),
            Some("medium" | "high") => fill_missing(
                &mut p,
                "chat_template_kwargs",
                json!({"enable_thinking": true}),
            ),
            _ => {}
        }
    }
    Value::Object(p)
}

/// Port of `_chat_response_to_responses`.
pub fn chat_to_response(chat: &Value, model: &str, now: i64, ids: IdGen<'_>) -> Value {
    let choice = chat
        .get("choices")
        .and_then(|c| c.get(0))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let msg = choice.get("message").cloned().unwrap_or_else(|| json!({}));
    let mut output: Vec<Value> = Vec::new();
    for tc in msg
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let f = tc.get("function").cloned().unwrap_or_else(|| json!({}));
        output.push(
            json!({"type": "function_call", "id": ids("fc_"), "call_id": s(tc.get("id")),
            "name": s(f.get("name")), "arguments": s(f.get("arguments"))}),
        );
    }
    if let Some(t) = msg.get("content").filter(|v| truthy(v)) {
        output.push(
            json!({"type": "message", "id": ids("msg_"), "role": "assistant", "status": "completed",
            "content": [{"type": "output_text", "text": t}]}),
        );
    }
    let finish = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .unwrap_or("stop");
    let status = if matches!(finish, "length" | "content_filter") {
        "incomplete"
    } else {
        "completed"
    };
    let usage = chat.get("usage").cloned().unwrap_or_else(|| json!({}));
    let n = |k: &str| usage.get(k).cloned().unwrap_or_else(|| json!(0));
    let mut ru = json!({"input_tokens": n("prompt_tokens"), "output_tokens": n("completion_tokens"), "total_tokens": n("total_tokens")});
    if let Some(d) = usage
        .get("completion_tokens_details")
        .filter(|d| d.as_object().is_some_and(|o| !o.is_empty()))
    {
        ru["output_tokens_details"] = d.clone();
    }
    if let Some(d) = usage
        .get("prompt_tokens_details")
        .filter(|d| d.as_object().is_some_and(|o| !o.is_empty()))
    {
        ru["input_tokens_details"] = d.clone();
    }
    json!({"id": ids("resp_"), "object": "response",
        "created_at": chat.get("created").cloned().unwrap_or_else(|| json!(now)),
        "model": model, "output": output, "status": status, "usage": ru})
}

pub fn sse_event(kind: &str, data: &Value) -> Bytes {
    Bytes::from(format!("event: {kind}\ndata: {}\n\n", py_json_dumps(data)))
}

struct Tool {
    up: i64,
    fc_id: String,
    call_id: String,
    name: String,
    args: String,
    index: i64,
}

/// Chat SSE chunks -> Responses SSE events (`_stream_responses`).
pub struct StreamTranslator {
    resp_id: String,
    created: i64,
    pub model: String,
    text_id: String,
    text_started: bool,
    text_full: String,
    text_index: i64,
    tools: Vec<Tool>,
    next_index: i64,
    done_emitted: bool,
    usage: Value,
}

impl StreamTranslator {
    pub fn new(model: &str, created: i64, ids: IdGen<'_>) -> Self {
        Self {
            resp_id: ids("resp_"),
            created,
            model: model.to_string(),
            text_id: ids("msg_"),
            text_started: false,
            text_full: String::new(),
            text_index: 0,
            tools: Vec::new(),
            next_index: 0,
            done_emitted: false,
            usage: json!({"input_tokens": 0, "output_tokens": 0, "total_tokens": 0}),
        }
    }

    fn envelope(&self, status: &str) -> Value {
        json!({"id": self.resp_id, "object": "response", "created_at": self.created,
            "model": self.model, "output": [], "status": status})
    }

    /// `response.created` then `response.in_progress`, before any output.
    pub fn opening(&self) -> Vec<Bytes> {
        vec![
            sse_event(
                "response.created",
                &json!({"type": "response.created", "response": self.envelope("in_progress")}),
            ),
            sse_event(
                "response.in_progress",
                &json!({"type": "response.in_progress", "response": self.envelope("in_progress")}),
            ),
        ]
    }

    /// Definitive failure: an `error` event and `response.failed`.
    pub fn failure(&self, deterministic: bool, message: &str) -> Vec<Bytes> {
        vec![
            sse_event(
                "error",
                &json!({"type": "error", "code": if deterministic { "invalid_request_error" } else { "server_error" },
                "message": message, "param": null}),
            ),
            sse_event(
                "response.failed",
                &json!({"type": "response.failed", "response": self.envelope("failed")}),
            ),
        ]
    }

    fn items_done(&mut self) -> Vec<Bytes> {
        let mut ev = Vec::new();
        if self.text_started {
            ev.push(sse_event(
                "response.output_text.done",
                &json!({"type": "response.output_text.done",
                "item_id": self.text_id, "output_index": self.text_index, "text": self.text_full}),
            ));
            ev.push(sse_event(
                "response.output_item.done",
                &json!({"type": "response.output_item.done",
                "output_index": self.text_index, "item": self.text_item()}),
            ));
        }
        for t in &self.tools {
            ev.push(sse_event(
                "response.function_call_arguments.done",
                &json!({"type": "response.function_call_arguments.done",
                "item_id": t.fc_id, "output_index": t.index, "arguments": t.args}),
            ));
            ev.push(sse_event(
                "response.output_item.done",
                &json!({"type": "response.output_item.done",
                "output_index": t.index, "item": Self::tool_item(t)}),
            ));
        }
        ev
    }

    fn text_item(&self) -> Value {
        json!({"type": "message", "id": self.text_id, "role": "assistant", "status": "completed",
            "content": [{"type": "output_text", "text": self.text_full}]})
    }

    fn tool_item(t: &Tool) -> Value {
        json!({"type": "function_call", "id": t.fc_id, "call_id": t.call_id, "name": t.name,
            "arguments": t.args, "status": "completed"})
    }

    pub fn on_chunk(&mut self, chunk: &Value, ids: IdGen<'_>) -> Vec<Bytes> {
        let mut out = Vec::new();
        if let Some(u) = chunk
            .get("usage")
            .filter(|u| u.as_object().is_some_and(|o| !o.is_empty()))
        {
            let n = |k: &str| u.get(k).cloned().unwrap_or_else(|| json!(0));
            self.usage = json!({"input_tokens": n("prompt_tokens"), "output_tokens": n("completion_tokens"), "total_tokens": n("total_tokens")});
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
                out.push(sse_event("response.output_item.added", &json!({"type": "response.output_item.added",
                    "output_index": self.text_index, "item": {"type": "message", "id": self.text_id, "role": "assistant",
                    "status": "in_progress", "content": []}})));
            }
            out.push(sse_event(
                "response.output_text.delta",
                &json!({"type": "response.output_text.delta",
                "item_id": self.text_id, "output_index": self.text_index, "delta": text}),
            ));
            self.text_full.push_str(text);
        }
        for tc in delta
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let up = tc.get("index").and_then(Value::as_i64).unwrap_or(0);
            let pos = match self.tools.iter().position(|t| t.up == up) {
                Some(p) => p,
                None => {
                    let name = tc
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let t = Tool {
                        up,
                        fc_id: ids("fc_"),
                        call_id: tc
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| ids("call_")),
                        name,
                        args: String::new(),
                        index: self.next_index,
                    };
                    self.next_index += 1;
                    out.push(sse_event("response.output_item.added", &json!({"type": "response.output_item.added",
                        "output_index": t.index, "item": {"type": "function_call", "id": t.fc_id, "call_id": t.call_id,
                        "name": t.name, "arguments": "", "status": "in_progress"}})));
                    self.tools.push(t);
                    self.tools.len() - 1
                }
            };
            if let Some(a) = tc
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty())
            {
                let t = &mut self.tools[pos];
                t.args.push_str(a);
                out.push(sse_event(
                    "response.function_call_arguments.delta",
                    &json!({"type": "response.function_call_arguments.delta",
                    "item_id": t.fc_id, "output_index": t.index, "delta": a}),
                ));
            }
        }
        if choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .is_some_and(|f| !f.is_empty())
            && !self.done_emitted
        {
            self.done_emitted = true;
            out.extend(self.items_done());
        }
        out
    }

    /// Close any open items and emit `response.completed` with the full output.
    pub fn finish(&mut self) -> Vec<Bytes> {
        let mut out = Vec::new();
        if !self.done_emitted {
            self.done_emitted = true;
            out.extend(self.items_done());
        }
        let mut output = Vec::new();
        if self.text_started {
            output.push(self.text_item());
        }
        output.extend(self.tools.iter().map(Self::tool_item));
        out.push(sse_event("response.completed", &json!({"type": "response.completed", "response": {
            "id": self.resp_id, "object": "response", "created_at": self.created, "model": self.model,
            "output": output, "status": "completed", "usage": self.usage}})));
        out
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
    fn input_items_become_chat_messages() {
        let input = json!([
            {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "rules"}]},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "earlier"}]},
            {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": {"ok": true}},
            {"type": "reasoning"}
        ]);
        let m = input_to_messages(&input);
        assert_eq!(m.len(), 4);
        assert_eq!(m[0], json!({"role": "system", "content": "rules"}));
        assert_eq!(m[1]["content"], "earlier");
        assert_eq!(m[2]["tool_calls"][0]["id"], "c1");
        assert_eq!(m[3]["content"], "{\"ok\": true}");
        assert_eq!(
            input_to_messages(&json!("hi")),
            [json!({"role": "user", "content": "hi"})]
        );
    }

    #[test]
    fn input_images_follow_the_vision_proof() {
        let input = json!([
            {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "what is this?"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}
            ]}
        ]);
        let with = input_to_messages_with_vision(&input, true);
        assert_eq!(
            with[0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AAAA"
        );
        let without = input_to_messages_with_vision(&input, false);
        assert_eq!(
            without[0]["content"],
            format!("what is this?\n{}", crate::messages::IMAGE_PLACEHOLDER)
        );
    }

    #[test]
    fn tools_accept_flat_and_nested_and_drop_the_rest() {
        let t = vec![
            json!({"type": "function", "name": "a", "parameters": {"type": "object"}}),
            json!({"type": "function", "function": {"name": "b"}}),
            json!({"type": "web_search"}),
        ];
        let out = tools_to_chat_tools(&t);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["function"]["name"], "b");
    }

    #[test]
    fn payload_maps_choice_effort_and_output_limit() {
        let body = json!({"instructions": "sys", "input": "hi", "max_output_tokens": 50,
            "tool_choice": {"type": "function", "name": "f"}, "reasoning": {"effort": "low"},
            "text": {"format": {"type": "json_object"}}, "stream": true});
        let mut g = ids();
        let p = build_chat_payload(&body, "a/b", false, &mut g);
        assert_eq!(p["max_tokens"], 50);
        assert_eq!(p["tool_choice"]["function"]["name"], "f");
        assert_eq!(p["chat_template_kwargs"], json!({"enable_thinking": false}));
        assert_eq!(p["response_format"]["type"], "json_object");
        assert_eq!(p["messages"][0]["content"], "sys");
    }

    #[test]
    fn explicit_client_thinking_choice_wins_over_effort() {
        let mut g = ids();
        let body = json!({"input": "x", "reasoning": {"effort": "high"}});
        let p = build_chat_payload(&body, "m", false, &mut g);
        assert_eq!(p["chat_template_kwargs"]["enable_thinking"], true);
    }

    #[test]
    fn kimi_responses_effort_stays_native() {
        let mut g = ids();
        let body = json!({"input": "x", "reasoning": {"effort": "medium"}});
        let p = build_chat_payload(&body, "moonshotai/kimi-k3.1-pro", false, &mut g);
        assert_eq!(p["reasoning_effort"], json!("medium"));
        assert!(p.get("chat_template_kwargs").is_none());
    }

    #[test]
    fn non_stream_response_status_follows_finish_reason() {
        let mut g = ids();
        let chat = json!({"choices": [{"message": {"content": "x"}, "finish_reason": "length"}], "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3}});
        let r = chat_to_response(&chat, "m", 100, &mut g);
        assert_eq!(r["status"], "incomplete");
        assert_eq!(r["created_at"], 100);
        assert_eq!(r["usage"]["total_tokens"], 3);
        let tool = json!({"choices": [{"message": {"tool_calls": [{"id": "c", "function": {"name": "f", "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]});
        assert_eq!(
            chat_to_response(&tool, "m", 1, &mut g)["status"],
            "completed"
        );
    }

    #[test]
    fn stream_emits_opening_items_completed_with_trailing_usage() {
        let mut g = ids();
        let mut t = StreamTranslator::new("m", 5, &mut g);
        let mut all = t.opening();
        all.extend(t.on_chunk(&json!({"choices": [{"delta": {"content": "ab"}}]}), &mut g));
        all.extend(t.on_chunk(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c9", "function": {"name": "f", "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]}), &mut g));
        all.extend(t.on_chunk(&json!({"choices": [], "usage": {"prompt_tokens": 4, "completion_tokens": 5, "total_tokens": 9}}), &mut g));
        all.extend(t.finish());
        let s = text(&all);
        assert!(s.starts_with("event: response.created"));
        assert_eq!(s.matches("event: response.output_item.done").count(), 2);
        assert!(s.contains("\"total_tokens\": 9"));
        assert!(s.ends_with("}}\n\n"));
        assert_eq!(s.matches("event: response.completed").count(), 1);
    }

    #[test]
    fn finish_without_finish_reason_closes_items_once() {
        let mut g = ids();
        let mut t = StreamTranslator::new("m", 5, &mut g);
        let _ = t.on_chunk(&json!({"choices": [{"delta": {"content": "z"}}]}), &mut g);
        let s = text(&t.finish());
        assert_eq!(s.matches("event: response.output_text.done").count(), 1);
        assert!(s.contains("response.completed"));
    }

    #[test]
    fn failure_names_the_error_class() {
        let mut g = ids();
        let t = StreamTranslator::new("m", 5, &mut g);
        let s = text(&t.failure(true, "bad"));
        assert!(s.contains("invalid_request_error") && s.contains("response.failed"));
    }
}

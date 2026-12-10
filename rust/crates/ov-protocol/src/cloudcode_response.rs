//! Port of the response side of `mapOpenAIToGemini` and `mapOpenAIChunkToGemini`
//! (`docs/antigravity/reference/proxy/translators/openai.ts`): an OpenAI
//! chat/completions answer (whole or as a chunk stream) -> the Gemini-style body
//! the Antigravity ("Cloud Code") backend expects, wrapped in its
//! `{"response": ...}` envelope.
//!
//! Native tool renaming (`translateToolCallToNative`, `normalizeToolArgs`,
//! `toolSchemas`), the reasoning replay cache and image output are not part of
//! this module: tool calls are copied as `functionCall` parts with the OpenAI
//! names and arguments unchanged.

use std::collections::BTreeMap;

use serde_json::{Value, json};

fn token_count(usage: Option<&Value>, key: &str) -> u64 {
    usage
        .and_then(|u| u.get(key))
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
        .unwrap_or(0)
}

fn usage_metadata(usage: Option<&Value>) -> Value {
    json!({
        "promptTokenCount": token_count(usage, "prompt_tokens"),
        "candidatesTokenCount": token_count(usage, "completion_tokens"),
        "totalTokenCount": token_count(usage, "total_tokens"),
    })
}

fn finish_reason(reason: Option<&str>) -> &'static str {
    match reason {
        Some("stop") | Some("tool_calls") => "STOP",
        Some("length") => "MAX_TOKENS",
        _ => "OTHER",
    }
}

fn reasoning_text(container: Option<&Value>) -> String {
    container
        .and_then(|c| {
            c.get("reasoning_content")
                .and_then(Value::as_str)
                .or_else(|| c.get("reasoning").and_then(Value::as_str))
        })
        .unwrap_or("")
        .to_string()
}

fn tool_call_args(function: Option<&Value>) -> Value {
    match function.and_then(|f| f.get("arguments")) {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
        Some(other) => other.clone(),
        None => json!({}),
    }
}

fn function_call_part(function: Option<&Value>, id: Option<&str>) -> Value {
    let name = function
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut fc = json!({"name": name, "args": tool_call_args(function)});
    if let Some(id) = id.filter(|s| !s.is_empty()) {
        fc["id"] = Value::String(id.to_string());
    }
    json!({"functionCall": fc})
}

/// Whole chat answer -> Gemini response body (`candidates`, `usageMetadata`, `modelVersion`).
pub fn openai_to_gemini(res: &Value, model: &str) -> Value {
    let choice = res
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first());
    let message = choice.and_then(|c| c.get("message"));
    let reasoning = reasoning_text(message);
    let tool_calls = message
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array);
    let content = message
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();

    let mut parts: Vec<Value> = Vec::new();
    let finish_reason_str: &'static str;

    if let Some(tcs) = tool_calls.filter(|t| !t.is_empty()) {
        for tc in tcs {
            let id = tc.get("id").and_then(Value::as_str).map(str::to_string);
            parts.push(function_call_part(tc.get("function"), id.as_deref()));
        }
        if !content.is_empty() {
            parts.insert(0, json!({"text": content}));
        }
        if !reasoning.is_empty() {
            parts.insert(0, json!({"text": reasoning, "thought": true}));
        }
        finish_reason_str = "STOP";
    } else {
        if !reasoning.is_empty() {
            parts.push(json!({"text": reasoning, "thought": true}));
        }
        if !content.is_empty() {
            parts.push(json!({"text": content}));
        }
        finish_reason_str = finish_reason(
            choice
                .and_then(|c| c.get("finish_reason"))
                .and_then(Value::as_str),
        );
    }

    json!({
        "candidates": [{
            "content": {"parts": parts, "role": "model"},
            "finishReason": finish_reason_str,
            "index": 0,
        }],
        "usageMetadata": usage_metadata(res.get("usage")),
        "modelVersion": model,
    })
}

/// `{"response": inner}`.
pub fn wrap_response(inner: Value) -> Value {
    json!({"response": inner})
}

#[derive(Default, Debug)]
struct ToolCall {
    id: String,
    name: String,
    arguments: String,
}

impl ToolCall {
    fn push(&mut self, tc: &Value) {
        if let Some(id) = tc
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            self.id = id.to_string();
        }
        if let Some(function) = tc.get("function") {
            if let Some(name) = function
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                self.name.push_str(name);
            }
            if let Some(arguments) = function
                .get("arguments")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                self.arguments.push_str(arguments);
            }
        }
    }

    fn is_pending(&self) -> bool {
        !self.name.is_empty() && !self.arguments.is_empty()
    }

    fn part(&self) -> Value {
        let args = serde_json::from_str(&self.arguments).unwrap_or_else(|_| json!({}));
        let mut fc = json!({"name": self.name, "args": args});
        if !self.id.is_empty() {
            fc["id"] = Value::String(self.id.clone());
        }
        json!({"functionCall": fc})
    }
}

/// Streaming state for one chat/completions chunk stream. The caller owns it;
/// each `push_chunk` maps one chunk to zero or one Gemini body, and `finish`
/// emits the final body (tool calls + usage) unless the terminal chunk already did.
#[derive(Default)]
pub struct StreamState {
    accumulated_text: String,
    tool_calls: BTreeMap<u32, ToolCall>,
    finished: bool,
    emitted_text: usize,
    usage: Option<Value>,
}

impl StreamState {
    fn body(&self, parts: Vec<Value>, finish_reason: Option<&str>) -> Value {
        let mut candidate = json!({
            "content": {"parts": parts, "role": "model"},
            "index": 0,
        });
        if let Some(reason) = finish_reason {
            candidate["finishReason"] = Value::String(reason.to_string());
        }
        let mut body = json!({"candidates": [candidate]});
        if self.usage.is_some() {
            body["usageMetadata"] = usage_metadata(self.usage.as_ref());
        }
        body
    }

    fn take_text(&mut self) -> String {
        let start = self.emitted_text;
        let end = self.accumulated_text.len();
        self.emitted_text = end;
        self.accumulated_text[start..end].to_string()
    }

    /// One parsed chat chunk -> zero or one Gemini response body to send.
    /// Reasoning deltas become `{"text":..,"thought":true}` parts.
    pub fn push_chunk(&mut self, chunk: &Value) -> Option<Value> {
        if let Some(u) = chunk.get("usage") {
            self.usage = Some(u.clone());
        }
        let choice = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .cloned()?;
        let delta = choice.get("delta").cloned().unwrap_or_else(|| json!({}));
        let finish = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let completed = !finish.is_empty();

        if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
            for tc in tcs {
                let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
                self.tool_calls.entry(idx).or_default().push(tc);
            }
        }

        if let Some(content) = delta
            .get("content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            self.accumulated_text.push_str(content);
        }
        let reasoning = reasoning_text(Some(&delta));

        if !reasoning.is_empty() && !completed {
            return Some(self.body(vec![json!({"text": reasoning, "thought": true})], None));
        }

        let mut parts: Vec<Value> = Vec::new();
        if !reasoning.is_empty() {
            parts.push(json!({"text": reasoning, "thought": true}));
        }

        if completed {
            self.finished = true;
            let text = self.take_text();
            if !text.is_empty() {
                parts.push(json!({"text": text}));
            }
            let mut tool_parts: Vec<Value> = Vec::new();
            for tc in self.tool_calls.values() {
                let include = match finish.as_str() {
                    "stop" | "length" => tc.is_pending(),
                    _ => true,
                };
                if include {
                    tool_parts.push(tc.part());
                }
            }
            parts.extend(tool_parts);
            return Some(self.body(parts, Some(finish_reason(Some(finish.as_str())))));
        }

        let text = self.take_text();
        if !text.is_empty() {
            return Some(self.body(vec![json!({"text": text})], None));
        }
        None
    }

    /// Chat `[DONE]`: the final body with the full tool calls and the usage,
    /// if not already sent.
    pub fn finish(&mut self) -> Option<Value> {
        if self.finished {
            return None;
        }
        self.finished = true;
        let mut parts: Vec<Value> = Vec::new();
        let text = self.take_text();
        if !text.is_empty() {
            parts.push(json!({"text": text}));
        }
        for tc in self.tool_calls.values() {
            if tc.name.is_empty() && tc.arguments.is_empty() {
                continue;
            }
            parts.push(tc.part());
        }
        if parts.is_empty() && self.usage.is_none() {
            return None;
        }
        Some(self.body(parts, Some("STOP")))
    }
}

/// One Server-Sent Event line pair: `data: <json>\n\n`.
pub fn sse_event(body: &Value) -> String {
    let json = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    format!("data: {json}\n\n")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn parts(body: &Value) -> Vec<Value> {
        body["candidates"][0]["content"]["parts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn plain_text_answer() {
        let res = json!({
            "choices": [{"message": {"content": "Hello!"}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15},
        });
        let body = openai_to_gemini(&res, "gpt-4o");
        assert_eq!(parts(&body), vec![json!({"text": "Hello!"})]);
        assert_eq!(body["candidates"][0]["finishReason"], "STOP");
        assert_eq!(body["candidates"][0]["index"], 0);
        assert_eq!(body["candidates"][0]["content"]["role"], "model");
        assert_eq!(body["usageMetadata"]["promptTokenCount"], 10);
        assert_eq!(body["usageMetadata"]["candidatesTokenCount"], 5);
        assert_eq!(body["usageMetadata"]["totalTokenCount"], 15);
        assert_eq!(body["modelVersion"], "gpt-4o");
    }

    #[test]
    fn usage_mapping_without_candidates_is_stable() {
        let res = json!({"choices": [{"message": {"content": "ok"}, "finish_reason": "stop"}]});
        let body = openai_to_gemini(&res, "m");
        assert_eq!(
            body["usageMetadata"],
            json!({"promptTokenCount": 0, "candidatesTokenCount": 0, "totalTokenCount": 0})
        );
        assert_eq!(
            body["candidates"][0]["content"]["parts"],
            json!([{"text": "ok"}])
        );
    }

    #[test]
    fn answer_with_tool_call() {
        let res = json!({
            "choices": [{
                "message": {
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "search", "arguments": "{\"query\":\"test\"}"},
                    }],
                },
                "finish_reason": "tool_calls",
            }],
            "usage": {"prompt_tokens": 5, "completion_tokens": 10, "total_tokens": 15},
        });
        let body = openai_to_gemini(&res, "gpt-4o");
        assert_eq!(body["candidates"][0]["finishReason"], "STOP");
        assert_eq!(
            parts(&body),
            vec![
                json!({"functionCall": {"name": "search", "args": {"query": "test"}, "id": "call_1"}})
            ]
        );
        assert_eq!(body["usageMetadata"]["totalTokenCount"], 15);
    }

    #[test]
    fn answer_with_tool_call_keeps_text_and_reasoning() {
        let res = json!({
            "choices": [{
                "message": {
                    "content": "The write failed. Retrying.",
                    "reasoning_content": "trying again",
                    "tool_calls": [{
                        "id": "retry-write",
                        "type": "function",
                        "function": {"name": "write_to_file", "arguments": "{\"TargetFile\":\"/tmp/retry.txt\"}"},
                    }],
                },
                "finish_reason": "tool_calls",
            }],
        });
        let body = openai_to_gemini(&res, "m");
        assert_eq!(
            parts(&body),
            vec![
                json!({"text": "trying again", "thought": true}),
                json!({"text": "The write failed. Retrying."}),
                json!({"functionCall": {"name": "write_to_file", "args": {"TargetFile": "/tmp/retry.txt"}, "id": "retry-write"}}),
            ]
        );
    }

    #[test]
    fn every_finish_reason_maps() {
        let cases = [
            ("stop", "STOP"),
            ("length", "MAX_TOKENS"),
            ("tool_calls", "STOP"),
            ("content_filter", "OTHER"),
            ("", "OTHER"),
        ];
        for (reason, expected) in cases {
            let res = json!({
                "choices": [{"message": {"content": "text"}, "finish_reason": reason}],
            });
            let body = openai_to_gemini(&res, "m");
            assert_eq!(
                body["candidates"][0]["finishReason"], expected,
                "finish_reason {reason}"
            );
        }
    }

    #[test]
    fn empty_choices_do_not_panic() {
        let body = openai_to_gemini(&json!({"choices": []}), "m");
        assert_eq!(parts(&body), Vec::<serde_json::Value>::new());
        assert_eq!(body["candidates"][0]["finishReason"], "OTHER");
        assert_eq!(body["usageMetadata"]["totalTokenCount"], 0);

        let mut state = StreamState::default();
        assert!(state.push_chunk(&json!({"choices": []})).is_none());
    }

    #[test]
    fn stream_chunks_without_finish_reason_carry_no_finish_reason() {
        let mut state = StreamState::default();
        let first = state
            .push_chunk(&json!({"choices": [{"delta": {"content": "Hello"}}]}))
            .expect("first chunk emits");
        assert!(first["candidates"][0].get("finishReason").is_none());
        let second = state
            .push_chunk(&json!({"choices": [{"delta": {"content": " world"}}]}))
            .expect("second chunk emits");
        assert!(second["candidates"][0].get("finishReason").is_none());
        let last = state
            .push_chunk(&json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}))
            .expect("terminal chunk emits");
        assert_eq!(last["candidates"][0]["finishReason"], "STOP");
    }

    #[test]
    fn stream_text_chunks_then_finish() {
        let mut state = StreamState::default();
        let first = state.push_chunk(&json!({"choices": [{"delta": {"content": "Hello"}}]}));
        assert_eq!(
            first.as_ref().map(parts).as_deref(),
            Some(vec![json!({"text": "Hello"})].as_slice())
        );

        let second = state.push_chunk(&json!({"choices": [{"delta": {"content": " world"}}]}));
        assert_eq!(
            second.as_ref().map(parts).as_deref(),
            Some(vec![json!({"text": " world"})].as_slice())
        );

        // Usage-only final chunk: nothing to send, but the usage is stored.
        assert!(state.push_chunk(&json!({"choices": [], "usage": {"prompt_tokens": 4, "completion_tokens": 5, "total_tokens": 9}})).is_none());

        let tail = state.finish().expect("finish emits the tail with usage");
        assert_eq!(parts(&tail), Vec::<serde_json::Value>::new());
        assert_eq!(tail["usageMetadata"]["totalTokenCount"], 9);
        assert_eq!(tail["candidates"][0]["finishReason"], "STOP");
        // Already-sent text is not re-emitted.
        assert!(state.finish().is_none());
    }

    #[test]
    fn stream_tool_call_arriving_in_three_fragments() {
        let mut state = StreamState::default();
        assert!(
            state
                .push_chunk(&json!({"choices": [{"delta": {"tool_calls": [
                    {"index": 0, "id": "frag-call", "function": {"name": "run_command"}}
                ]}}]}))
                .is_none()
        );
        assert!(
            state
                .push_chunk(&json!({"choices": [{"delta": {"tool_calls": [
                    {"index": 0, "function": {"arguments": "{\"cmd\""}}
                ]}}]}))
                .is_none()
        );
        assert!(
            state
                .push_chunk(&json!({"choices": [{"delta": {"tool_calls": [
                    {"index": 0, "function": {"arguments": ":\"ls\"}"}}
                ]}}]}))
                .is_none()
        );

        let tail = state
            .push_chunk(&json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}))
            .expect("tool call is emitted at the end");
        assert_eq!(tail["candidates"][0]["finishReason"], "STOP");
        assert_eq!(
            parts(&tail),
            vec![
                json!({"functionCall": {"name": "run_command", "args": {"cmd": "ls"}, "id": "frag-call"}})
            ]
        );
        assert!(
            state.finish().is_none(),
            "terminal chunk already sent the call"
        );
    }

    #[test]
    fn stream_tool_call_emitted_at_finish_when_stream_ends_without_terminal_chunk() {
        let mut state = StreamState::default();
        assert!(state.push_chunk(&json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "id": "call_1", "function": {"name": "search", "arguments": "{\"query\":\"test\"}"}}
        ]}}]})).is_none());
        let tail = state
            .finish()
            .expect("finish emits the accumulated tool call");
        assert_eq!(
            parts(&tail),
            vec![
                json!({"functionCall": {"name": "search", "args": {"query": "test"}, "id": "call_1"}})
            ]
        );
        assert_eq!(tail["candidates"][0]["finishReason"], "STOP");
    }

    #[test]
    fn stream_reasoning_chunk() {
        let mut state = StreamState::default();
        let body = state
            .push_chunk(
                &json!({"choices": [{"delta": {"reasoning_content": "thinking..."}, "index": 0}]}),
            )
            .expect("reasoning delta emits a thought part");
        assert_eq!(
            parts(&body),
            vec![json!({"text": "thinking...", "thought": true})]
        );
        assert!(body["candidates"][0].get("finishReason").is_none());
    }

    #[test]
    fn terminal_reasoning_and_tool_call_in_one_candidate() {
        let mut state = StreamState::default();
        assert!(state.push_chunk(&json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "id": "terminal-reasoning-call", "function": {"name": "lookup", "arguments": "{\"x\":"}}
        ]}}]})).is_none());
        let body = state
            .push_chunk(&json!({"choices": [{"delta": {
            "reasoning_content": "The tool is ready.",
            "tool_calls": [{"index": 0, "function": {"arguments": "1}"}}]
        }, "finish_reason": "tool_calls"}]}))
            .expect("terminal chunk emits reasoning plus tool call");
        assert_eq!(
            parts(&body),
            vec![
                json!({"text": "The tool is ready.", "thought": true}),
                json!({"functionCall": {"name": "lookup", "args": {"x": 1}, "id": "terminal-reasoning-call"}}),
            ]
        );
        assert_eq!(body["candidates"][0]["finishReason"], "STOP");
    }

    #[test]
    fn stop_and_length_terminal_filter_incomplete_tool_calls() {
        let mut state = StreamState::default();
        assert!(
            state
                .push_chunk(&json!({"choices": [{"delta": {"tool_calls": [
                    {"index": 0, "id": "c1", "function": {"name": "read"}}
                ]}}]}))
                .is_none()
        );
        let body = state
            .push_chunk(&json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}))
            .expect("stop terminal emits the body");
        // The incomplete tool call (name but no arguments) is dropped on stop.
        assert_eq!(parts(&body), Vec::<serde_json::Value>::new());
    }

    #[test]
    fn sse_event_exact_output() {
        let body = json!({"a": 1});
        assert_eq!(sse_event(&body), "data: {\"a\":1}\n\n");
        let wrapped = wrap_response(json!({"candidates": []}));
        assert_eq!(wrapped, json!({"response": {"candidates": []}}));
        assert_eq!(
            sse_event(&wrapped),
            "data: {\"response\":{\"candidates\":[]}}\n\n"
        );
    }

    #[test]
    fn unknown_delta_usage_is_stored_without_choices() {
        let mut state = StreamState::default();
        assert!(
            state
                .push_chunk(
                    &json!({"choices": [{"delta": {"content": "x"}}], "usage": {"total_tokens": 1}})
                )
                .is_some()
        );
        let tail = state.finish().expect("finish emits stored usage");
        assert_eq!(tail["usageMetadata"]["totalTokenCount"], 1);
    }
}

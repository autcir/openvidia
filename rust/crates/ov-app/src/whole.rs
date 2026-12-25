//! A whole answer read as a stream. Without streaming a model at work and a dead one look the same until
//! the last word, so the upstream is always asked to stream: the first piece says that the model is
//! alive, and what the client gets is the JSON it asked for.

use axum::http;
use bytes::Bytes;
use ov_protocol::sse::FrameSplitter;
use serde_json::{Map, Value, json};

/// The body to send upstream for a request that wants a whole answer, or `None` when its answer has
/// parts that are not put together here.
pub fn as_stream(body: &[u8]) -> Option<Bytes> {
    let mut payload: Value = serde_json::from_slice(body).ok()?;
    let asked = payload.as_object_mut()?;
    let set = |name: &str| asked.get(name).is_some_and(|v| !v.is_null() && v != false);
    let many = asked.get("n").and_then(Value::as_u64).unwrap_or(1) > 1;
    if many || set("logprobs") || set("audio") || set("modalities") {
        return None;
    }
    asked.insert("stream".into(), json!(true));
    asked.insert("stream_options".into(), json!({"include_usage": true}));
    serde_json::to_vec(&payload).ok().map(Bytes::from)
}

/// Adds a text piece to a field that may not be there yet.
fn append(to: &mut Map<String, Value>, name: &str, piece: &str) {
    match to.get_mut(name) {
        Some(Value::String(text)) => text.push_str(piece),
        _ => {
            to.insert(name.into(), json!(piece));
        }
    }
}

fn add_calls(calls: &mut Vec<(u64, Value)>, pieces: &[Value]) {
    for (place, piece) in pieces.iter().enumerate() {
        let index = piece["index"].as_u64().unwrap_or(place as u64);
        let at = match calls.iter().position(|(i, _)| *i == index) {
            Some(at) => at,
            None => {
                let empty = json!({"id": "", "type": "function", "function": {"name": "", "arguments": ""}});
                calls.push((index, empty));
                calls.len() - 1
            }
        };
        let call = &mut calls[at].1;
        for name in ["id", "type"] {
            if let Some(text) = piece[name].as_str().filter(|text| !text.is_empty()) {
                call[name] = json!(text);
            }
        }
        if let Some(function) = call["function"].as_object_mut() {
            if let Some(text) = piece["function"]["name"].as_str().filter(|t| !t.is_empty()) {
                function.insert("name".into(), json!(text));
            }
            if let Some(text) = piece["function"]["arguments"].as_str() {
                append(function, "arguments", text);
            }
        }
    }
}

/// The completion that the events of a finished stream describe. `None` when they carry an error or no
/// choice at all: that is a broken stream, never an empty answer.
pub fn completion(events: &[u8]) -> Option<Value> {
    let mut answer = Map::new();
    let mut message = Map::new();
    let mut choice = Map::new();
    let mut calls: Vec<(u64, Value)> = Vec::new();
    let mut chosen = false;
    for frame in FrameSplitter::new().push(events).ok()? {
        let Some(data) = frame.data.filter(|data| data != "[DONE]") else {
            continue;
        };
        let event: Value = serde_json::from_str(&data).ok()?;
        let event = event.as_object()?;
        if event.get("error").is_some_and(|error| !error.is_null()) {
            return None;
        }
        for (name, value) in event {
            // The last value wins for the usage, the first one for what names the answer.
            let replace = name == "usage" && !value.is_null();
            if name != "choices" && (replace || !answer.contains_key(name)) {
                answer.insert(name.clone(), value.clone());
            }
        }
        let Some(piece) = event
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(Value::as_object)
        else {
            continue;
        };
        chosen = true;
        for (name, value) in piece {
            if !matches!(name.as_str(), "delta" | "index") && !value.is_null() {
                choice.insert(name.clone(), value.clone());
            }
        }
        for (name, value) in piece
            .get("delta")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            match (name.as_str(), value) {
                ("role", _) | (_, Value::Null) => {}
                ("tool_calls", Value::Array(pieces)) => add_calls(&mut calls, pieces),
                (_, Value::String(text)) => append(&mut message, name, text),
                _ => {
                    message.insert(name.clone(), value.clone());
                }
            }
        }
    }
    if !chosen {
        return None;
    }
    message.insert("role".into(), json!("assistant"));
    if !calls.is_empty() {
        calls.sort_by_key(|(index, _)| *index);
        let calls: Vec<Value> = calls.into_iter().map(|(_, call)| call).collect();
        message.insert("tool_calls".into(), json!(calls));
    }
    let empty = message.get("content").is_none_or(|text| text == "");
    if empty {
        let nothing = if message.contains_key("tool_calls") {
            Value::Null
        } else {
            json!("")
        };
        message.insert("content".into(), nothing);
    }
    choice.insert("index".into(), json!(0));
    choice.insert("message".into(), Value::Object(message));
    choice.entry("finish_reason").or_insert(Value::Null);
    answer.insert("object".into(), json!("chat.completion"));
    answer.insert("choices".into(), json!([choice]));
    Some(Value::Object(answer))
}

/// The same answer as a response of the upstream, for the code that reads whole ones.
pub fn response(answer: &Value) -> Option<reqwest::Response> {
    http::Response::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(Bytes::from(answer.to_string()))
        .ok()
        .map(reqwest::Response::from)
}

/// So far, or at its end, the answer holds nothing but reasoning.
pub fn no_words(answer: &Value) -> bool {
    let message = &answer["choices"][0]["message"];
    let some = |name: &str| message[name].as_str().is_some_and(|text| !text.is_empty());
    !some("content")
        && message.get("tool_calls").is_none()
        && (some("reasoning_content") || some("reasoning"))
}

/// The answer ended at the token limit and holds nothing but reasoning.
pub fn only_thought(answer: &Value) -> bool {
    answer["choices"][0]["finish_reason"] == "length" && no_words(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(list: &[Value]) -> Vec<u8> {
        let mut out: String = list.iter().map(|e| format!("data: {e}\n\n")).collect();
        out.push_str("data: [DONE]\n\n");
        out.into_bytes()
    }

    #[test]
    fn text_reasoning_and_usage_come_back_whole() {
        let answer = completion(&events(&[
            json!({"id": "c1", "object": "chat.completion.chunk", "created": 7, "model": "m", "usage": null,
                   "choices": [{"index": 0, "delta": {"role": "assistant", "content": ""}, "finish_reason": null}]}),
            json!({"id": "c1", "choices": [{"index": 0, "delta": {"reasoning_content": "hm"}}]}),
            json!({"id": "c1", "choices": [{"index": 0, "delta": {"content": "Hé"}}]}),
            json!({"id": "c1", "choices": [{"index": 0, "delta": {"content": "llo"}, "finish_reason": "stop"}]}),
            json!({"id": "c1", "choices": [], "usage": {"completion_tokens": 3}}),
        ]))
        .unwrap();
        assert_eq!(answer["object"], "chat.completion");
        assert_eq!(
            (&answer["id"], &answer["created"]),
            (&json!("c1"), &json!(7))
        );
        assert_eq!(answer["usage"]["completion_tokens"], 3);
        let choice = &answer["choices"][0];
        assert_eq!(choice["finish_reason"], "stop");
        assert_eq!(
            choice["message"],
            json!({"role": "assistant", "content": "Héllo", "reasoning_content": "hm"})
        );
    }

    #[test]
    fn two_tool_calls_are_not_mixed() {
        let call = |index: u64, piece: Value| {
            let mut piece = piece;
            piece["index"] = json!(index);
            json!({"choices": [{"index": 0, "delta": {"tool_calls": [piece]}}]})
        };
        let answer = completion(&events(&[
            call(0, json!({"id": "a", "type": "function", "function": {"name": "read", "arguments": "{\"p\""}})),
            call(1, json!({"id": "b", "type": "function", "function": {"name": "list", "arguments": "{}"}})),
            call(0, json!({"function": {"arguments": ":1}"}})),
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
        ]))
        .unwrap();
        let message = &answer["choices"][0]["message"];
        assert_eq!(message["content"], Value::Null);
        assert_eq!(
            message["tool_calls"][0]["function"],
            json!({"name": "read", "arguments": "{\"p\":1}"})
        );
        assert_eq!(message["tool_calls"][1]["id"], "b");
        assert_eq!(message["tool_calls"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn an_answer_cut_while_it_was_thinking_has_no_words() {
        let ended = |delta: Value, reason: &str| {
            let end = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]});
            let piece = json!({"choices": [{"index": 0, "delta": delta}]});
            only_thought(&completion(&events(&[piece, end])).unwrap())
        };
        let thought = json!({"reasoning_content": "hm"});
        assert!(ended(thought.clone(), "length"));
        assert!(!ended(thought, "stop"));
        assert!(!ended(
            json!({"reasoning_content": "hm", "content": "So"}),
            "length"
        ));
        assert!(!ended(json!({"content": ""}), "length"));
    }

    #[test]
    fn an_error_in_the_stream_is_not_an_answer() {
        assert!(completion(&events(&[json!({"error": {"message": "x"}})])).is_none());
        assert!(completion(&events(&[])).is_none());
        assert!(completion(b"data: {broken\n\ndata: [DONE]\n\n").is_none());
    }

    #[test]
    fn what_cannot_be_put_together_is_asked_whole() {
        assert!(as_stream(br#"{"model": "m", "n": 2}"#).is_none());
        assert!(as_stream(br#"{"model": "m", "logprobs": true}"#).is_none());
        let sent = as_stream(br#"{"model": "m", "stream": false, "logprobs": null}"#).unwrap();
        let sent: Value = serde_json::from_slice(&sent).unwrap();
        assert_eq!(
            (&sent["stream"], &sent["model"]),
            (&json!(true), &json!("m"))
        );
    }
}

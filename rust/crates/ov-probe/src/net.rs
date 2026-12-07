//! The network prober: seven probes per model over an injected [`Transport`].
//!
//! (a) short reply, (b) streaming, (c) forced tool call and tool-result round trip,
//! (d) real context (stepped climb to the first refusal, with a spend cap),
//! (e) maximum output (growing `max_tokens` up to the limit the error declares),
//! (f) vision (a small embedded image), (g) speed (TTFT and tokens per second).
//!
//! Stages (b) and (c) keep the contract of `openvidia/soak.py:113-258` and their failure
//! reasons are the same fixed vocabulary, so `model-validation.json` means what it meant.
//! Nothing here calls the network by itself: the transport is a trait, and the app
//! provides one that goes through the key rotation with the strict-model header.

use std::future::Future;
use std::pin::Pin;

use serde_json::{Value, json};

use crate::proof::{ProbeClass, Proof, class_of_status};
use crate::validation::Outcome;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A request that produced no HTTP answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetError {
    pub timeout: bool,
}

/// One answer. For a streaming request `body` is the whole SSE text.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    /// Set when an alternative provider answered (`x-openvidia-provider`).
    pub provider: Option<String>,
    pub ttft_ms: Option<f64>,
    pub elapsed_ms: f64,
}

pub trait Transport: Send + Sync {
    /// POST one `chat/completions` payload for the model named inside it.
    fn chat(&self, payload: Value) -> BoxFuture<'_, Result<Reply, NetError>>;
}

/// Limits of one probe run.
#[derive(Clone, Debug)]
pub struct ProbeOptions {
    /// Run (d)-(g) after the protocol stages (a)-(c) passed.
    pub extended: bool,
    /// Prompt sizes of the context climb, in tokens.
    pub context_steps: Vec<u64>,
    /// Estimated prompt tokens the whole climb may send.
    pub context_budget_tokens: u64,
    pub output_steps: Vec<u64>,
}

impl Default for ProbeOptions {
    fn default() -> Self {
        Self {
            extended: true,
            context_steps: vec![8_000, 32_000, 128_000, 256_000],
            context_budget_tokens: 200_000,
            output_steps: vec![1_024, 4_096, 16_384, 65_536, 131_072],
        }
    }
}

/// Everything one run established.
#[derive(Clone, Debug)]
pub struct ProbeReport {
    pub model: String,
    /// Class of the first probe that failed, or `Passed`: what the live catalog consumes.
    pub class: ProbeClass,
    /// What `ValidationStore::record` needs.
    pub outcome: Outcome,
    pub proof: Proof,
}

/// A failed stage: the validation vocabulary plus the class for the catalog.
struct Fail {
    reason: Option<&'static str>,
    kind: Option<&'static str>,
    class: ProbeClass,
}

impl Fail {
    fn contract(reason: &'static str) -> Self {
        Self {
            reason: Some(reason),
            kind: None,
            class: ProbeClass::Rejected,
        }
    }

    fn http(status: u16, body: &[u8]) -> Self {
        Self {
            reason: None,
            kind: Some("http_error"),
            class: class_of_status(status, Some(body)),
        }
    }

    fn net(e: NetError) -> Self {
        Self {
            reason: None,
            kind: Some(if e.timeout { "timeout" } else { "http_error" }),
            class: ProbeClass::ProviderFault,
        }
    }
}

const COMMON_MAX_TOKENS: u64 = 128;
const ECHO: &str = "SOAK_OK";
const TOOL_VALUE: &str = "SOAK_TOOL_OK";
/// A 1x1 PNG.
const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn common(model: &str, max_tokens: u64) -> Value {
    json!({
        "model": model,
        "max_tokens": max_tokens,
        "chat_template_kwargs": {"enable_thinking": false},
    })
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(b), Value::Object(e)) = (base.as_object_mut(), extra) {
        for (k, v) in e {
            b.insert(k, v);
        }
    }
    base
}

/// `ModelProfile.normalize_payload` for Mistral (`model_profiles.py:38-52`): no
/// `tool_choice` once a tool message is present.
fn normalize(model: &str, mut payload: Value) -> Value {
    if model.to_lowercase().contains("mistral") {
        let has_tool = payload
            .get("messages")
            .and_then(Value::as_array)
            .is_some_and(|m| {
                m.iter()
                    .any(|x| x.get("role").and_then(Value::as_str) == Some("tool"))
            });
        if has_tool {
            if let Some(o) = payload.as_object_mut() {
                o.remove("tool_choice");
            }
        }
    }
    payload
}

fn json_body(r: &Reply) -> Result<Value, Fail> {
    match serde_json::from_slice::<Value>(&r.body) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err(Fail::contract("invalid_response")),
    }
}

/// `_response_message` (`soak.py:98-110`).
fn message_of(r: &Reply) -> Result<Value, Fail> {
    if r.provider.is_some() {
        return Err(Fail::contract("provider_fallback"));
    }
    let v = json_body(r)?;
    let message = v
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .filter(|c| c.is_object())
        .and_then(|c| c.get("message"))
        .filter(|m| m.is_object())
        .cloned()
        .ok_or_else(|| Fail::contract("invalid_response"))?;
    match message.get("content") {
        None | Some(Value::Null) | Some(Value::String(_)) => Ok(message),
        _ => Err(Fail::contract("invalid_response")),
    }
}

async fn call(t: &dyn Transport, payload: Value) -> Result<Reply, Fail> {
    let r = t.chat(payload).await.map_err(Fail::net)?;
    if r.status != 200 {
        return Err(Fail::http(r.status, &r.body));
    }
    Ok(r)
}

/// What the SSE text of a stream said.
#[derive(Debug, Default, PartialEq)]
pub struct Sse {
    pub content: String,
    pub done: bool,
    pub chunks: u64,
    pub completion_tokens: Option<u64>,
}

/// The streaming contract of `soak.py:145-174`.
pub fn parse_sse(text: &str) -> Result<Sse, &'static str> {
    let mut out = Sse::default();
    for line in text.lines() {
        if line == "data: [DONE]" || line == "data:[DONE]" {
            out.done = true;
            break;
        }
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let event: Value = serde_json::from_str(data.trim()).map_err(|_| "invalid_response")?;
        let Value::Object(event) = event else {
            return Err("invalid_response");
        };
        if event.contains_key("error") {
            return Err("stream_error");
        }
        if let Some(n) = event
            .get("usage")
            .and_then(|u| u.get("completion_tokens"))
            .and_then(Value::as_u64)
        {
            out.completion_tokens = Some(n);
        }
        match event.get("choices") {
            None => {}
            Some(Value::Array(choices)) => {
                for c in choices {
                    let Some(delta) = c.get("delta").filter(|d| d.is_object()) else {
                        return Err("invalid_response");
                    };
                    match delta.get("content") {
                        None | Some(Value::Null) => {}
                        Some(Value::String(s)) => {
                            if !s.is_empty() {
                                out.chunks += 1;
                            }
                            out.content.push_str(s);
                        }
                        Some(_) => return Err("invalid_response"),
                    }
                }
            }
            Some(_) => return Err("invalid_response"),
        }
    }
    Ok(out)
}

fn first_number_after(text: &str, keywords: &[&str], skip: u64) -> Option<u64> {
    let lower = text.to_lowercase();
    let start = keywords.iter().filter_map(|k| lower.find(k)).min()?;
    let tail: String = lower[start..].chars().take(240).collect();
    let mut digits = String::new();
    let mut found = None;
    for c in tail.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            digits.push(c);
        } else if c == ',' && !digits.is_empty() {
            continue;
        } else {
            if digits.len() >= 3 {
                if let Ok(n) = digits.parse::<u64>() {
                    if n != skip {
                        found = Some(n);
                        break;
                    }
                }
            }
            digits.clear();
        }
    }
    found
}

/// The limit a refusal declares ("maximum context length is 131072 tokens").
pub fn declared_context(body: &[u8], asked: u64) -> Option<u64> {
    let text = String::from_utf8_lossy(body);
    first_number_after(
        &text,
        &[
            "maximum context length",
            "context length",
            "context window",
            "max_model_len",
            "max_seq_len",
        ],
        asked,
    )
}

/// The output limit a refusal declares ("supports at most 8192 completion tokens").
pub fn declared_output(body: &[u8], asked: u64) -> Option<u64> {
    let text = String::from_utf8_lossy(body);
    first_number_after(
        &text,
        &[
            "at most",
            "maximum output",
            "max_completion_tokens",
            "max_tokens",
            "output tokens",
        ],
        asked,
    )
}

async fn stage_reply(t: &dyn Transport, model: &str) -> Result<(), Fail> {
    let payload = normalize(
        model,
        with(
            common(model, COMMON_MAX_TOKENS),
            json!({"messages": [{"role": "user", "content": format!("Reply exactly {ECHO}.")}]}),
        ),
    );
    let r = call(t, payload).await?;
    let m = message_of(&r)?;
    let text = m.get("content").and_then(Value::as_str).unwrap_or("");
    // A reasoning model may answer with an empty content and a tool-less reasoning field: that
    // is still an answer, but an entirely empty message is not.
    if text.trim().is_empty()
        && m.get("reasoning_content").is_none()
        && m.get("reasoning").is_none()
    {
        return Err(Fail::contract("invalid_response"));
    }
    Ok(())
}

struct Streamed {
    ttft_ms: Option<f64>,
    elapsed_ms: f64,
    sse: Sse,
}

async fn stage_stream(t: &dyn Transport, model: &str) -> Result<Streamed, Fail> {
    let payload = normalize(
        model,
        with(
            common(model, COMMON_MAX_TOKENS),
            json!({
                "stream": true,
                "stream_options": {"include_usage": true},
                "messages": [{"role": "user", "content": format!("Reply exactly {ECHO}.")}]
            }),
        ),
    );
    let r = call(t, payload).await?;
    if r.provider.is_some() {
        return Err(Fail::contract("provider_fallback"));
    }
    let sse = parse_sse(&String::from_utf8_lossy(&r.body)).map_err(Fail::contract)?;
    if !sse.done || sse.content.trim() != ECHO {
        return Err(Fail::contract("stream_contract"));
    }
    Ok(Streamed {
        ttft_ms: r.ttft_ms,
        elapsed_ms: r.elapsed_ms,
        sse,
    })
}

fn echo_tool() -> Value {
    json!([{
        "type": "function",
        "function": {
            "name": "soak_echo",
            "description": "Return the supplied probe value",
            "parameters": {
                "type": "object",
                "properties": {"value": {"type": "string", "enum": [TOOL_VALUE]}},
                "required": ["value"],
                "additionalProperties": false
            }
        }
    }])
}

/// Stage (c) in two requests, as `soak.py:176-256`. Returns whether the call part passed
/// before a failure, so the report can say which half broke.
async fn stage_tools(t: &dyn Transport, model: &str) -> (bool, Result<(), Fail>) {
    let mut messages = vec![json!({
        "role": "user",
        "content": format!("Call soak_echo with value {TOOL_VALUE}. After its result, reply exactly {TOOL_VALUE}.")
    })];
    let first = normalize(
        model,
        with(
            common(model, COMMON_MAX_TOKENS),
            json!({"messages": messages, "tools": echo_tool(), "tool_choice": "required"}),
        ),
    );
    let call_part = async {
        let r = call(t, first).await?;
        let message = message_of(&r)?;
        let calls = match message.get("tool_calls") {
            Some(Value::Array(c)) if (1..=16).contains(&c.len()) => c.clone(),
            _ => return Err(Fail::contract("tool_call_count")),
        };
        let mut ids: Vec<String> = Vec::new();
        for c in &calls {
            let id = c
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| Fail::contract("tool_call_id"))?;
            if ids.iter().any(|x| x == id) {
                return Err(Fail::contract("tool_call_id"));
            }
            ids.push(id.to_string());
            let f = c.get("function").filter(|f| f.is_object());
            if c.get("type").and_then(Value::as_str) != Some("function")
                || f.and_then(|f| f.get("name")).and_then(Value::as_str) != Some("soak_echo")
            {
                return Err(Fail::contract("tool_call_name"));
            }
            let args = f
                .and_then(|f| f.get("arguments"))
                .and_then(Value::as_str)
                .and_then(|a| serde_json::from_str::<Value>(a).ok());
            if args != Some(json!({"value": TOOL_VALUE})) {
                return Err(Fail::contract("tool_arguments"));
            }
        }
        Ok((message, calls, ids))
    };
    let (message, calls, ids) = match call_part.await {
        Ok(x) => x,
        Err(f) => return (false, Err(f)),
    };
    messages.push(json!({
        "role": "assistant",
        "content": message.get("content").and_then(Value::as_str).unwrap_or(""),
        "tool_calls": calls,
    }));
    for id in ids {
        messages.push(json!({"role": "tool", "tool_call_id": id, "content": TOOL_VALUE}));
    }
    let second = normalize(
        model,
        with(
            common(model, COMMON_MAX_TOKENS),
            json!({"messages": messages, "tools": echo_tool(), "tool_choice": "none"}),
        ),
    );
    let result = async {
        let r = call(t, second).await?;
        let m = message_of(&r)?;
        if m.get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            != TOOL_VALUE
        {
            return Err(Fail::contract("tool_result_contract"));
        }
        Ok(())
    };
    (true, result.await)
}

/// Stepped climb to the first refusal: the largest prompt accepted (the provider's own
/// `prompt_tokens` count when it gives one) or the limit a refusal declares.
async fn climb_context(t: &dyn Transport, model: &str, opts: &ProbeOptions) -> Option<u64> {
    let mut best: Option<u64> = None;
    let mut spent = 0u64;
    for step in &opts.context_steps {
        if spent + step > opts.context_budget_tokens {
            break;
        }
        spent += step;
        let filler = "data ".repeat((*step as usize).saturating_mul(4) / 5);
        let payload = with(
            common(model, 1),
            json!({"messages": [{"role": "user", "content": format!("{filler}\nReply OK.")}]}),
        );
        match t.chat(payload).await {
            Ok(r) if r.status == 200 => {
                let counted = json_body(&r)
                    .ok()
                    .and_then(|v| v.get("usage")?.get("prompt_tokens")?.as_u64());
                best = Some(best.unwrap_or(0).max(counted.unwrap_or(*step)));
            }
            Ok(r)
                if matches!(
                    class_of_status(r.status, Some(&r.body)),
                    ProbeClass::Rejected | ProbeClass::NotServed
                ) =>
            {
                if let Some(d) = declared_context(&r.body, *step) {
                    best = Some(best.unwrap_or(0).max(d));
                }
                break;
            }
            _ => break,
        }
    }
    best
}

async fn climb_output(t: &dyn Transport, model: &str, opts: &ProbeOptions) -> Option<u64> {
    let mut best: Option<u64> = None;
    for step in &opts.output_steps {
        let payload = with(
            common(model, *step),
            json!({"messages": [{"role": "user", "content": "Reply OK."}]}),
        );
        match t.chat(payload).await {
            Ok(r) if r.status == 200 => best = Some(*step),
            Ok(r)
                if matches!(
                    class_of_status(r.status, Some(&r.body)),
                    ProbeClass::Rejected | ProbeClass::NotServed
                ) =>
            {
                // A declared limit at or above what was asked cannot be the reason for the refusal.
                if let Some(d) = declared_output(&r.body, *step).filter(|d| d < step) {
                    best = Some(best.unwrap_or(0).max(d));
                }
                break;
            }
            _ => break,
        }
    }
    best
}

async fn probe_vision(t: &dyn Transport, model: &str) -> Option<bool> {
    let payload = with(
        common(model, 16),
        json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "Describe this image in one word."},
            {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{PNG_1X1}")}}
        ]}]}),
    );
    match t.chat(payload).await {
        Ok(r) if r.status == 200 => message_of(&r).ok().map(|_| true),
        Ok(r) if matches!(r.status, 400 | 415 | 422) => Some(false),
        _ => None,
    }
}

fn speed(s: &Streamed) -> Option<f64> {
    let tokens = s.sse.completion_tokens.unwrap_or(s.sse.chunks);
    let ttft = s.ttft_ms?;
    let span = s.elapsed_ms - ttft;
    (tokens >= 2 && span > 0.0).then(|| tokens as f64 / (span / 1000.0))
}

/// Run the probes for one model. `now` is the unix time stamped into the proof.
pub async fn probe_model(
    t: &dyn Transport,
    model: &str,
    opts: &ProbeOptions,
    now: u64,
) -> ProbeReport {
    let mut proof = Proof {
        checked_at: now,
        ..Proof::default()
    };
    let mut outcome = Outcome::default();
    let finish = |class: ProbeClass, fail: Option<Fail>, mut outcome: Outcome, proof: Proof| {
        if let Some(f) = fail {
            outcome.reason = f.reason.map(str::to_string);
            outcome.error_kind = f.kind.map(str::to_string);
        }
        ProbeReport {
            model: model.to_string(),
            class,
            outcome,
            proof,
        }
    };

    if let Err(f) = stage_reply(t, model).await {
        proof.reply = Some(false);
        let class = f.class;
        return finish(class, Some(f), outcome, proof);
    }
    proof.reply = Some(true);

    // After a passed reply the model is served: a failed protocol stage says what it cannot do
    // (no streaming, no tools), not that it should leave the catalog. A provider fault stays one.
    let after_reply = |class: ProbeClass| {
        if class == ProbeClass::Rejected {
            ProbeClass::Passed
        } else {
            class
        }
    };

    match stage_stream(t, model).await {
        Ok(s) => {
            proof.streaming = Some(true);
            outcome.stream = true;
            proof.ttft_ms = s.ttft_ms;
            proof.tokens_per_s = speed(&s);
        }
        Err(f) => {
            proof.streaming = Some(false);
            let class = after_reply(f.class);
            return finish(class, Some(f), outcome, proof);
        }
    }

    let (call_ok, tools) = stage_tools(t, model).await;
    outcome.tool_call = call_ok;
    match tools {
        Ok(()) => {
            outcome.tool_result = true;
            outcome.ok = true;
            proof.tools = Some(true);
        }
        Err(f) => {
            proof.tools = Some(false);
            let class = after_reply(f.class);
            return finish(class, Some(f), outcome, proof);
        }
    }

    if opts.extended {
        proof.context_tokens = climb_context(t, model, opts).await;
        proof.max_output_tokens = climb_output(t, model, opts).await;
        proof.vision = probe_vision(t, model).await;
    }
    finish(ProbeClass::Passed, None, outcome, proof)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mock<F>(F);

    impl<F: Fn(&Value) -> Result<Reply, NetError> + Send + Sync> Transport for Mock<F> {
        fn chat(&self, payload: Value) -> BoxFuture<'_, Result<Reply, NetError>> {
            Box::pin(async move { (self.0)(&payload) })
        }
    }

    fn reply(status: u16, body: Value) -> Result<Reply, NetError> {
        Ok(Reply {
            status,
            body: body.to_string().into_bytes(),
            elapsed_ms: 1000.0,
            ..Reply::default()
        })
    }

    fn message(content: &str) -> Value {
        json!({"choices": [{"message": {"role": "assistant", "content": content}}]})
    }

    fn tool_message() -> Value {
        json!({"choices": [{"message": {"role": "assistant", "content": null, "tool_calls": [
            {"id": "call_1", "type": "function",
             "function": {"name": "soak_echo", "arguments": "{\"value\": \"SOAK_TOOL_OK\"}"}}]}}]})
    }

    fn sse(content: &str) -> Result<Reply, NetError> {
        let text = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"delta": {"content": content}}]}),
            json!({"choices": [], "usage": {"completion_tokens": 21}})
        );
        Ok(Reply {
            status: 200,
            body: text.into_bytes(),
            ttft_ms: Some(200.0),
            elapsed_ms: 1200.0,
            ..Reply::default()
        })
    }

    /// A model that behaves: soak.py:113-258.
    fn healthy(p: &Value) -> Result<Reply, NetError> {
        if p.get("stream") == Some(&json!(true)) {
            return sse("SOAK_OK");
        }
        match p.get("tool_choice").and_then(Value::as_str) {
            Some("required") => return reply(200, tool_message()),
            Some("none") => return reply(200, message("SOAK_TOOL_OK")),
            _ => {}
        }
        let max = p.get("max_tokens").and_then(Value::as_u64).unwrap_or(0);
        let has_image = p.to_string().contains("image_url");
        if has_image || max > 1 {
            return reply(200, message("SOAK_OK"));
        }
        let mut body = message("OK");
        body["usage"] = json!({"prompt_tokens": 1234});
        reply(200, body)
    }

    async fn run(t: &dyn Transport, model: &str) -> ProbeReport {
        probe_model(t, model, &ProbeOptions::default(), 1000).await
    }

    // soak.py:113-258 — all stages pass, and the extended proof is filled in.
    #[tokio::test]
    async fn a_healthy_model_passes_everything() {
        let r = run(&Mock(healthy), "a/b").await;
        assert_eq!(r.class, ProbeClass::Passed);
        assert!(r.outcome.ok && r.outcome.stream && r.outcome.tool_call && r.outcome.tool_result);
        assert_eq!(r.proof.reply, Some(true));
        assert_eq!(r.proof.streaming, Some(true));
        assert_eq!(r.proof.tools, Some(true));
        assert_eq!(r.proof.vision, Some(true));
        assert_eq!(r.proof.ttft_ms, Some(200.0));
        // 21 tokens in (1200 - 200) ms.
        assert_eq!(r.proof.tokens_per_s, Some(21.0));
        assert_eq!(r.proof.context_tokens, Some(1234));
        assert_eq!(r.proof.max_output_tokens, Some(131_072));
    }

    // proof.rs BENCH, the 6 Dec burst: 404 → not served, 400 → rejected, 503 → provider
    // fault; none of the three is a circuit signal for the catalog beyond its class.
    #[tokio::test]
    async fn the_bench_burst_is_classified() {
        for (model, status) in crate::proof::tests::BENCH {
            let t = Mock(move |p: &Value| {
                if status == 200 {
                    healthy(p)
                } else {
                    reply(status, json!({"detail": "x"}))
                }
            });
            let r = run(&t, model).await;
            let want = class_of_status(status, None);
            assert_eq!(r.class, want, "{model}");
            assert_eq!(r.outcome.ok, status == 200, "{model}");
        }
    }

    // soak.py:173-174 — the stream must end with [DONE] and say exactly SOAK_OK.
    #[tokio::test]
    async fn a_wrong_stream_is_a_contract_failure_but_the_model_stays_served() {
        let t = Mock(|p: &Value| {
            if p.get("stream") == Some(&json!(true)) {
                sse("something else")
            } else {
                healthy(p)
            }
        });
        let r = run(&t, "a/b").await;
        assert_eq!(r.outcome.reason.as_deref(), Some("stream_contract"));
        assert!(!r.outcome.stream && !r.outcome.ok);
        assert_eq!(r.class, ProbeClass::Passed);
        assert_eq!(r.proof.streaming, Some(false));
    }

    // soak.py:207-208 — no tool call at all.
    #[tokio::test]
    async fn no_tool_call_is_reported_as_such() {
        let t = Mock(|p: &Value| {
            if p.get("tool_choice").and_then(Value::as_str) == Some("required") {
                reply(200, message("I will not call it"))
            } else {
                healthy(p)
            }
        });
        let r = run(&t, "a/b").await;
        assert_eq!(r.outcome.reason.as_deref(), Some("tool_call_count"));
        assert!(r.outcome.stream && !r.outcome.tool_call);
    }

    // soak.py:225-230 — wrong tool arguments.
    #[tokio::test]
    async fn wrong_arguments_are_refused() {
        let t = Mock(|p: &Value| {
            if p.get("tool_choice").and_then(Value::as_str) == Some("required") {
                let mut v = tool_message();
                v["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"] =
                    json!("{\"value\": \"other\"}");
                reply(200, v)
            } else {
                healthy(p)
            }
        });
        let r = run(&t, "a/b").await;
        assert_eq!(r.outcome.reason.as_deref(), Some("tool_arguments"));
    }

    // soak.py:249 — the tool-result turn must come back as SOAK_TOOL_OK.
    #[tokio::test]
    async fn the_tool_result_round_trip_is_checked() {
        let t = Mock(|p: &Value| {
            if p.get("tool_choice").and_then(Value::as_str) == Some("none") {
                reply(200, message("nothing useful"))
            } else {
                healthy(p)
            }
        });
        let r = run(&t, "a/b").await;
        assert_eq!(r.outcome.reason.as_deref(), Some("tool_result_contract"));
        assert!(r.outcome.tool_call && !r.outcome.tool_result);
    }

    // soak.py:92-95 — an answer from an alternative provider proves nothing about the model.
    #[tokio::test]
    async fn a_provider_fallback_answer_is_not_proof() {
        let t = Mock(|p: &Value| {
            let mut r = healthy(p)?;
            r.provider = Some("other".into());
            Ok(r)
        });
        let r = run(&t, "a/b").await;
        assert_eq!(r.outcome.reason.as_deref(), Some("provider_fallback"));
        assert!(!r.outcome.ok);
    }

    // model_validation.py:121-131 — a timeout is a provider fault with the `timeout` reason.
    #[tokio::test]
    async fn a_timeout_is_a_provider_fault() {
        let t = Mock(|_: &Value| Err(NetError { timeout: true }));
        let r = run(&t, "a/b").await;
        assert_eq!(r.class, ProbeClass::ProviderFault);
        assert_eq!(r.outcome.error_kind.as_deref(), Some("timeout"));
    }

    // Context climb: the provider's own refusal declares the limit.
    #[tokio::test]
    async fn context_climb_stops_at_the_declared_limit() {
        let t = Mock(|p: &Value| {
            let chars = p.to_string().len();
            if p.get("max_tokens") == Some(&json!(1)) && chars > 100_000 {
                return reply(
                    400,
                    json!({"error": {"message": "This model's maximum context length is 65536 tokens. However, you requested 140000 tokens"}}),
                );
            }
            healthy(p)
        });
        let r = run(&t, "a/b").await;
        assert_eq!(r.proof.context_tokens, Some(65_536));
    }

    // The climb never sends more than its budget.
    #[tokio::test]
    async fn context_climb_respects_the_spend_cap() {
        let t = Mock(healthy);
        let opts = ProbeOptions {
            context_budget_tokens: 10_000,
            ..ProbeOptions::default()
        };
        let r = probe_model(&t, "a/b", &opts, 1).await;
        // Only the 8000 step fits: the provider's count (1234) is the proof.
        assert_eq!(r.proof.context_tokens, Some(1234));
    }

    // Output climb: refusal above the model's cap declares it.
    #[tokio::test]
    async fn output_climb_reads_the_declared_cap() {
        let t = Mock(|p: &Value| {
            let max = p.get("max_tokens").and_then(Value::as_u64).unwrap_or(0);
            if max > 8_192 && p.get("stream").is_none() && p.get("tools").is_none() {
                return reply(
                    400,
                    json!({"detail": "max_tokens is too large. This model supports at most 8192 completion tokens"}),
                );
            }
            healthy(p)
        });
        let r = run(&t, "a/b").await;
        assert_eq!(r.proof.max_output_tokens, Some(8_192));
    }

    // Vision: a refusal of the image is "no", a fault is "unknown".
    #[tokio::test]
    async fn vision_no_and_unknown() {
        let no = Mock(|p: &Value| {
            if p.to_string().contains("image_url") {
                reply(400, json!({"detail": "images not supported"}))
            } else {
                healthy(p)
            }
        });
        assert_eq!(run(&no, "a/b").await.proof.vision, Some(false));
        let unknown = Mock(|p: &Value| {
            if p.to_string().contains("image_url") {
                reply(503, json!({}))
            } else {
                healthy(p)
            }
        });
        assert_eq!(run(&unknown, "a/b").await.proof.vision, None);
    }

    // model_profiles.py:38-52 — Mistral gets no tool_choice on the tool-result turn.
    #[test]
    fn mistral_loses_tool_choice_after_a_tool_message() {
        let p = normalize(
            "mistralai/mistral-large",
            json!({"model": "mistralai/mistral-large", "tool_choice": "none",
                   "messages": [{"role": "tool", "content": "x"}]}),
        );
        assert!(p.get("tool_choice").is_none());
        let q = normalize(
            "a/b",
            json!({"tool_choice": "none", "messages": [{"role": "tool"}]}),
        );
        assert!(q.get("tool_choice").is_some());
    }

    #[test]
    fn sse_contract() {
        let ok =
            parse_sse("data: {\"choices\":[{\"delta\":{\"content\":\"A\"}}]}\n\ndata: [DONE]\n")
                .unwrap();
        assert!(ok.done && ok.content == "A");
        assert_eq!(parse_sse("data: {\"error\":{}}\n"), Err("stream_error"));
        assert_eq!(parse_sse("data: nope\n"), Err("invalid_response"));
        assert_eq!(
            parse_sse("data: {\"choices\":[{\"delta\":5}]}\n"),
            Err("invalid_response")
        );
    }

    #[test]
    fn declared_limits_are_read_and_the_asked_number_is_skipped() {
        let c = br#"{"message": "maximum context length is 131072 tokens, you requested 140000"}"#;
        assert_eq!(declared_context(c, 140_000), Some(131_072));
        let o = br#"max_tokens is too large: 200000. This model supports at most 8192 completion tokens"#;
        assert_eq!(declared_output(o, 200_000), Some(8_192));
        assert_eq!(declared_output(b"nothing here", 10), None);
    }
}

---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-protocol
file:
  - rust/crates/ov-protocol/src/cloudcode_response.rs
  - rust/crates/ov-protocol/src/lib.rs
---
GOAL: `ov_protocol::cloudcode_response` turns OpenAI `chat/completions` answers (whole or streamed chunks) into the Gemini-style answers that
Antigravity's backend ("Cloud Code") expects, wrapped in its `{"response": ...}` envelope. Pure functions and a small state struct, fully tested.

CONTEXT: reference TypeScript in `docs/antigravity/reference/` (read-only, not to be committed). Port `mapOpenAIToGemini` (openai.ts ~line 453) and
`mapOpenAIChunkToGemini` (openai.ts ~line 562) from `docs/antigravity/reference/proxy/translators/openai.ts`, plus the helpers they call. The TypeScript keeps
streaming state in a global map; in Rust the state lives in a struct that the caller owns. Rust style to copy: `rust/crates/ov-protocol/src/responses.rs`
(chat answers -> Responses events, same kind of job). Do NOT port: the native tool renaming (`translateToolCallToNative`, `normalizeToolArgs`, `toolSchemas`), the
reasoning replay cache, image output. Tool calls are copied as `functionCall` parts with the OpenAI names and arguments unchanged (a later job adds the renaming).

STEPS:
1. Read both TypeScript functions and their tests under `docs/antigravity/reference/tests/` (grep for `mapOpenAIToGemini`, `mapOpenAIChunkToGemini`, `finishReason`, `usageMetadata`).
2. Create `rust/crates/ov-protocol/src/cloudcode_response.rs` with:
   ```rust
   /// Whole chat answer -> Gemini response body (`candidates`, `usageMetadata`, `modelVersion`).
   pub fn openai_to_gemini(res: &Value, model: &str) -> Value
   /// `{"response": inner}` (add `traceId` only if the reference tests show one).
   pub fn wrap_response(inner: Value) -> Value
   #[derive(Default)]
   pub struct StreamState { /* accumulated text, reasoning, tool calls by index, finished flag */ }
   impl StreamState {
       /// One parsed chat chunk -> zero or one Gemini response body to send. Reasoning deltas become `{"text":..,"thought":true}` parts.
       pub fn push_chunk(&mut self, chunk: &Value) -> Option<Value>
       /// Chat `[DONE]`: the final body with the full tool calls and the usage, if not already sent.
       pub fn finish(&mut self) -> Option<Value>
   }
   /// One Server-Sent Event line pair: `data: <json>\n\n`.
   pub fn sse_event(body: &Value) -> String
   ```
   Map `finish_reason`: `stop` -> `STOP`, `length` -> `MAX_TOKENS`, `tool_calls` -> `STOP`, anything else -> `OTHER`. Map `usage` to
   `usageMetadata` (`promptTokenCount`, `candidatesTokenCount`, `totalTokenCount`). Never panic on missing fields.
3. Add `pub mod cloudcode_response;` to `lib.rs` after `cloudcode_request` (alphabetical).
4. Tests in the same file, built from the reference tests: a plain text answer; an answer with a tool call; usage mapping; every finish reason;
   a stream of text chunks ending with `finish`; a stream where a tool call arrives in 3 fragments (name, then two argument pieces) and is emitted whole at the end;
   a reasoning chunk; `sse_event` exact output; empty `choices`.
5. From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-protocol --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-protocol --locked --offline`. Fix until all three are green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate in any `Cargo.toml`; only the two files named above changed.

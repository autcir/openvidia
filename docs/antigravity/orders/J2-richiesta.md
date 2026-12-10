---
modello: nvidia/nemotron-3-ultra-550b-a55b
cargo: -p ov-protocol
file:
  - rust/crates/ov-protocol/src/cloudcode_request.rs
  - rust/crates/ov-protocol/src/lib.rs
---
GOAL: `ov_protocol::cloudcode_request` turns an Antigravity "Cloud Code" generation request (Gemini-style JSON) into an OpenAI
`chat/completions` request body. Pure functions, fully tested. Streaming and the response side are NOT part of this job.

CONTEXT: reference TypeScript in `docs/antigravity/reference/` (read-only, not to be committed). The function to port is `mapGeminiToOpenAI`
in `docs/antigravity/reference/proxy/translators/openai.ts` (line ~262) with its helpers in the same file and in `translators/utils.ts`.
The envelope unwrapping is in `docs/antigravity/reference/proxy/customRequest.ts`. Rust style to copy: `rust/crates/ov-protocol/src/messages.rs`
(Anthropic -> chat translation: same job, other input dialect). Do NOT port: the stateful native-tool renaming (`translatedToolCalls`,
`translateToolCallToNative`), reasoning replay, subagent routing, Google-specific mapping. Those come in later jobs.

STEPS:
1. Read `mapGeminiToOpenAI` and the helpers it calls (`mapUserContentParts`, `mapAssistantMessage`, `compactContent`, the tools mapping just above it,
   and the generation parameters), and the existing tests under `docs/antigravity/reference/tests/` that mention `mapGeminiToOpenAI` or `systemInstruction`.
2. Create `rust/crates/ov-protocol/src/cloudcode_request.rs`:
   ```rust
   /// `{"project":..,"model":..,"request":{..}}` -> (model, inner request). None when the shape is wrong.
   pub fn unwrap_envelope(envelope: &Value) -> Option<(String, &Value)>
   /// Gemini request body -> OpenAI chat body for `model`. Err(message) for input we refuse (for example an unsupported part type).
   pub fn gemini_to_openai(body: &Value, model: &str, stream: bool) -> Result<Value, String>
   ```
   Behaviour to keep from the TypeScript: `systemInstruction.parts[].text` joined into one `system` message; `contents[]` with role `user`/`model` mapped to
   `user`/`assistant`; a `model` turn with `functionCall` parts becomes an assistant message with `tool_calls`; `functionResponse` parts become
   `tool` messages (same `tool_call_id` as the call, matched by function name in order); `inlineData` images become `image_url` data URLs;
   `tools[].functionDeclarations[]` become `tools` of type `function` (parameters kept as JSON schema); `generationConfig.temperature`, `topP`,
   `maxOutputTokens` (-> `max_tokens`), `stopSequences` (-> `stop`) are copied when present; `"stream": true` and `stream_options.include_usage = true` when `stream`.
   Parts with `thought: true` are dropped. Call ids: when a `functionCall` has no `id`, use `call_<n>` where n counts calls from 0 across the request
   (no random numbers, no new dependencies).
3. Add `pub mod cloudcode_request;` to `lib.rs` after `cloudcode` (keep alphabetical order).
4. Tests in the same file (`#[cfg(test)] mod tests`, `serde_json::json!` fixtures, copy shapes from the reference tests): system + user text;
   a full tool round trip (user -> model functionCall -> user functionResponse) giving assistant `tool_calls` then a `tool` message with the same id;
   an image part; tools mapping; generationConfig mapping; `stream` flag; a refused part type; `unwrap_envelope` good and bad input.
5. From `rust/`: `cargo fmt --all`, then `cargo clippy -p ov-protocol --all-targets --locked --offline -- -D warnings`, then
   `cargo test -p ov-protocol --locked --offline`. Fix until all three are green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate in any `Cargo.toml`; only the two files named above changed.

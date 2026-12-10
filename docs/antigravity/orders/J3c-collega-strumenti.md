---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-protocol
file:
  - rust/crates/ov-protocol/src/cloudcode_request.rs
  - rust/crates/ov-protocol/src/cloudcode_response.rs
---
GOAL: the request and response translators use the tool helpers of `cloudcode_tools`: tool declarations are cleaned on the way out, and returned tool-call arguments are normalised
against the declared schemas on the way back. Existing public functions keep working for old callers.

STEPS:
1. Read `rust/crates/ov-protocol/src/cloudcode_tools.rs` (`collect_tool_schemas`, `normalize_tool_schema`, `normalize_tool_args`), `cloudcode_request.rs` (`gemini_to_openai`, the part that builds `tools`)
   and `cloudcode_response.rs` (`openai_to_gemini`, `StreamState`, where `functionCall` parts are built).
2. In `cloudcode_request.rs`: every tool `parameters` schema goes through `normalize_tool_schema` before it is put in the OpenAI `tools` array. Add a test where a declaration has upper-case types and the output has lower-case.
3. In `cloudcode_response.rs`: add `pub fn openai_to_gemini_with(res: &Value, model: &str, schemas: &BTreeMap<String, Value>) -> Value` (the old `openai_to_gemini` calls it with an empty map)
   and `StreamState::with_schemas(schemas: BTreeMap<String, Value>) -> StreamState`; every `functionCall.args` is passed through `normalize_tool_args` (whole answer and streamed tool calls at emit time).
   Add tests: a number returned as a string becomes a number for a declared `number` property (whole and streamed).
4. From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-protocol --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-protocol --locked --offline`. Fix until green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate; only the two files named above changed; all earlier tests of those files still pass.

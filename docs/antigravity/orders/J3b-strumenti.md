---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-protocol
file:
  - rust/crates/ov-protocol/src/cloudcode_tools.rs
  - rust/crates/ov-protocol/src/lib.rs
---
GOAL: `ov_protocol::cloudcode_tools` cleans the tool declarations that Antigravity sends so an OpenAI-style model accepts them, and normalises the
arguments of the tool calls a model returns, using the declared schemas. Pure functions, fully tested. Wiring into the request/response modules is a later job.

CONTEXT: reference TypeScript in `docs/antigravity/reference/` (read-only, not to be committed): `proxy/translators/utils.ts` functions `collectToolSchemas`
(line ~60), `normalizeToolArgs` (~327), `normalizeToolSchema` (~453), `fixParamTypes` (~466). NOTE: when tool declarations are present the reference does NOT rename tools
(`translateToolCallToNative` returns the call unchanged if `schemas` is given), so do NOT port `translateToolCallToNative`, `formatTranslatedResponse` or any of the
`run_command` -> `list_dir`/`view_file` rewriting. Existing tests: `docs/antigravity/reference/tests/utils.test.ts`, `artifact-metadata.test.ts`. Rust style: see
`rust/crates/ov-protocol/src/messages.rs` and the other `cloudcode*.rs` files (`serde_json::Value`, plain functions, tests at the bottom).

STEPS:
1. Read the four functions above and the tests in `utils.test.ts` that call them.
2. Create `rust/crates/ov-protocol/src/cloudcode_tools.rs`:
   ```rust
   /// Declarations of one request: tool name -> its `parameters` schema (from `tools[].functionDeclarations[]`).
   pub fn collect_tool_schemas(body: &Value) -> BTreeMap<String, Value>
   /// Cleans a JSON schema for OpenAI-style providers (same rules as the TypeScript `normalizeToolSchema` and `fixParamTypes`, for example upper-case
   /// type names such as "STRING" become "string", unsupported keywords are dropped).
   pub fn normalize_tool_schema(schema: &Value) -> Value
   /// Arguments of a returned tool call, coerced to the declared schema (same rules as `normalizeToolArgs`). Unknown tools: arguments unchanged.
   pub fn normalize_tool_args(name: &str, args: &Value, schemas: &BTreeMap<String, Value>) -> Value
   ```
   Use `std::collections::BTreeMap` and `serde_json::{Value, json}`. No new crates.
3. Add `pub mod cloudcode_tools;` to `lib.rs` after `cloudcode_response` (alphabetical).
4. Tests in the same file, built from `utils.test.ts`: collect from two declaration groups; schema with upper-case types and nested objects/arrays; a schema with a keyword the
   reference drops; args given as a JSON string vs object; a number passed as a string for a `number` property; an unknown tool; empty body.
5. From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-protocol --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-protocol --locked --offline`. Fix until green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate in any `Cargo.toml`; only the two files named above changed.

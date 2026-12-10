---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-app
file:
  - rust/crates/ov-app/src/cloudcode_shim.rs
  - rust/crates/ov-app/src/proxy.rs
---
GOAL: `POST /v1internal:generateContent` and `POST /v1internal:streamGenerateContent` work, using the translators in `ov_protocol` (`cloudcode_request::{unwrap_envelope, gemini_to_openai}`,
`cloudcode_response::{openai_to_gemini, wrap_response, StreamState, sse_event}`; read their `pub fn` signatures with `grep -n "pub fn\|pub struct" <file>`, nothing else).

DO NOT read whole files. `shims.rs` is large: find `responses_handler` with `grep -n "pub async fn responses_handler" rust/crates/ov-app/src/shims.rs` and read ONLY that function and the helpers it calls
(use `sed -n 'A,Bp'`, at most 150 lines at a time). Copy its structure: body limit, model choice, `crate::model_options::apply`, `crate::compact::compact_payload`, the mpsc channel with keepalive,
`crate::forward::forward_protocol` with `path: "chat/completions"`, `pump`, error mapping. Write code into `cloudcode_shim.rs` as soon as you understand one part; do not read everything first.

STEPS:
1. Add to `cloudcode_shim.rs`: `pub async fn generate_content(State(st): State<Arc<AppState>>, headers: HeaderMap, body: Bytes) -> Response` and `stream_generate_content` (same arguments).
   Both: parse JSON (invalid -> 400 `{"error": ...}`), `unwrap_envelope`, take the model from the envelope `model` field (not a valid `provider/model` id -> `st.default_model()`), build the OpenAI body
   with `gemini_to_openai(body, model, stream)`, call upstream like `responses_handler`.
   - generate: answer `Json(wrap_response(openai_to_gemini(&upstream_json, model)))`.
   - stream: one `StreamState`; for each upstream chunk `push_chunk`, send `sse_event(&wrap_response(chunk_json))`; at the end `finish()`; `content-type: text/event-stream`.
   - Errors: no model -> 400, stopped proxy -> 503 (same helpers as the other shims).
2. In `proxy.rs` `core_router` add after the `fetchAvailableModels` route:
   `.route("/v1internal:generateContent", post(crate::cloudcode_shim::generate_content))` and `.route("/v1internal:streamGenerateContent", post(crate::cloudcode_shim::stream_generate_content))`.
3. Tests in `cloudcode_shim.rs`, copying how the tests of `shims.rs` mock the upstream (`grep -n "mod tests" rust/crates/ov-app/src/shims.rs`, read ONE test): `generateContent` with a mocked text answer
   returns `{"response":{"candidates":..}}`; `streamGenerateContent` returns lines starting with `data: `; invalid JSON gives 400.
4. From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-app --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-app --locked --offline`. Fix until green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate; only `cloudcode_shim.rs` and `proxy.rs` changed.

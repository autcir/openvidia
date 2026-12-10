---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-app
file:
  - rust/crates/ov-app/src/cloudcode_shim.rs
  - rust/crates/ov-app/src/lib.rs
  - rust/crates/ov-app/src/proxy.rs
---
GOAL: OpenVidia answers the seven Antigravity "Cloud Code" paths on its normal port, using the translators already written in `ov_protocol`
(`cloudcode`, `cloudcode_request`, `cloudcode_response`). After this job `CLOUD_CODE_URL=http://localhost:1919` is enough for the backend to
list OpenVidia models and run a chat on them (tool renaming comes later).

CONTEXT: this crate already serves `/v1/responses` (Codex) and `/v1/messages` (Claude Code) in `rust/crates/ov-app/src/shims.rs`. Copy its structure:
body size limit, `choose_model`-like model selection, `crate::model_options::apply`, `crate::compact::compact_payload`, the mpsc channel with keepalive and
`crate::forward::forward_protocol` for the upstream call (`path: "chat/completions"`), `pump`, error mapping. axum is 0.8, so a static route containing a
colon such as `"/v1internal:generateContent"` is a plain literal path. Antigravity calls `POST /v1internal:<method>` with a JSON body.

STEPS:
1. Read `shims.rs` completely (`responses_handler` is the model), `proxy.rs` (route table around the lines that register `/v1/responses`) and the code that
   answers `GET /v1/models` (find it with `grep -n "v1/models" -r rust/crates/ov-app/src`), because the model list for `fetchAvailableModels` must come from the
   same source (chat models of the live catalog; no hard-coded ranking).
2. Create `rust/crates/ov-app/src/cloudcode_shim.rs`:
   - `pub async fn cloudcode_handler(State(st): State<Arc<AppState>>, method: &'static str, headers: HeaderMap, body: Bytes) -> Response` is NOT allowed
     (axum handlers cannot take that); instead write one small handler per path that calls a shared private function with the method name:
     `load_code_assist`, `onboard_user`, `list_experiments`, `retrieve_user_quota_summary`, `fetch_available_models`, `generate_content`, `stream_generate_content`.
   - The five static ones return `Json` from the matching `ov_protocol::cloudcode` function (`fetch_available_models` builds the `CloudModel` list from the catalog,
     `context_window` and `max_output` from `crate::model_profiles` or the catalog if present, otherwise 65536 and 8192).
   - `generate_content`: `unwrap_envelope`, `gemini_to_openai`, call upstream like `responses_handler`, answer `wrap_response(openai_to_gemini(..))`.
   - `stream_generate_content`: same, with `stream: true`; use one `StreamState`; for every upstream chunk call `push_chunk` and send `sse_event(&wrap_response(body))`;
     at the end `finish()`. The response content type is `text/event-stream`.
   - Errors: invalid JSON -> 400 `{"error": ...}`; no model -> 400; a stopped proxy -> 503, exactly like the other shims.
   - The model is taken from the envelope `model` field; if it is not a valid `provider/model` id use `st.default_model()`.
3. Register `mod cloudcode_shim;` in `rust/crates/ov-app/src/lib.rs` (same place and style as `shims`) and the seven routes in `proxy.rs` next to the `/v1/responses` route.
4. Tests in `cloudcode_shim.rs`, copying the way the existing shim tests mock the upstream (search the test modules of `shims.rs` and `proxy.rs`): the five static
   paths return 200 with the key field; `generateContent` with a mocked upstream text answer returns `{"response":{"candidates":..}}`; `streamGenerateContent`
   returns SSE lines starting with `data: `; invalid JSON gives 400.
5. From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-app --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-app --locked --offline`. Fix until green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate in any `Cargo.toml`; only the three files named above changed.

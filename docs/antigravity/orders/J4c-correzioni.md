---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-app -p ov-protocol
file:
  - rust/crates/ov-protocol/src/cloudcode_response.rs
  - rust/crates/ov-app/src/cloudcode_shim.rs
---
GOAL: two defects found by a live test of `POST /v1internal:streamGenerateContent` and `:fetchAvailableModels`.

DEFECT 1 (`cloudcode_response.rs`, `StreamState::push_chunk`): every streamed chunk carries `"finishReason":"OTHER"`, even while the model is still talking. Antigravity treats a
finish reason as the end of the answer. A chunk must have NO `finishReason` key until the upstream chunk has a non-null `finish_reason`; only then map it (stop -> STOP, length -> MAX_TOKENS, tool_calls -> STOP, other -> OTHER).
Find the place with `grep -n "finishReason\|OTHER" rust/crates/ov-protocol/src/cloudcode_response.rs`, read only that function. Add a test: two content chunks without finish_reason produce candidates without `finishReason`;
a last chunk with `finish_reason: "stop"` produces `"STOP"`. The whole (non-streamed) `openai_to_gemini` must keep working as before.

DEFECT 2 (`cloudcode_shim.rs`, `fetch_available_models`): the list contains models that cannot chat (embedding, safety, retrieval, CLIP, PII, detectors). Skip an id when its lowercase text contains any of:
`embed`, `guard`, `safety`, `topic-control`, `nvclip`, `gliner`, `detector`, `calibration`, `retriever`, `rerank`, `riva-translate`, `parse`. Put the list in one `const NON_CHAT: &[&str]` and a small `fn is_chat_model(id: &str) -> bool`.
Add a unit test for `is_chat_model` with three chat ids that must pass (`thinkingmachines/inkling-2-mini`, `nvidia/nemotron-3-ultra-550b-a55b`, `google/gemma-3-12b-it`) and four that must not
(`nvidia/nemotron-3.5-embed-8b`, `nvidia/nemotron-3.5-content-safety`, `fastino/gliner2-pii`, `nvidia/nvclip`).

From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-app -p ov-protocol --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-app -p ov-protocol --locked --offline`. Fix until green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate; only the two files named above changed.

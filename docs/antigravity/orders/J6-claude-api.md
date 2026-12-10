---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-app
file:
  - rust/crates/ov-app/src/cloudcode_shim.rs
---
GOAL: in the Antigravity routes, a model whose id starts with `claude-` is served by Anthropic's OpenAI-compatible API with an API key, so Claude models appear next to the NVIDIA ones.
Verified by hand: `POST https://api.anthropic.com/v1/chat/completions` with `Authorization: Bearer <key>` and a normal chat/completions body (model `claude-haiku-5-5`, `tools` supported)
answers in the OpenAI format, including `tool_calls`. Anthropic's terms require an API key here: never an OAuth token of a subscription.

STEPS:
1. Read `rust/crates/ov-app/src/cloudcode_shim.rs` (written in an earlier job) and how `crate::forward::forward_protocol` and `reqwest` are used elsewhere in `ov-app`
   (grep `reqwest::Client` in `rust/crates/ov-app/src`). Reuse the crate's existing HTTP client style and timeouts; no new crates.
2. Key source: a function `anthropic_key(config_dir: &Path) -> Option<String>` that reads the first non-empty line of `<config_dir>/anthropic_key` (the folder that holds `keys.json`; use the same
   accessor the crate uses, see `crate::config`). Trim whitespace. NEVER log, print or put the key in an error message, a JSON answer or a header that is sent back to the client.
3. Model list: when the key exists, `fetchAvailableModels` also lists the Claude models. Get them from `GET https://api.anthropic.com/v1/models` (header `x-api-key: <key>` and `anthropic-version: 2023-06-01`),
   keep the ids that start with `claude-`, cache the list in memory for 10 minutes in the application state or a `OnceLock<Mutex<..>>`, and fall back to an empty list on any error.
4. Generation: for a model id starting with `claude-`, `generateContent` and `streamGenerateContent` build the same OpenAI body as for NVIDIA models but send it with `reqwest` to
   `https://api.anthropic.com/v1/chat/completions` (header `Authorization: Bearer <key>`), instead of `forward_protocol`. No key: answer 400 `{"error":"no Anthropic key configured"}`.
   The streaming loop and the translators stay the same. Cut `stream_options` from the body for Anthropic if the endpoint rejects it (check with the mocked test, do not call the real API in tests).
5. Tests (mock the upstream like the other tests, no network, no real key): a `claude-` model with a configured key goes to the Anthropic URL with the Bearer header; without key the answer is 400;
   an NVIDIA model is unaffected; the key text never appears in any answer body. To make the URL testable add a field or an environment-free override in the state (for example `anthropic_base_url`), default `https://api.anthropic.com`.
6. From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-app --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-app --locked --offline`. Fix until green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate; only `cloudcode_shim.rs` changed; `grep -n "sk-ant" -r rust/` finds nothing.

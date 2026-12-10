---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-app
file:
  - rust/crates/ov-app/src/cloudcode_shim.rs
  - rust/crates/ov-app/src/lib.rs
  - rust/crates/ov-app/src/proxy.rs
---
GOAL: OpenVidia answers the five static Antigravity "Cloud Code" paths on its normal port: `POST /v1internal:loadCodeAssist`, `:onboardUser`, `:listExperiments`,
`:retrieveUserQuotaSummary`, `:fetchAvailableModels`. The two generation paths come in a later job. axum is 0.8: a path with a colon is a plain literal route.

DO NOT read `shims.rs`. DO NOT read whole files. Read only what the steps below name, with `grep -n` and `sed -n 'A,Bp'`. Write the file in step 3 within your first ten tool calls.

STEPS:
1. Run `grep -n "AppState" rust/crates/ov-app/src/proxy.rs | head -5` to learn where `AppState` is imported from, and `grep -n "async fn models" rust/crates/ov-app/src/proxy.rs`.
   In `proxy.rs` change `async fn models(` to `pub(crate) async fn models(` (only that keyword).
2. `ov_protocol::cloudcode` already has: `load_code_assist() -> Value`, `onboard_user() -> Value`, `list_experiments() -> Value`, `retrieve_user_quota_summary() -> Value`,
   `fetch_available_models(&[CloudModel]) -> Value`, and `CloudModel { id: String, display_name: String, context_window: u32, max_output: u32 }`.
3. Create `rust/crates/ov-app/src/cloudcode_shim.rs` with exactly this shape (fix imports to what step 1 found):
   ```rust
   //! Antigravity "Cloud Code" routes (`/v1internal:*`).
   use std::sync::Arc;
   use axum::{body::to_bytes, extract::State, response::{IntoResponse, Response}, Json};
   use ov_protocol::cloudcode::{self, CloudModel};
   use serde_json::Value;
   // use the same AppState path as proxy.rs

   pub async fn load_code_assist() -> Response { Json(cloudcode::load_code_assist()).into_response() }
   pub async fn onboard_user() -> Response { Json(cloudcode::onboard_user()).into_response() }
   pub async fn list_experiments() -> Response { Json(cloudcode::list_experiments()).into_response() }
   pub async fn retrieve_user_quota_summary() -> Response { Json(cloudcode::retrieve_user_quota_summary()).into_response() }

   /// Models come from the same source as `GET /v1/models` (live catalog, no hard-coded list).
   pub async fn fetch_available_models(State(st): State<Arc<AppState>>) -> Response {
       let resp = crate::proxy::models(State(st)).await;
       if !resp.status().is_success() { return resp; }
       let bytes = to_bytes(resp.into_body(), 4 << 20).await.unwrap_or_default();
       let list: Vec<CloudModel> = serde_json::from_slice::<Value>(&bytes).ok()
           .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
           .unwrap_or_default().iter()
           .filter_map(|m| m.get("id").and_then(Value::as_str))
           .map(|id| CloudModel { id: id.to_string(), display_name: id.to_string(), context_window: 65536, max_output: 8192 })
           .collect();
       Json(cloudcode::fetch_available_models(&list)).into_response()
   }
   ```
4. In `lib.rs` add `pub mod cloudcode_shim;` after `pub mod catalog;`.
5. In `proxy.rs`, inside `core_router`, right after the `/v1/responses` route add:
   ```rust
        .route("/v1internal:loadCodeAssist", post(crate::cloudcode_shim::load_code_assist))
        .route("/v1internal:onboardUser", post(crate::cloudcode_shim::onboard_user))
        .route("/v1internal:listExperiments", post(crate::cloudcode_shim::list_experiments))
        .route("/v1internal:retrieveUserQuotaSummary", post(crate::cloudcode_shim::retrieve_user_quota_summary))
        .route("/v1internal:fetchAvailableModels", post(crate::cloudcode_shim::fetch_available_models))
   ```
6. Tests: find how `proxy.rs` tests call the router (`grep -n "core_router\|oneshot" rust/crates/ov-app/src/proxy.rs | head`), read only one such test, and add
   in `cloudcode_shim.rs` a test module with: the four static paths answer 200 and the body has the key that `ov_protocol::cloudcode` puts in it
   (read the function body in `ov-protocol/src/cloudcode.rs`, 10 lines each); `fetchAvailableModels` without keys answers 503 like `/v1/models`.
7. From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-app --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-app --locked --offline`. Fix until green.

CHECK: the three commands exit 0; no `unwrap()` or `expect()` outside tests; no new crate in any `Cargo.toml`; only the three files named above changed.

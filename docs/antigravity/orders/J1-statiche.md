---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-protocol
file:
  - rust/crates/ov-protocol/src/cloudcode.rs
  - rust/crates/ov-protocol/src/lib.rs
---
GOAL: the module `ov_protocol::cloudcode` exists and returns the JSON bodies that Antigravity's backend ("Cloud Code") needs from the
five non-generation endpoints, so that a local server can answer them without talking to Google. All functions are pure and tested.

CONTEXT: Antigravity reads its service address from the env var `CLOUD_CODE_URL` and calls `POST <base>/v1internal:<method>`. OpenVidia will
serve those paths itself. TypeScript reference code of an unofficial add-on is in `docs/antigravity/reference/` (read-only, Apache-2.0, not to be
committed). Its tests contain real request/response fixtures. Existing Rust style: see `rust/crates/ov-protocol/src/messages.rs`
(`serde_json::{Value, json}`, plain functions, `#[cfg(test)] mod tests` at the bottom).

STEPS:
1. Run `grep -rn "loadCodeAssist" docs/antigravity/reference | head -30` and read the fixtures around the hits in
   `docs/antigravity/reference/tests/google-personal-flow.test.ts`, `google-onboarding.test.ts`, `cloudCodeDiscovery.test.ts` and
   `docs/antigravity/reference/googleOnboarding.ts`. Do the same for `onboardUser`, `listExperiments`, `retrieveUserQuotaSummary`
   and `fetchAvailableModels` (also read `docs/antigravity/reference/proxy/modelCatalog.ts`, function `mergeCloudCodeCatalog`).
2. Create `rust/crates/ov-protocol/src/cloudcode.rs` with a module doc comment (`//!`, English) saying the shapes were taken from the
   reference tests, and these public items:
   ```rust
   pub struct CloudModel { pub id: String, pub display_name: String, pub context_window: u32, pub max_output: u32 }
   pub fn load_code_assist() -> Value        // a free-tier account that is already onboarded, no cloud project needed
   pub fn onboard_user() -> Value            // a finished long-running operation: done = true
   pub fn list_experiments() -> Value        // no experiments, no flags
   pub fn retrieve_user_quota_summary() -> Value  // generous quota, nothing exhausted
   pub fn fetch_available_models(models: &[CloudModel]) -> Value  // the `models` map keyed by model id, one entry per CloudModel
   pub fn route(method: &str) -> Option<&'static str>   // "loadCodeAssist" -> Some("loadCodeAssist"), unknown -> None
   ```
   Use the exact field names found in the fixtures. If a response has no fixture in the reference, build the smallest plausible body
   and put `// UNVERIFIED: no fixture in the reference` above that function. Never invent a field that the fixtures do not show.
3. Add `pub mod cloudcode;` to `rust/crates/ov-protocol/src/lib.rs`, in alphabetical order (after `anthropic`).
4. In `cloudcode.rs` add `#[cfg(test)] mod tests` with one test per function: it parses the key fields (for `fetch_available_models`: two
   models in, two keys out, each with the display name and the limits) and checks `route`.
5. From `rust/` run, in this order, and fix until all three are green:
   `cargo fmt --all`
   `cargo clippy -p ov-protocol --all-targets --locked --offline -- -D warnings`
   `cargo test -p ov-protocol --locked --offline`

CHECK: the three commands of step 5 exit 0; `cloudcode.rs` has no `unwrap()` outside tests; only the two files named above changed
(`git status --short` shows nothing else).

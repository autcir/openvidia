---
modello: thinkingmachines/inkling-2-mini
cargo: -p ov-app
file:
  - rust/crates/ov-app/src/run.rs
---
GOAL: `openvidia-rs run antigravity` starts the Antigravity desktop app with `CLOUD_CODE_URL` pointing to the local proxy, like `run codex` does for Codex.

STEPS:
1. Read `rust/crates/ov-app/src/run.rs`: the `Target` struct, `root_url(port)`, the entries for `claude` and `codex`, and the existing tests at the bottom
   (they check env values per target).
2. In the same function that inserts the targets, add a target named `antigravity`: `argv: vec!["antigravity".to_string()]`,
   `env: BTreeMap::from([("CLOUD_CODE_URL".to_string(), root_url(port).to_string())])`, and a `note: Some(...)` string (English, 3 short lines) saying:
   the app reads `CLOUD_CODE_URL` for its service address; model choices come from OpenVidia (`fetchAvailableModels`); sign in with a secondary Google account.
3. Add one test next to the others: the `antigravity` target has argv `antigravity`, exactly one env var `CLOUD_CODE_URL`, and its value equals `root_url(port)`.
4. If the help text or the list of known targets is printed from a fixed array of names somewhere in the same file, add `antigravity` there too.
5. From `rust/`: `cargo fmt --all`, `cargo clippy -p ov-app --all-targets --locked --offline -- -D warnings`, `cargo test -p ov-app --locked --offline`. Fix until green.

CHECK: the three commands exit 0; only `run.rs` changed.

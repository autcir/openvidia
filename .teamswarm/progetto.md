# Team instructions for OpenVidia

Stack: Rust workspace in `rust/` (edition 2024, crates under `rust/crates/`). The shipped binary is
`openvidia-rs`; there is no Node or Python runtime in production.

Rules:
- Edit only the files listed in your order. Never touch another file.
- English for code, comments, documentation and test names.
- No `unwrap`, `expect` or `panic` in production code; tests use them freely.
- No new dependencies. Use the crates already in `rust/Cargo.toml`.
- Keep existing public behaviour and tests intact unless the order explicitly changes them.
- Do not print, log or commit secrets or key values.
- Comments explain why, not what. No generic filler comments.
- Follow the order literally: copy code exactly when given, keep numbered steps in order.

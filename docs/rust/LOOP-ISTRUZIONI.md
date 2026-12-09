# Coding agent briefing: improve OpenVidia without stopping

Repository: `/home/autcir/.local/share/opencode/worktree/358d34/port-rust-puro`
Branch: `lavoro/miglioramenti-35`
Queue: `docs/rust/LOOP-MIGLIORAMENTI-35.md`

## Your job

Work the queue top to bottom. Only one item is `in_progress` at a time. A run
must either finish the item with evidence, or mark it `blocked` with a concrete
reason. Never mark an item done from reading code alone.

## Per item

1. Read the row and the files it names.
2. Write or update the closest test first. Use temporary directories; never
   touch `~/.config/openvidia`.
3. Run the focused test, then:
   - `cargo test --manifest-path rust/Cargo.toml --workspace --locked --offline`
   - `cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets --locked --offline -- -D warnings`
   - `cargo fmt --manifest-path rust/Cargo.toml --all -- --check`
   - `node --test rust/crates/ov-app/web/dashboard.test.cjs` when the dashboard changes.
4. Update the row: status, commit hash, one line of evidence.
5. Commit in English, then `gitleaks git --redact --no-banner --log-opts=origin/main..HEAD . && git push`.
6. `git log -1` to confirm the push actually happened.

## Rules

- One item per commit. No drive-by refactors.
- If a step needs a new dependency, a server tool, GitHub billing or a
  production change, mark `blocked` with the exact need. Do not improvise.
- Do not run Python in this repository. It is archived on `python-final`.
- Never print or commit keys, tokens or `~/.config/openvidia` content.
- The released binary is Linux x86_64. Do not claim macOS or Windows support
  without a passing job.
- When every row is `done` or `blocked`, stop and report the final table.

## Current state

All rows are `done` or `blocked`. Blocked rows and their reason:

- 7: proxy-side retry changes latency semantics; product decision.
- 8: in-flight caps need a schema and a default; product decision.
- 10: live cycle interval and spend budget; product policy.
- 12: macOS/Windows CI needs GitHub-hosted runner billing.
- 14: production deployment is an owner action on the target host.
- 15: a real soak spends quota; needs an approved duration and budget.
- 18: multi-process config sharing needs a lock/port policy.
- 28: `cargo-deny` is not installed on `soliso`; installing it needs approval.
- 27: no headless browser is a documented runner prerequisite.

The next agent should start by confirming this table, not by re-planning it.

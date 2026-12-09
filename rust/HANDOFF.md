# OpenVidia Rust port: handoff

Date: 2026-12-09. Branch: `lavoro/port-rust-puro`, based on `main` at `00da9d7`.
Worktree: `/home/autcir/.local/share/opencode/worktree/358d34/port-rust-puro`.
Plan: `rust/MAP.md`. Decisions: `rust/DECISIONS.md` (ADR-001 … ADR-015).

## What is on the branch

1. `ov-config-core` recovered from `feat/full-rust` and repaired: it did not
   compile. Fixed `ConfigError::source`, `truthy`, let chains, clippy. Added
   `harden_config_permissions` (startup repair of world-readable `keys*.json`).
2. Waves 7 and 8 recovered commit by commit from `lavoro/rust-ondata-7` and
   `-8`: model choice and swap, model options/thinking/reasoning-effort/fallback
   dashboard routes, `/api/test-model`, network compaction, network prober,
   validation store, active-model repair, keys drift check, systemd unit.
   Neither wave referenced PyO3; both are pure `ov-app`/`ov-probe` patches.
3. `openvidia-rs setup` ported: proxy template, opencode JSON edit, Jcode TOML
   edit through the owner-approved `toml_edit` (ADR-015). Atomic writes,
   backups, idempotence, refusal on unparseable input.
4. `openvidia-rs run <cli>` ported: `cli_targets.json` merge, process-local
   environment, PATH lookup, exit 127/126, no file writes.
5. Launcher (no command) per ADR-003: health check, refuses a port owned by
   another service, opens the browser with `?token=` (never printed), starts
   the server only when none is serving. No native window and no tray.
6. `foreground` refuses to start with no keys, repairs key file permissions,
   binds IPv4 and IPv6 loopback, graceful shutdown on Ctrl-C.
7. README: removed the false claims that `setup` writes Codex and Grok config.

## Evidence (2026-12-09)

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: clean.
- `cargo test --workspace --locked`: 28 suites, all green. `ov-app` has 92 unit
  tests plus 9 integration tests; `ov-config-core` has 20.
- `cargo tree -p ov-app | grep pyo3`: empty. `ldd` on the debug binary: no
  Python.
- Isolated `setup` twice with fixture files: byte-identical output, two backups
  total (one per edited file), modes 0644/0644/0600, comments preserved.
- `run echo hello`: warned that nothing served the port, set the three OpenAI
  variables, exec'd the child, exit 0.
- Server: `/health` returns `{"service":"openvidia","status":"ok","keys":1,...}`;
  second `foreground` on the busy port exits 1 without touching it.
- Control plane: `/api/status` 401 without the token, 200 with
  `X-OpenVidia-Token`. Launcher opened `http://localhost:1970/?token=…` both
  when already running and on cold start; the token matched the file.
- Ctrl-C closed the listener.

## Deliberate difference

`setup` on Jcode backs up only when it writes. The Python version backs up
before parsing, so every run creates a backup even when nothing changes. ADR-009
requires idempotence; recorded in `rust/known-diffs.jsonl`.

## Open work, in order

1. U0 app cases and replay. No Python runtime in this repository: reconstruct
   cases from `tests/` and from sanitized client traces. Python is reference
   source only (ADR-014). Replay the Rust binary at 100% before calling any unit
   done.
2. Dashboard route replay in a browser with the real token.
3. U10 lift: remove the five PyO3 bridge crates from the shipped workspace,
   `cdylib`, wrappers and shadows; keep them only if needed as non-shipped
   reference. `cargo tree` of the final binary must have no PyO3.
4. Packaging: release tarball, checksum, rollback note; the systemd unit from
   wave 8 is present.
5. At cutover: README desktop statements change (browser dashboard, no native
   window or tray), and the Python package stays documented as rollback for one
   release, sharing `~/.config/openvidia` and the same key files.

## Rollback

The Python package is untouched and reads the same configuration directory and
key files. The Rust binary writes the same formats (`keys.json`, `model_options.json`,
`proxy_config.json`, `control_token`, `cli_targets.json`). The one file contract
it edits outside its directory is opencode JSON and Jcode TOML, both with
backups.

## Push

No push yet. The branch has 19 commits on top of `origin/main`; run gitleaks on
the same command line as the push when the owner decides to publish.

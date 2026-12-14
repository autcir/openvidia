# OpenVidia Rust port: handoff

Date: 2026-12-09. Delivery branch: `main` (Rust only). The worktree is a
detached checkout of `main` at the last release commit.
Plan: `rust/MAP.md`. Decisions: `rust/DECISIONS.md` (ADR-001 … ADR-016).
Final review: `docs/rust/REVISIONE-ABLATIVA-FINALE-2026-12-09.md`.

Owner approved merge and cutover on 2026-12-09.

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
8. Lift (ADR-016): removed the five PyO3 bridge crates, their shadows, generated
   wrappers and `cdylib` targets. The workspace is six pure crates. `ov-app::config`
   delegates to `ov-config-core`; duplicate validation and atomic-write code was
   removed; `cargo machete` is clean.
9. Release profile: fat LTO, one codegen unit, stripped symbols. No
   `panic = "abort"` and no `target-cpu=native` (reasons in ADR-016).
10. U2 model profiles ported from `model_profiles.py`: exact, namespace and
    keyword resolution with the shipped tables, `normalize_payload`
    (Mistral `tool_choice`, thinking flags), per-profile read timeout, 529
    retry budget, backoff and 15 s keepalive on `/v1/responses` and `/v1/messages`.
11. U3 catalog ported from `catalog.py`: Next Flight parsing, detail
    `model.default` resolution restricted to official hosts, schema 2 one-hour
    cache at `build-catalog.json`, enrichment of `/v1/models`. The `models`
    summary is rebuilt from the enriched list and keeps `openvidia` first.
12. State parity: `pool.rs` tracks `gateway_timeouts`, `rate_limited` and
    `too_slow`; `/api/model-health` returns the Python `ModelHealth.as_dict()`
    shape. `swap.rs` exposes `recent_counts` for `failovers_24h`.
13. Cancellation claim leak fixed in `ov-rotation`: an `InFlight` RAII guard
    releases the count on abort, proven by a paused-time test.
14. Provider fallback hidden behind `Request.provider_fallback`; only the
    catch-all chat route sets it, matching the Python shims.
15. Packaging: `packaging/rust/package.sh` builds the release tarball with the
    binary, installer, systemd user unit, rollback note and license, plus its
    SHA-256. `release.yml` builds the same tarball and the Windows zip on a `v*`
    tag and attaches both to the GitHub release. Workspace version is 3.0.3, the
    current Rust-only product version.
16. Timeout parity: the 90-second initial probe remains catch-all only. Responses
    and Messages use the selected model profile from the first attempt, as the
    Python shims do. Kimi starts at 180 seconds; MiniMax and z-ai start at 60.

## Evidence (2026-12-09)

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`: clean.
- `cargo test --workspace --locked --offline`: 277 tests, all green after U2,
  U3, the route replay, the CLI cases and the timeout-parity follow-up.
- Timeout tests prove catch-all keeps the 90-second first-attempt probe,
  Responses and Messages skip it, and rotation uses the profile timeout on every
  later attempt. Clippy remains clean with warnings denied.
- Dashboard route replay (`tests/dashboard_route_replay.rs`): 9 cases covering
  token/origin/host, masked keys and reveal, model/presets, thinking/effort/
  fallback, health/lifecycle, probe guard and the log stream, plus the removed
  overwrite route, destructive-route origin guard, lifecycle/ops token gate and
  the CORS wildcard refusal.
- Protocol stream replay (`tests/protocol_streams.rs`): chat order and `[DONE]`,
  Anthropic tool stream with one `message_stop`, Responses stream with one
  `response.completed`.
- Catalog and models replay: 4 catalog cases and 3 `/v1/models` cases.
- CLI cases (`tests/cli_cases.rs`): help/version/unknown command/bad port,
  `setup` template without touching any client config, `run` with a missing
  binary (exit 127) and `foreground` on a busy port (exit 1).
- `cargo machete`: no unused dependency.
- Packaging: `packaging/rust/package.sh 2.3.0` produced
  `openvidia-rs-2.3.0-x86_64-unknown-linux-gnu.tar.gz` (2.9 MB) and a valid
  SHA-256. The tarball holds the 5.9 MB binary (`--version` 2.3.0), installer,
  unit, README, rollback note and license. `shellcheck` is clean and the release
  YAML parses. Installed into an isolated `HOME` with `XDG_CONFIG_HOME`: health
  200, ready 200, `/api/status` 401 without token and 200 with it, dashboard
  200, listener closed on SIGTERM.
- Live client smoke against the new binary on port 1974 with
  `nvidia/nemotron-3.5-bolt-e4b`, isolated client configs, real key pool:
  OpenCode 2.4.6 returned `ok` through `/v1/chat/completions`; Codex 0.174.0
  returned `ok` through `/v1/responses`; Claude Code 2.1.339 returned `ok`
  through `/v1/messages`. Each used 2 output tokens. Codex warned only about
  unknown model metadata; Claude warned only about the context window for an
  unknown model id.
- Dashboard browser replay with Obscura headless (`1440x900` and `390x844`),
  isolated `HOME`, synthetic keys and a local mock upstream: every page route
  200, `/api/status` 401 without or with a wrong token, token removed from the
  URL and kept in `sessionStorage`, key add plus remove persisted across
  reloads, model/presets/thinking/effort/fallback persisted, zero console
  errors, zero uncaught exceptions, zero 5xx, zero unexpected 404 and zero
  horizontal overflow. Report: `docs/rust/collaudo-2026-12-09.md`.
- `cargo tree -p ov-app | grep pyo3`: empty. `Cargo.lock` has no PyO3. `ldd` on
  the release binary: no Python.
- Release binary: 5.8 MB, `--help` in 2-4 ms, `/health` in 16 ms, 8.7 MB RSS
  idle, Ctrl-C closes the listener.
- Live NVIDIA smoke with one real key and `nvidia/nemotron-3.5-bolt-e4b`:
  chat 200 `ok`; SSE 200, TTFT 0.156 s, `[DONE]`; `/v1/responses` 200 `ok`;
  `/v1/messages` 200 `ok`. With a warm connection the proxy added about 5-20 ms
  to a 2-token reply. No model speed increase, as expected: inference is remote.
- Catalog defect seen live: `google/gemma-3-4b-it` and
  `thinkingmachines/inkling-2-mini` are listed but return 404; minimax and glm
  did not answer within 30 s.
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

The live queue is `docs/rust/LOOP-MIGLIORAMENTI-35.md`; its state file is
`docs/rust/LOOP-STATO.md`. Items marked `blocked` need an owner decision, a new
server tool or a production change and are not silently skipped.

1. U0 app cases and replay: dashboard routes and the three protocol streams
   replay; remaining HTTP edges are still open. Replay the Rust binary before
   calling any unit done.
2. `main` protection is applied.
3. Cutover done on 2026-12-09: PR #30 merged into `main` by rebase; README
   describes the Rust binary as the install path, the browser dashboard, and the
   Python package as rollback for one release, sharing `~/.config/openvidia`.
   `openvidia-rs` 2.3.0 is installed at `~/.local/bin/openvidia-rs` and
   `openvidia-rs.service` is enabled and running on :1919 with the new binary:
   `enable --now` had left the December 8 process alive with the replaced
   inode, so the unit was restarted and `passa-a-rust.sh` now does
   `enable` then `restart`. The cutover script passed `/ops/health` and two real
   chats (`openvidia`, `thinkingmachines/inkling-2-small`). `/health`, `/ready`,
   the dashboard and `/api/status` (401 without the token, 200 with it) answer
   correctly, and the running process is byte-identical to the published
   tarball binary.

## Rollback

The Python package is untouched and reads the same configuration directory and
key files. The Rust binary writes the same formats (`keys.json`, `model_options.json`,
`proxy_config.json`, `control_token`, `cli_targets.json`). The one file contract
it edits outside its directory is opencode JSON and Jcode TOML, both with
backups.

## Rust-only `main`

On 2026-12-09 the remaining Python tree was removed from `main` in a dedicated
change. The browser bundle lives in `rust/crates/ov-app/web`, the dashboard Node
test lives beside it, and the catalog fixtures live in
`rust/crates/ov-app/testdata`. Root `install.sh` builds and installs the Rust
binary. CI and release workflows are Rust only. The Python tree is preserved on
branch `python` and tag `python-final` at `e36ec6d`; rollback is documented in
`docs/rust/ROLLBACK.md`.

Evidence for the change: 277 Rust workspace tests, Clippy with warnings denied,
formatting check, 28 dashboard tests and a packaged tarball containing the
binary, installer, unit, rollback note and icon.

## Push

`main` is the integration branch. Run gitleaks on the same command line as every
push. The released binary is `openvidia-rs` 3.0.3, attached to the v3.0.3
release with its SHA-256 and a build-provenance attestation, next to the Windows
zip. The Python `v2.x` tags stay as history and the `python-final` archive as the
rollback.

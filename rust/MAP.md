# OpenVidia Rust port: map

Goal: a standalone pure Rust OpenVidia that keeps the Python package only as
reference. The binary owns the HTTP server, dashboard, protocol shims and the
`foreground`, `serve`, `setup` and `run` commands. Decisions are in
`DECISIONS.md`; domain names are in `GLOSSARY.md`.

Branch: `main` (Rust only since 2026-12-09). The original port started from
`main` at `00da9d7`; that branch name and the pre-cutover tree are history.
The worktree is temporary; the branch is the delivery line.

## ADR index

| ADR | Decision |
| --- | --- |
| 001 | `main` is the only integration base; `rust-zero` is reference |
| 002 | Binary scope: server, dashboard, `foreground`, `serve`, `setup`, `run` |
| 003 | Browser dashboard, no native window or tray in the first release |
| 004 | Replace the Python updater with binary releases and rollback |
| 005 | Redis stays out of the first pure binary |
| 006 | Equivalence bar, including SSE order, terminators, fragmented tool calls, disconnect |
| 007 | OpenCode, Codex and Claude Code compatibility is a release gate |
| 008 | Checkpoints at the end of each wave; cutover only after pure replay |
| 009 | `setup` and `run` file contract, backups and idempotence |
| 010 | Recovery order: app cases, config, models/catalog, failover/state, waves 7/8, options/setup |
| 011 | PyO3 only as a shadow, never in the final binary |
| 012 | Honest fallback policy remains product law |
| 013 | `ov-app` is the front door; use rust-anything for measurement |
| 014 | Python is reference only, outside the Rust build |
| 015 | `toml_edit` approved for `setup` |
| 016 | Lift executed: six pure crates, max-performance release profile |

## Unit states

`open` means not started. `claimed by <session> <date>` means one session owns
it. `done` means its gate and replay results are recorded here.

| ID | Unit | Python source | Rust target | State | Proof |
| --- | --- | --- | --- | --- | --- |
| U0 | App cases and front-door parity | CLI, HTTP routes, client exchanges | `rust/app-cases/`, mock upstream | in progress | dashboard route replay (9 cases), protocol streams (3), models/catalog (7), CLI cases (4), browser replay at two viewports; remaining HTTP edges open |
| U1 | Pure config core | `config.py`, `safe_file.py` | `ov-config-core` | ported; app replay pending | 13 core tests; `ov-app::config` delegates; atomic writes, token, endpoints and harden shared |
| U2 | Model profiles | `model_profiles.py`, `model_validation.py` | `ov-app::model_profiles`, `forward`, `ov-probe::validation` | ported; app replay pending | exact, namespace and keyword resolution with the shipped tables; payload normalization; per-profile read timeout, 529 budget/backoff and 15 s keepalive; unit tests |
| U3 | Catalog | `catalog.py` | `ov-app::catalog`, `proxy` models route | ported; app replay pending | Next Flight parsing, detail default resolution, schema 2 one-hour cache, enrichment; 4 catalog route tests and 3 models route tests |
| U4 | Honest failover | `failover.py` | `ov-app::swap` | ported; app replay pending | 6 swap tests; policy kept; provider fallback only on the catch-all chat route |
| U5 | State without Redis | `proxy_state.py`, `embedding_cache.py` | `ov-app::pool`, `ov-probe` | ported; app replay pending | key pool, cooldowns, circuits, health counters matching `ModelHealth.as_dict()` and validation store; Redis and per-key history out of scope |
| U6 | HTTP, rotation and protocols | `_upstream_utils`, `upstream_router`, `provider_fallback`, rotation, shims, SSE | `ov-http`, `ov-rotation`, `ov-protocol` | ported; live client smoke green | 3 route-level stream replays; live OpenCode 2.4.6, Codex 0.174.0 and Claude Code 2.1.339 each answered `ok` with `nemotron-3.5-bolt-e4b`; app replay pending |
| U7 | Waves 7 and 8 | model choice, compaction, prober, script | `ov-app`, `ov-probe` patches | in `main` | fmt, clippy and workspace tests green; app replay still open for uncovered edges |
| U8 | Model options, thinking, test-model | `model_options`, `webui` routes, `soak` wiring | `ov-app`, `ov-probe` | recovered with wave 7; dashboard replay green | `/api/test-model`, thinking, effort and fallback routes present; 9 dashboard route cases and the browser report `docs/archive/reports/collaudo-2026-12-09.md` |
| U9 | `setup` and `run` | `__main__.py` | `ov-app` CLI and config | ported; app replay pending | 12 setup tests, 7 run tests, isolated `setup` twice with no new backup, token URL on launcher, README corrected |
| U10 | Packaging and lift | release, systemd, updater replacement | `rust/`, CI, release files | lift done; package built; release workflow attaches it | no PyO3 in lock/tree/binary, release 5.9 MB; tarball 2.9 MB with SHA-256, installer, unit and rollback note; isolated install served health/ready/status/dashboard; tag job builds and attaches |

## Current state

Cutover is done (2026-12-09): six pure crates, no PyO3 in the lock, the tree or
the binary; dashboard and the three protocol streams replay; the release tarball,
checksum, installer and rollback note are published; `main` is protected.

The open improvement queue is `docs/rust/LOOP-MIGLIORAMENTI-35.md`. Remaining
known gaps: the uncovered HTTP edges from U0, the items marked `blocked` in that
queue, and the historical documents now under `docs/archive/rust/`.

## Recovery sources

| Source | What it adds | How it enters |
| --- | --- | --- |
| `feat/full-rust` | `ov-config-core`: atomic writes, keys, model options, paths, timeouts, validation | U1, rebased on `main`, then wired into `ov-app` |
| `lavoro/rust-ondata-7` | model choice/swap, network compaction, prober, validation store | U7, after U1-U5 are pure; no PyO3 references |
| `lavoro/rust-ondata-8` | prober driver/network, one-unit script, rotation fixes | U7, after 7; keep the script out of the binary |
| `feat/rust-zero` | independent 4.5k-line implementation and adapter tests | reference only; compare tests and edge cases, do not merge |

Wave 7 and 8 were checked on 2026-12-09: neither `ov-app` nor `ov-probe`
references PyO3 or the bridge crates. They are pure patches. They still touch
`ov-app` files that U1 and U5 will change, so they are rebased, not imported
unchanged.

The bridge crates are removed from the workspace at ADR-016. They remain in
history (`feat/full-rust`, `main`) as reference only. Do not add them back as
`cdylib`; if their logic is still wanted, port it into one of the six pure
crates.

Historical documents `docs/archive/rust/ANALYZE*`,
`docs/archive/rust/ESITO-ONDATA-*`, `docs/archive/rust/PASSAGGIO-FINALE.md` and
`docs/archive/rust/PIANO-RUST.md` describe the PyO3-scaffolding phase. They are
records, not current instructions. Current truth: this map, `DECISIONS.md`,
`docs/archive/reports/HANDOFF-2026-12-09.md` and `docs/archive/reports/REVISIONE-ABLATIVA-FINALE-2026-12-09.md`.

Current state: `main` is Rust only (2026-12-09). The workspace has six pure
crates, the dashboard bundle lives in `rust/crates/ov-app/web`, catalog fixtures
in `rust/crates/ov-app/testdata`, and the release is a Rust tarball. The Python
tree is archived on branch `python` and tag `python-final`; rollback is in
`docs/rust/ROLLBACK.md`. The previous "branch `lavoro/port-rust-puro`" and
"cutover pending" statements are history, not current work.

## Open questions

1. `cargo-deny` on the CI runner: the policy is `rust/deny.toml` and the
   advisories were fixed locally, but `soliso` does not have `cargo-deny`.
   Installing it needs the owner's approval.
2. macOS/Windows CI needs GitHub-hosted runner billing. Until then the release
   is Linux x86_64 and no cross-platform claim is made.
3. Proxy-side retry after a queue `503`, in-flight caps and a budget for the
   live catalog are product policy; see `docs/rust/LOOP-MIGLIORAMENTI-35.md`.

## Out of scope

`graph_engine`, `scripts/`, the `validate_models` CLI, the `soak` CLI, the Python
updater, Redis multi-node sync and the native desktop shell. The shared probe
core and the dashboard remain in scope.

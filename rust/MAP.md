# OpenVidia Rust port: map

Goal: a standalone pure Rust OpenVidia that keeps the Python package only as
reference. The binary owns the HTTP server, dashboard, protocol shims and the
`foreground`, `serve`, `setup` and `run` commands. Decisions are in
`DECISIONS.md`; domain names are in `GLOSSARY.md`.

Branch: `lavoro/port-rust-puro`, based on `main` at `00da9d7` (2026-12-09).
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

## Unit states

`open` means not started. `claimed by <session> <date>` means one session owns
it. `done` means its gate and replay results are recorded here.

| ID | Unit | Python source | Rust target | State | Proof |
| --- | --- | --- | --- | --- | --- |
| U0 | App cases and front-door parity | CLI, HTTP routes, client exchanges | `rust/app-cases/`, mock upstream | claimed by this session 2026-12-09 | reconstructed cases, then Rust replay |
| U1 | Pure config core | `config.py`, `safe_file.py` | `ov-config-core` from `feat/full-rust`, then `ov-config` | core recovered; `ov-app` still has its own config slice | core tests + harden tests green; consolidation pending |
| U2 | Model profiles | `model_profiles.py`, `model_validation.py` | `ov-models` | open | cases, diff, gate |
| U3 | Catalog | `catalog.py` | `ov-catalog` | open | cases, diff, gate |
| U4 | Honest failover | `failover.py` | `ov-failover` | open | cases, diff, gate |
| U5 | State without Redis | `proxy_state.py`, `embedding_cache.py` | `ov-state` | open | cases, diff, gate |
| U6 | HTTP, rotation and protocols | `_upstream_utils`, `upstream_router`, `provider_fallback`, rotation, shims, SSE | `ov-http`, `ov-rotation`, `ov-protocol` | ported in `main`; edge parity open | unit tests green; app replay pending |
| U7 | Waves 7 and 8 | model choice, compaction, prober, script | `ov-app`, `ov-probe` patches | recovered on `lavoro/port-rust-puro` | fmt, clippy, workspace tests green; app replay pending |
| U8 | Model options, thinking, test-model | `model_options`, `webui` routes, `soak` wiring | `ov-app`, `ov-probe` | recovered with wave 7 | `/api/test-model`, thinking, effort and fallback routes present; dashboard replay pending |
| U9 | `setup` and `run` | `__main__.py` | `ov-app` CLI and config | ported; fixture tests and live CLI checks green | 12 setup tests, 7 run tests, isolated `setup` twice with no new backup, token URL on launcher, README corrected |
| U10 | Packaging and lift | release, systemd, updater replacement | `rust/`, CI, release files | open | pure binary replay, no PyO3 in `cargo tree` |

## Current wave: U0 and U10

Waves 7 and 8 and `setup`/`run` are on the branch with a green gate. What remains
before cutover:

1. App cases: reconstruct CLI and HTTP cases from `tests/` and recorded traces,
   run twice, and replay the Rust binary at 100%. No unit is marked done until
   this passes (ADR-006, ADR-007).
2. Lift: the workspace still contains the five PyO3 bridge crates. `ov-app`
   links none of them (`cargo tree -p ov-app` has no PyO3), but the workspace
   build still compiles them. U10 removes `cdylib`, PyO3, generated wrappers and
   shadows; `cargo tree` of the final binary must stay clean.
3. Packaging: the wave 8 systemd unit is present; the release tarball, checksum
   and rollback note follow U10.
4. Dashboard replay: the launcher now passes `?token=` and `/api/status` answers
   200 with the token and 401 without it; the full dashboard route replay is
   still owed.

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

## Open questions

1. Dependency approval for U9 and U8: `toml_edit` for comment-preserving Jcode
   edits, `time` for microsecond backup names, `base64` for vision and prober
   images. No new dependency is used before the owner's approval. U0 does not
   need them.
2. `main` protection is separate work, recommended before the first porting
   commit. It is not part of the porting diff and must not block U0.
3. README corrections for setup: it claims Codex and Grok config are written,
   while the code writes only opencode and Jcode. The correction ships with U9.

## Out of scope

`graph_engine`, `scripts/`, the `validate_models` CLI, the `soak` CLI, the Python
updater, Redis multi-node sync and the native desktop shell. The shared probe
core and the dashboard remain in scope.

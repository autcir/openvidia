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
| U7 | Waves 7 and 8 | model choice, compaction, prober, script | `ov-app`, `ov-probe` patches | recovered on `lavoro/port-rust-puro` | fmt, clippy, workspace tests green; app replay pending |
| U8 | Model options, thinking, test-model | `model_options`, `webui` routes, `soak` wiring | `ov-app`, `ov-probe` | recovered with wave 7; dashboard replay green | `/api/test-model`, thinking, effort and fallback routes present; 9 dashboard route cases and the browser report `docs/rust/collaudo-2026-12-09.md` |
| U9 | `setup` and `run` | `__main__.py` | `ov-app` CLI and config | ported; app replay pending | 12 setup tests, 7 run tests, isolated `setup` twice with no new backup, token URL on launcher, README corrected |
| U10 | Packaging and lift | release, systemd, updater replacement | `rust/`, CI, release files | lift done; package built; release workflow attaches it | no PyO3 in lock/tree/binary, release 5.9 MB; tarball 2.9 MB with SHA-256, installer, unit and rollback note; isolated install served health/ready/status/dashboard; tag job builds and attaches |

## Current wave: U0, then packaging

The lift is done: six pure crates, no PyO3 in the lock, the tree or the binary.
Waves 7 and 8 and `setup`/`run` are on the branch with a green gate. What remains
before cutover:

1. App cases: reconstruct CLI and HTTP cases from `tests/` and recorded traces,
   run twice, and replay the Rust binary at 100%. No unit is marked done until
   this passes (ADR-006, ADR-007). Dashboard routes and the three protocol
   streams already replay; the CLI and the remaining HTTP edges are open.
2. Dashboard replay in a browser with the real token: the launcher passes
   `?token=` and `/api/status` answers 200 with the token and 401 without it;
   the full route replay is still owed.
3. Packaging: the wave 8 systemd unit is present; the release tarball, checksum
   and rollback note are still owed.
4. `main` protection: separate from the port diff; before the first cutover PR.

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

Historical documents `docs/rust/ANALYZE*`, `docs/rust/ESITO-ONDATA-*`,
`docs/rust/PASSAGGIO-FINALE.md` and `docs/rust/PIANO-RUST.md` describe the
PyO3-scaffolding phase. They are records, not current instructions. Current
truth: this map, `DECISIONS.md`, `HANDOFF.md` and
`docs/rust/REVISIONE-ABLATIVA-FINALE-2026-12-09.md`.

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

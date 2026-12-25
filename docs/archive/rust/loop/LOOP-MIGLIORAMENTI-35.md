# OpenVidia improvement loop: 35 items

This file is the queue for the recurring improvement loop. The loop handles
exactly one item per run, in numeric order, and never starts a second item while
one is `in_progress`.

Status values: `pending`, `in_progress`, `done`, `blocked`.

The loop must add the test that proves the change, update the row with the
commit and evidence, and push each commit before moving on. A task that needs a
product decision or a new dependency is marked `blocked` with the reason instead
of being guessed. Tasks are independent unless their acceptance criteria say
otherwise.

| # | Priority | Task | Acceptance |
| ---: | --- | --- | --- |
| 1 | P0 | Make `/api/status` and `/api/stats` honest about upstream health, rotations and active key. | Done in `40a45d4`: `/api/status` reports breaker `status`/`healthy`/`total`/`endpoints`; `/api/stats` reports measured `rotations` and `active_index`; `/api/keys/stats` adds `last_served_model`. 314 workspace tests, 29 dashboard tests, Clippy and fmt green. |
| 2 | P0 | Activate vision in Responses and Messages from verified model proof. | Done: shims read fresh `vision=true` from `model-proof.json`; Responses translates `input_image`; Messages and Responses tests cover forwarded and placeholder cases. |
| 3 | P0 | Start the opt-in live-catalog cycle from the foreground process. | Done: `main` starts it, only the exact value `1` enables it, and a paused-time test proves the 60 s delay plus the 24 h interval. |
| 4 | P0 | Implement `timeouts.json` precedence for connect, read, write and pool timeouts. | Done: `ov-config-core::timeouts` reads the file, accepts positive finite numbers, falls back per key, and `AppState` passes connect/read into the client. Tests cover defaults, overrides and malformed input. |
| 5 | P0 | Remove or complete every README claim that does not match the binary. | Done: README now states the Rust runtime, browser dashboard, no `update`, no tray, no Redis, and `timeouts.json` behavior is implemented. Handoff records the review. |
| 6 | P1 | Extend provider fallback to Responses and Messages when policy allows it. | Done: non-streaming Messages and Responses use the provider fallback before output and return `x-openvidia-provider`; streaming forms never replay. The route test covers both paths. |
| 7 | P1 | Add a bounded retry after a queue `503` for clients that do not retry. | Blocked: Python and the released binary return `503` + `Retry-After` and leave the retry to the client. A proxy-side wait changes latency semantics and needs a product decision. |
| 8 | P1 | Add per-model and global in-flight limits. | Done as an opt-in global cap: `OPENVIDIA_MAX_IN_FLIGHT` is off by default, excess requests get `429` + `Retry-After`, and the permit is released on drop or client disconnect. A unit test covers the boundary and release. |
| 9 | P1 | Record per-key rotation and served-model metrics. | Done with item 1: `/api/stats` has measured rotations, `/api/keys/stats` has `active_index` and `last_served_model`; pool and route tests cover the counters. |
| 10 | P1 | Make the live catalog cycle configurable and budgeted. | Done: `OPENVIDIA_LIVE_CATALOG_INTERVAL_HOURS` and `OPENVIDIA_LIVE_CATALOG_MAX_MODELS` are read with defaults, and a saturated pool skips the cycle. Tests cover invalid values, the schedule and the skip. |
| 11 | P1 | Add a sanitized recorded NVIDIA catalog case to the route replay. | Done: the catalog replay uses real Next Flight HTML fixtures (list and detail) and a case where the page schema is unsupported, so missing fields stay visible without a live call. |
| 12 | P1 | Add a Windows and macOS check or declare Linux-only support. | Blocked: hosted runners need GitHub billing, which is outside this repository. The release is Linux x86_64; macOS/Windows claims stay unproven. |
| 13 | P1 | Make the tarball reproducible and attestable. | Done: `package.sh` fixes `SOURCE_DATE_EPOCH`, mtimes and tar ordering; two builds at epoch 1700000000 produced the same SHA-256. The release job now attests the tarball. |
| 25 | P2 | Remove the viewport zoom block. | Done: the viewport keeps only `width=device-width, initial-scale=1`; a dashboard test rejects `user-scalable=no` and `maximum-scale`. |
| 26 | P2 | Declare the dark-first theme and verify both themes. | Done: dark stays the default because this is a developer utility panel; both themes ship and a test asserts the light palette plus the reduced-motion rule. |
| 14 | P1 | Restore a controlled deployment workflow for tagged Rust releases. | Blocked: the production switch is an owner action. The repository cannot prove the target host, unit name or rollback window. |
| 15 | P2 | Add a bounded soak test with real or mock streams. | Blocked: a meaningful soak spends provider quota and runs beyond the interactive test window. It needs an explicit owner-approved duration and budget. |
| 16 | P2 | Test a real client disconnect in the middle of a stream. | Done: `stream_lifecycle.rs` drops a real response mid-stream and asserts claim release, closed circuit and a live listener. |
| 17 | P2 | Replay fragmented SSE through the full proxy. | Done: `stream_lifecycle.rs` writes the same SSE in 7-byte chunks and asserts order plus `[DONE]`. |
| 20 | P2 | Handle SIGTERM and SIGHUP explicitly. | Done: `stop_signal` waits on Ctrl-C, SIGTERM or SIGHUP and drains within the grace period. A real release binary answered health, exited on SIGTERM and released :1988. |
| 18 | P2 | Test two proxy processes sharing one config directory or document the refusal. | Done: `foreground` takes an exclusive `proxy.lock` on the config dir and refuses with a clear error. A process test starts one server and asserts the second exits 1. |
| 19 | P2 | Harden `model-proof.json` against concurrent writes. | Done: locked unique temporary plus rename; a four-thread test reads and parses the file while writers run. |
| 21 | P2 | Add optional structured logs. | Done: `OPENVIDIA_LOG_FORMAT=json` writes `{"ts","msg"}` on stderr, default stays text, and the test proves keys are redacted. |
| 22 | P2 | Add a model-health view to the dashboard. | Done: a Model health section shows requests, success, failure rate, median TTFT, timeout counters and circuit state, with empty and error states. A DOM test covers both. |
| 23 | P2 | Show the served model after a failover in the dashboard. | Done: the model list already shows `N failovers 24h` plus the circuit badge from `/v1/models`; a DOM test now covers it. |
| 24 | P2 | Give every dashboard section a loading, empty and error state. | Done: models, keys, activity, model health and the upstream badge each have loading, empty and error paths; the existing and new DOM tests exercise them. |
| 25 | P2 | Remove the viewport zoom block. | Done: the viewport keeps only `width=device-width, initial-scale=1`; a DOM test rejects `user-scalable=no` and `maximum-scale`. The full 200% visual replay stays a manual release check. |
| 26 | P2 | Declare the dark-first theme and verify both themes. | Done: dark stays the default because this is a developer utility panel; both themes ship, and a DOM test asserts the light palette and the reduced-motion rule. Focus contrast is covered by the manual release check. |
| 27 | P2 | Add the browser dashboard replay to CI. | Blocked: the runner does not provide Obscura/headless Chrome as a documented prerequisite. The replay stays a manual release check. |
| 28 | P2 | Add dependency vulnerability scanning. | Blocked only for CI: the policy is `rust/deny.toml` and `serde_json` 1.0.157 fixes RUSTSEC-2026-0649/0650/0659 locally. `soliso` has no `cargo-deny`; installing a server tool needs owner approval. |
| 29 | P2 | Add `cargo machete` to CI. | Done: the Rust CI job runs `cargo machete rust`; `soliso` already has it, and the workspace is clean. |
| 30 | P2 | Mark historical Rust migration documents as archived. | Done: moved to `docs/archive/rust/` with a README banner; cross-references updated. |
| 31 | P2 | Align `AGENTS.md`, `rust/MAP.md` and `docs/archive/reports/HANDOFF-2026-12-09.md` with Rust-only `main`. | Done: branch, cutover and Python statements now describe `main` as Rust only; remaining gaps point to the live queue. |
| 32 | P2 | Choose and implement the Rust release line. | Done: workspace and package are `3.0.0`, CHANGELOG has the Rust-only release note, and the release job builds `v3.0.0`. The Python `v2.x` tags stay as history. |
| 33 | P2 | Add a one-command Python rollback script. | Done: `scripts/torna-a-python.sh` checks out `python-final`, records the Python PID, waits for `/health` and restores Rust on failure; `--prova` is clean, `--rust` restores. |
| 34 | P2 | Decide the installed Python service fate. | Done as a decision: the installed legacy unit is kept only for the documented one-release rollback, is not enabled on boot, and the rollback script never enables it. The Rust unit is the only one enabled. |
| 35 | P2 | Remove Python residue from the working tree and ignore rules. | Done: no tracked `.py`, `pyproject.toml` or `uv.lock`; `openvidia.egg-info` and `__pycache__` are absent. The remaining Python ignores are harmless build artefacts and stay documented. |

## Run contract

- Read this table, pick the lowest-numbered `pending` item. If one row is
  `in_progress`, stop and report that instead of starting another.
- Change only what the item needs. Add or update the closest test first, then
  run the focused test, workspace test, Clippy and the dashboard test when the
  change touches the browser.
- Update the row with status, commit and a one-line evidence pointer. Do not
  mark `done` without a command result.
- Commit in English, run gitleaks on the same command line as the push, and push
  the same branch. One item per commit.
- If the item needs a product decision, a new dependency or a production change
  outside the repository, set `blocked` with the reason and continue with the
  next item on the following run.
- When all rows are `done` or `blocked`, pause and remove the loop automation
  and report the final table.

# Outcome of wave 8 (Python → Rust switch)

Nothing here was compiled or run by the author: the coordinator builds and tests
(`cargo fmt` was applied; clippy, tests and live checks are pending).

## 1. Retired active model
`rust/crates/ov-app/src/activemodel.rs`: at start (checking the live API list) and every
60 s (checking the circuit, which a 410 opens), a retired or unlisted active model is
replaced by the first usable preset, then by a model with fresh passing evidence, never
by catalog presence alone. The result is held in memory and written to `active_model`.
**Discrepancy with the mandate:** the Python tree has no such startup repair. It only
resolves the alias lazily (`openvidia/proxy_app.py:56-70`) and persists a manual choice
(`openvidia/webui.py:247-248`); per-request swaps respect `fallback: off` (`proxy_app.py:858`).
So this is new behaviour matching the described outcome, not a port. Tests:
`activemodel.rs` (pure rules) and `app.rs::retired_active_model_is_moved_and_persisted`.

## 2. `responses` stream
The Rust translator already emits the same event types as `responses_shim.py`
(`created`, `in_progress`, `output_item.added`, `output_text.delta`, `output_text.done`,
`output_item.done`, `function_call_arguments.*`, `completed`); **neither** emits
`content_part.added/done`, so none were added. The probable source of 53 vs 31 events is that
Python passes upstream SSE comment lines through (`responses_shim.py`, stream loop,
`if line.startswith(":")`) while Rust dropped them. `shims.rs::pump` now relays them for
`responses` only (Messages still drops them). Unconfirmed: re-count events on the same
"Conta da 1 a 5" request; if the gap remains, capture both streams and diff.

## 3. Keys check
`keycheck.rs`: `/api/status` reports `keys_file_differs` (set comparison of memory vs
`keys.json`), and a 30 s watcher logs each change once. Dashboard key writes use
`config::write_locked` (exclusive `keys.json.lock`, per-process temp name, fsync, rename;
test with 8 writer threads), the Rust equivalent of the atomic write in Python `config.atomic_write`.

## 4. Switch
`packaging/systemd/openvidia-rs.service` and `scripts/passa-a-rust.sh`
(`--prova`, default switch, `--indietro`). The switch builds in release, installs the binary,
stops `openvidia.service`, starts the Rust unit, checks `/ops/health` and a chat with
`openvidia` and with `thinkingmachines/inkling-2-small`, and returns to Python on any failure.
The script is only syntax-checked (`bash -n`). Whether `/ops/health` needs the token is
unverified; the script sends it when the file exists.

## Before switching the Python off for good
- Build, clippy, tests and `--prova` on the coordinator's machine.
- Re-measure `responses` event counts; decide whether the startup repair is wanted at all
  (it is new behaviour).
- `setup` and `run` are still Python-only in `openvidia-rs`.
- Keep `openvidia.service` installed and `--indietro` tested for at least a few days.
- Dashboard add/remove still overwrites `keys.json` from memory, so a drifted file is
  flagged but not repaired.

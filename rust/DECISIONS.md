# OpenVidia Rust port: decisions

One section per decision, numbered in order and never renumbered. A changed
decision gets a new ADR that supersedes the old one. The plan state is in
`MAP.md`; domain names are in `GLOSSARY.md`.

## ADR-001: Base the port on `main`

Status: accepted (2026-12-09)

Context: `main` has a ten-crate workspace at `rust/`, and
`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked
-- -D warnings` and `cargo test --workspace --locked` are green. `feat/rust-zero`
is a separate 4.5k-line tree under `rust-zero/` with its own server. `feat/full-rust`
adds the pure `ov-config-core` foundation. `lavoro/rust-ondata-7` and `-8` add
compaction, automatic model choice and the network prober.

Decision: `main` is the only integration base. Recover unmerged work one unit
at a time, with a gate and replay result for each. Keep `feat/rust-zero` as a
read-only reference, never as a second product line.

Consequences: no merge in block. A recovered patch that still assumes the PyO3
bridge crates is adapted to the pure core before it enters.

## ADR-002: Binary scope

Status: accepted (2026-12-09)

Context: the product path is the HTTP server, the dashboard, the client-facing
shims and the commands users run. Some Python modules are separate libraries or
operational tooling.

Decision: the Rust binary owns the HTTP server (`/v1/*`, `/health`, `/ready`,
`/api/*`, `/ops/*`, dashboard), `foreground`, `serve`, `setup` and `run`.
`update` is replaced (ADR-004). `graph_engine`, `scripts/`, the
`validate_models` CLI and the `soak` CLI stay outside the first binary; the
shared probe core is ported in `ov-probe`.

Consequences: the binary is the product, not a library dump. The out-of-scope
modules remain in the repository as reference and tooling.

## ADR-003: Browser dashboard, no native desktop shell

Status: accepted (2026-12-09)

Context: the Python desktop uses PyQt6 and pywebview for a native window and a
system tray. The README presents a desktop app, and PR #15/#16 fixed the tray.
Replacing that shell in Rust is a separate project and does not affect protocol
compatibility.

Decision: the first pure Rust release serves the dashboard and opens the
system browser. It has no embedded native window and no tray. The release notes
state this is a conscious regression. The launcher opens `http://localhost:1919`
and reports whether a server is already running instead of starting a second one.

Consequences: desktop-only behavior is removed until a later native shell. The
dashboard and all HTTP behavior remain.

## ADR-004: Replace the Python updater with binary releases

Status: accepted (2026-12-09)

Context: the Python updater downloads a wheel, builds an environment and swaps
it. That mechanism has no meaning for a static Rust binary.

Decision: publish binary artifacts with checksums and a documented rollback to
the previous release. The first release does not self-update. `openvidia update`
is not part of the first binary.

Consequences: upgrades are explicit. The release process owns artifact
verification and rollback.

## ADR-005: Redis stays out of the first pure binary

Status: accepted (2026-12-09)

Context: Redis is an optional cross-node synchronization feature. It is not on
the request path in standalone mode and adds a network client to prove.

Decision: the first pure binary runs standalone. The pure Redis framing code
already ported may stay behind a disabled feature; no Redis client is linked.

Consequences: multi-node sync is not a first-release feature. Standalone
behavior is unchanged.

## ADR-006: Equivalence bar

Status: accepted (2026-12-09)

Context: OpenCode, Codex CLI and Claude Code consume different protocols and
depend on exact status codes, headers and stream events. Python and Rust differ
in JSON key order, float formatting and log wording.

Decision: behavior must match at the app edges:

- HTTP status, relevant headers and JSON shapes.
- SSE event order, stream termination (`[DONE]` and protocol-specific
  terminators), fragmented tool calls across chunks, and behavior when the
  client disconnects.
- Configuration files, environment variables, CLI arguments and exit codes.
- Integers and strings exactly; floats in scoring within `1e-9`.
- JSON whitespace is not part of the contract unless a client is proved to
  depend on it.
- Log wording may differ; secret redaction and security invariants may not.

Consequences: a mismatch is a port bug, not a case to normalize. A deliberate
difference needs a new ADR and a `known-diffs.jsonl` entry.

## ADR-007: Client compatibility is a release gate

Status: accepted (2026-12-09)

Context: the README promises OpenCode, Codex CLI and Claude Code compatibility.
The audit treats that promise as a release requirement.

Decision: before cutover, record sanitized real exchanges for each client
against the Python app, replay them against the Rust binary at 100%, and run one
short deterministic live smoke test per client with a cheap model and an
explicit request cap. Linux x86_64 is the first target, with a tarball, checksum
and systemd user unit. The Python package remains the documented rollback for
one release, using the same configuration directory and key files.

Consequences: protocol tests with a mock upstream are necessary but not
sufficient. Live tests consume free-tier quota and must be bounded.

## ADR-008: Checkpoints and cutover

Status: accepted (2026-12-09)

Context: the port spans multiple sessions and several crates.

Decision: report at the end of each wave and wait for the owner's go-ahead, never
mid-unit. Cut over only after the pure binary passes replay at 100% and a release
candidate has run beside Python. The owner decides the production switch.

Consequences: no silent default change. Every wave has a written result and a
rollback point.

## ADR-009: `setup` and `run` file contract

Status: accepted (2026-12-09)

Context: `setup` edits files owned by other tools. A mistake breaks real clients
without failing any proxy test. The current Python behavior is narrower than the
README claims.

Decision: reproduce the current file contract exactly, or equivalently after
parsing where formatting is not user-visible:

- `setup` writes `$XDG_CONFIG_HOME/opencode/opencode.json` (or
  `~/.config/opencode/opencode.json`), adding the `openvidia` provider, model,
  compaction defaults, default model and small model only when unset, and
  removing a stale localhost `nvidia` provider.
- `setup` writes `~/.jcode/config.toml`, adding the `openvidia` provider and
  default values only when unset, while preserving comments and formatting.
- `setup` creates `~/.config/openvidia/proxy_config.json` when missing.
- `setup` does not write Codex, Claude Code or Grok configuration. The README
  statements that say it does are wrong and must be corrected.
- `run` writes nothing. It sets the documented environment variables for one
  child process and execs the client; `cli_targets.json` can override the table.
- Every write is atomic, backed up first, mode `0644` for client files, and
  idempotent. An unparseable config is left untouched and reported.
- Backups keep the last five, with microsecond timestamps, mode `0600`.

Consequences: porting `setup` needs a comment-preserving TOML editor. `toml_edit`
is the candidate dependency and needs owner approval before use. The tests in
`tests/test_cli.py` are the behavioral reference, including idempotence,
backups, comment preservation and refusal to steal a user's choices.

## ADR-010: Recovery order

Status: accepted (2026-12-09)

Context: the unmerged waves and the pure-core work touch the same files.

Decision: recover in this order:

1. App cases and front-door parity.
2. Pure `ov-config` core, starting from `ov-config-core` on `feat/full-rust`.
3. `ov-models` and `ov-catalog`, then `ov-failover` and `ov-state` without Redis.
4. `lavoro/rust-ondata-7` and `-8`: model choice, prober and compaction.
5. Model options and thinking, `/api/test-model`, then `setup` and `run`.

Consequences: lower crates are pure before the higher waves land. Wave 7 and 8
do not reference PyO3 or the bridge crates; they are pure `ov-app`/`ov-probe`
patches. They still touch `ov-app::config`, `forward`, `swap` and `main`, so they
are rebased onto the pure config/state crates rather than imported unchanged.

## ADR-011: PyO3 only as a shadow, never in the final binary

Status: accepted (2026-12-09)

Context: five crates (`ov-config`, `ov-models`, `ov-failover`, `ov-catalog`,
`ov-state`) are PyO3 extension modules used to compare Rust with Python. The
pure app must not link Python.

Decision: keep the PyO3 wrappers only for coexistence and shadow tests. Move the
pure logic behind them into plain libraries the app uses. At lift, remove
`cdylib`, PyO3, generated wrappers and shadows; the final binary is pure Rust.

Consequences: the bridge crates are migration scaffolding, not product
dependencies. A `cargo tree` of the final binary must contain no PyO3.

## ADR-012: Honest fallback policy remains product law

Status: accepted (2026-12-09)

Context: PR #20 introduced an honest fallback: no silent switch to a weaker
model, a visible `X-OpenVidia-Failover` header, `503` with `Retry-After` when no
equal-or-stronger model exists, and `X-OpenVidia-Strict-Model` honored.

Decision: preserve that policy exactly in Rust. A fallback may never produce
duplicate output after the client has received bytes.

Consequences: the failover unit is ported before the higher-level routing
changes. Any proposal to weaken it needs a new ADR and the owner's decision.

## ADR-013: `ov-app` is the front door; use rust-anything for measurement

Status: accepted (2026-12-09)

Context: `rust/crates/ov-app` already owns the entry point, server, dashboard,
shims and CLI. The rust-anything whole-app guide expects a `rust/app` crate
created by `app front-door` and wired by `app wire`.

Decision: keep `ov-app` as the front-door crate. Do not scaffold a second app.
Use `rust-anything app record` and `app replay` for the app contract, and
`record`, `diff`, `bench`, `shadow` and `gate` for units. Apply the lift
checklist manually and prove the result with `app replay` on the final binary.
Create `rust/app` only if a later tool step requires that exact path.

Consequences: the fallback rate is replaced by a coverage table of routes and
commands served by Rust. The final proof is the pure binary replay, not a
scaffolder-generated fallback.

## ADR-014: Python is reference only, outside the Rust build

Status: accepted (2026-12-09)

Context: the owner requires the product and the working loop to be Rust only. A
temporary Python venv was created to run the reference for recording and was
removed. The Python package remains in the repository as source reference.

Decision: the Rust build, tests and CI do not execute Python and do not depend
on a Python environment. The Python source and tests are read as a
specification. Sanitized client exchanges recorded outside this repository may
be imported as plain case data. The release gate in ADR-007 remains: imported
recordings and live client smoke tests must pass.

Consequences: U0 reconstructs app cases from the Python test suite and imported
traces instead of running `app record` in this repository. This is a known
limitation of the parity proof until the owner provides sanitized traces or
authorizes an external recorder.

## ADR-015: `toml_edit` approved for `setup`

Status: accepted (2026-12-09)

Context: ADR-009 requires a comment-preserving editor for `~/.jcode/config.toml`.
A hand-written textual editor would skip or corrupt valid TOML shapes.

Decision: the owner approved the `toml_edit` crate as the only new dependency for
`setup`. It is a build-time Rust library; the final binary remains pure Rust.

Consequences: `setup` edits Jcode through `toml_edit` and keeps comments and
formatting. No other new dependency is approved.

## ADR-016: Lift executed; max-performance release profile

Status: accepted (2026-12-09)

Context: ADR-011 kept five PyO3 bridge crates as migration scaffolding. The
binary linked none of them, but the workspace still compiled them and the map
still listed them as porting units. The owner asked for Rust only and maximum
performance.

Decision: remove `ov-config`, `ov-models`, `ov-failover`, `ov-catalog` and
`ov-state`, with their shadows, generated wrappers and `cdylib` targets. The
product lives in six crates: `ov-app`, `ov-config-core`, `ov-http`, `ov-probe`,
`ov-protocol`, `ov-rotation`. The release profile uses fat LTO, one codegen unit
and stripped symbols. `panic = "abort"` is not used: a panic in one request must
not kill the proxy. `target-cpu=native` is not used: the release binary must run
on other machines.

Consequences: `Cargo.lock`, `cargo tree -p ov-app` and the binary contain no
PyO3 or Python. `cargo machete` is clean. U2-U5 are no longer bridge-crate
units; their product behavior stays in the six crates and is gated by U0
replay. The release binary is 5.8 MB, answers `/health` in 16 ms and uses
8.7 MB of RSS when idle on this machine; evidence is in
`docs/archive/reports/REVISIONE-ABLATIVA-FINALE-2026-12-09.md`.

## ADR-017: The project is called TeamSwarm

Status: accepted (2027-01-02)

Context: the proxy and the team of workers became one program in 4.2.0. The
name OpenVidia described only the first part, and only its first provider.

Decision: the project, the command, the release files, the systemd unit and the
site take the name TeamSwarm from 5.0.0. Names that other programs or saved
settings depend on stay as they are: the configuration and data folders, the
`OPENVIDIA_*` variables, the `x-openvidia-*` headers, `"service": "openvidia"`
in `/health`, the model alias and provider id `openvidia`, the plugin ids and
the `ov-*` crates. The installers keep `openvidia-rs` as a link to `teamswarm`.

Consequences: an upgrade needs no change in any client. The old systemd unit is
replaced only when the installer runs with `--service`, which copies its
overrides and keeps a backup. Renaming the folders or the headers would need a
migration in every client and is not planned.

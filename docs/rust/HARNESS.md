# Native harness (Rune desktop + TeamSwarm runtime)

`openvidia-harness` is the native Rust harness in this workspace. It is like
herdr in shape: one persistent runtime owns projects, sessions, worker
processes and state; the Rune client is one front over that runtime. The
OpenVidia multi-provider engine is embedded in the same process as the bridge,
and the TeamSwarm order engine is ported to Rust instead of running as a Node
plugin or sidecar.

## Binary and commands

```bash
cargo build --release -p ov-harness --bin openvidia-harness
openvidia-harness                         # native Rune desktop window
openvidia-harness --snap out.png          # headless PNG of the desktop client
openvidia-harness --snap out.png --scene providers
openvidia-harness serve --root .          # headless runtime + embedded bridge
openvidia-harness status --root .         # JSON state
openvidia-harness scan --root .           # rounds and orders, no state written
openvidia-harness validate --root .       # exit 1 when an order is invalid
```

`serve` starts:

- the OpenVidia multi-provider engine and its OpenAI/Anthropic/Responses/CloudCode
  bridge on `--proxy-port` (default `1919`) in the same process;
- the harness JSON API on `127.0.0.1:--api-port` (default `1918`), guarded by
  the same `control_token` as the proxy;
- a refresh loop that snapshots the proxy providers, free catalog and bench
  quality into `harness-state.json`.

The dashboard web UI remains available on the proxy port as a compatibility
surface. The native desktop client is the primary harness UI.

## Crates and boundaries

| Module | Responsibility |
|---|---|
| `ov-harness/src/config.rs` | `.teamswarm/config.json`: gates, sandbox, giri |
| `ov-harness/src/order.rs` | TeamSwarm order front matter, numbered steps, CHECK list, `quando` matching and gate expansion |
| `ov-harness/src/round.rs` | discovery of `docs/squadra/giro-*/<role>.md`, sorted and validated |
| `ov-harness/src/select.rs` | free-only model selection from the live OpenVidia catalog and bench quality |
| `ov-harness/src/state.rs` | persisted `harness-state.json`: projects, rounds, workers, events, bridge snapshot |
| `ov-harness/src/runtime.rs` | project scan, worker planning, child-process supervision with logs, native gate execution |
| `ov-harness/src/server.rs` | token-protected axum API and embedded proxy/bridge startup |
| `ov-harness/src/ui.rs` | Rune desktop client: Board, Providers and Workers views, headless scenes |

The existing TeamSwarm formats stay compatible: projections read the same
`.teamswarm/config.json` and `docs/squadra/giro-N/*.md` files, including the
front matter keys `modello`, `tipo`, `file`, `leggi` and `base`, `GOAL:`,
numbered steps and `CHECK:` bullets. Invalid or vague orders are refused before
a worker is planned.

## State and API

Default state directory: `~/.local/share/openvidia/harness/` (or
`XDG_DATA_HOME`). It contains `harness-state.json` and `logs/<worker>.log`.
The file is written atomically with mode `0600`.

The API routes are `/health`, `/api/state`, `/api/projects`,
`/api/projects/rescan`, `/api/orders/validate`, `/api/workers/plan`,
`/api/workers/{id}/start`, `/api/workers/{id}/stop`,
`/api/workers/{id}/gate` and `/api/workers/{id}/log`. `/health` is public on
loopback; every `/api/*` route requires `X-OpenVidia-Token` or `?token=`.
Prompts, key values and logs are not rendered as markup by the Rune client.

## Rune dependency

Rune is pinned to one `dev` revision in `rust/Cargo.toml`:

`7bd7367cc8ca07f46ae8c80793c07e23f1ff0783`

The desktop client uses Rune features for accessibility, animation, embedded
fonts, full runtime, headless rendering, JSON, layer effects, partial damage,
PNG, retained paint, text editing/selection, tooling, virtual lists, WOFF2 and
X11. The Windows package job still builds only `ov-app`, while the Rust CI job
checks and tests the whole workspace including `ov-harness`.

## Path to full agent parity

The first complete slice is in place: native TeamSwarm domain, persistent state,
worker supervision, gate execution, embedded multi-provider bridge, HTTP API and
Rune UI with three views and headless screenshots. The next steps extend the
same crate boundaries: PTY/terminal panes in the runtime (reusing the herdr
session model), worktree copies per worker, round execution with automatic
gate/correction loops and report ingestion, and richer Rune panes for logs and
side-by-side diffs. No Node or Python sidecar is required for any of it.

# Native harness (Rune desktop + TeamSwarm runtime)

`openvidia-harness` is the native Rust harness in this workspace. It is like
herdr in shape: one persistent runtime owns projects, sessions, worker
processes and state; the Rune client is one front over that runtime. The
OpenVidia multi-provider engine is embedded in the same process as the bridge,
and TeamSwarm is ported to Rust: `.teamswarm`/`.squadra` rules, order files,
`docs/squadra/giro-N/*.md`, `~/.cache/teamswarm` state files and the `teamswarm`
CLI. There is no Node or Python sidecar in the round path.

New here? [ORDERS.md](ORDERS.md) goes from a failing check to a fixed file.

## Binaries and commands

```bash
cargo build --release -p ov-harness --bins
openvidia-harness                         # native Rune desktop window
openvidia-harness --snap out.png          # headless PNG of the desktop client
openvidia-harness --snap out.png --scene providers
openvidia-harness serve --root .          # headless runtime + embedded bridge
openvidia-harness status --root .         # JSON state
openvidia-harness scan --root .           # rounds and orders, no state written
openvidia-harness validate --root .       # exit 1 when an order is invalid
teamswarm docs/squadra/giro-N --parallelo 2 --minuti 20
teamswarm --stato [--json] | --stato-json
teamswarm --voto [--notte] [--json]
teamswarm --guardia --una-volta [--solo-leggi] [--senza-richiami]
teamswarm --controlla docs/squadra/giro-N
teamswarm --avvia <nome> --cwd <dir> --ordine <file> [--modello <testo>]
teamswarm --scrivi-a <agente|tutti> "testo" [--rispondi-a <id>] [--come <nome>]
teamswarm --posta [<agente>] | --bacheca | --chiudi [<nome>|--tutti-finiti]
teamswarm --scegli [tipo] [file...] | --provider
teamswarm --bozza <giro> <ruolo> <file...> [--leggi a,b] [--scopo "..."]
teamswarm --lezione "<riga>" --prova "<comando o file>" [--ruolo X] [--squadra]
teamswarm --sincronizza | --verifica | --installa-timer
teamswarm --roadmap | --spunta <ID> "<prova>" | --grafo [file]
teamswarm --sonda [modelli...] | --limiti [modelli...] [--massimo=N]
teamswarm --benchmark-pubblici | --ottimizza [--secco] | --prova-guardia
teamswarm --compito-nuovo ... | --prendi | --lascia | --fatto | --blocco | --registro | --pulisci
```

`openvidia-harness teamswarm ...` runs the same CLI without a second binary.
`openvidia-harness serve --root DIR` starts the embedded OpenVidia
multi-provider engine and the token-protected harness API on loopback, with a
refresh loop that snapshots providers and free models into
`~/.cache/teamswarm/harness/harness-state.json`.

## Crate layout (`rust/crates/ov-harness/src`)

| Module | Responsibility |
|---|---|
| `paths.rs` | TeamSwarm paths (`~/.cache/teamswarm`, legacy `.cache/squadra`), globs, git helpers |
| `config.rs` | `.squadra`/`.teamswarm` config merge, project rules, vertical base roles |
| `order.rs` | order front matter, numbered steps, CHECK validation, worker prompt, profile and report format |
| `round.rs` | discovery of `docs/squadra/giro-*/<role>.md` |
| `model.rs` | free-model selection from OpenCode's configured models and TeamSwarm's `sonda.json`/`banco.json`/`provider-stato.json`; probe recording |
| `worker.rs` | headless OpenCode process supervision (`opencode run --standalone --auto --format json --session`), hard timeout, log and readable text extraction |
| `swarm.rs` | the round engine: validation, overlap check, per-worker `git archive` copy, profile/order files, run and up to 2 gate corrections, assigned-file patch application, logs, patches, `RAPPORTO.md`, resume state, UI state |
| `bacheca.rs` | shared `bacheca/messaggi.jsonl` noticeboard, secret filter, threads, `--scrivi-a`/`--posta` |
| `vote.rs` | 0-10 worker vote with the TeamSwarm weights and parts, `--voto` table/JSON and history |
| `guard.rs` | one-shot guard pass: closing finished workers once, unsaved-file and idle reminders, deadline reminder, `guardia.log`, `richiami.jsonl`, `chiusi.log`, `guardia-stato.json`, `stato.md` |
| `status.rs` | read-only `--stato`/`--stato-json` view over workers, outcomes, worktrees, messages and votes |
| `cli.rs` | the `teamswarm` command line used by skills, systemd timers and scripts |
| `runtime.rs` | legacy UI runtime/API used by `serve` and Rune plus the worker stop endpoint |
| `server.rs` | token-protected axum API and embedded proxy/bridge startup |
| `ui.rs` | Rune desktop client: Board, Providers, Workers; live worker status, report, last log lines, Stop; "Avvia giro" starts a real round |

## Compatibility contract

- Reads and writes the same project inputs: `.teamswarm/config.json`,
  `.squadra/config.json`, `.teamswarm/progetto.md`, `.teamswarm/ruoli/*.md`,
  `docs/squadra/giro-N/<role>.md`, roadmap pages and `docs/esiti` conventions.
- Uses the same cache paths: `~/.cache/teamswarm` (with the legacy
  `~/.cache/squadra` fallback), `ripresa/`, `provider-stato.json`,
  `provider-storico.json`, `sonda.json`, `banco.json`, `bacheca/messaggi.jsonl`,
  `guardia.log`, `richiami.jsonl`, `chiusi.log`, `guardia-stato.json`,
  `stato.md`, `operai.json`, `esiti/*.json`.
- Same model IDs and provider mapping as OpenCode (`openvidia/...`,
  `tokenrouter/...`, `openrouter-free/...:free`, `opencode/...-free`).
- Worker text is stored in `JSONL` OpenCode event logs; Rune shows readable
  text extracted from those logs.
- `TEAMSWARM_CACHE_DIR`, `TEAMSWARM_OPENCODE_BIN` and
  `TEAMSWARM_SENZA_SONDA=1` allow isolated tests and probes.

## First delivery slice and next slices

The first slice is a real end-to-end round with the `teamswarm` CLI and Rune:
order validation, per-worker copies in `~/.cache/teamswarm/<giro>-<ts>/`,
free model choice, headless OpenCode workers, gate with corrections, assigned
file collection and application, `RAPPORTO.md`, resume state, `--stato-json`,
`--voto`, `--guardia --una-volta`, `--scrivi-a`/`--posta`, `--controlla` and
`--avvia`. `--avvia` runs a headless OpenCode session in the given cwd and
records the worker for guard/status/vote; interactive terminal panes and
mid-turn message injection arrive with the PTY/ACP slice.

Additional commands now present: `--bozza`, `--lezione` (brain with proof
counter), `--sincronizza`/`--verifica` (Claude/OpenCode `sq-*` adapters),
`--installa-timer` (systemd user guard timer), `--roadmap`/`--spunta`,
`--grafo`, `--sonda` (parallel probes), `--limiti`, `--benchmark-pubblici`
(cached data), `--ottimizza` (history summary), `--prova-guardia`, noticeboard
task commands and weak-proof reminder rule g in the guard.

Remaining parity gaps are tracked for the next slices: full guard rules n,
g2/g3/i/j/l and recalls r1-r5 complete, live benchmark download/update
(`--aggiorna`, `--benchmark-pubblici --aggiorna`, full `--banco` tasks),
formal nuclei checks, library/agents import, interactive PTY/ACP panes and
browser parity UI.

## Rune dependency

Rune is pinned to one `dev` revision in `rust/Cargo.toml`:
`7bd7367cc8ca07f46ae8c80793c07e23f1ff0783`. The desktop client uses Rune
features for accessibility, animation, embedded fonts, full runtime, headless
rendering, JSON, layer effects, partial damage, PNG, retained paint, text
editing/selection, tooling, virtual lists, WOFF2 and X11. The Windows package
job builds only `ov-app`; Rust CI checks the whole workspace including
`ov-harness`.

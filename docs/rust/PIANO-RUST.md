# OpenVidia → Rust: port plan (December 2026)

Riassunto in italiano:

1. Si riscrive OpenVidia in Rust nello stesso repo e sulla stessa history, con un front door Rust che convive con il Python finché ogni rotta è portata; il Python resta come riferimento e su PyPI finché la caduta (`fallback rate`) non è zero.
2. Ordine per ondate: prima i moduli puri e testabili (`config`, `model_profiles`, `catalog`, `failover`, `proxy_state`), poi il motore di rotazione e i breaker, poi SSE e i tre protocolli, per ultimi il server axum, la dashboard e la CLI; la rete sta in fondo.
3. Ogni unità è "fatta" solo se: casi registrati dai test Python, `diff` a zero, prova in ombra nel front door, `gate` verde e replay HTTP al 100%.
4. Monorepo con workspace Cargo in `rust/` e crate per strato; una sola dipendenza nuova entra solo con il sì del titolare, ognuna col motivo scritto.
5. Stima ~26-32 sessioni di port; dal piano nascono `rust/MAP.md`, `rust/DECISIONS.md` e `rust/GLOSSARY.md` alla prima sessione.

This plan follows `rust-anything` whole-app mode: record the running app, put a Rust
front door in front of it, port one unit at a time, and lift to a pure Rust binary only
when the fallback rate is zero and every unit passes `gate`. The ablative evidence, line
counts and risk ranking are in `docs/rust/ANALISI-ABLATIVA-2026-12.md`; the static map is
in `docs/rust/ANALYZE.md` and `docs/rust/ANALYZE-WHOLE-APP.json`. This document does not
repeat them; it decides order, layout, coexistence and the dependency list.

## 1. Goal, scope and settled decisions

- **Goal:** a standalone Rust binary that does what `openvidia` does today, on the same
  repo and git history, in `rust/`. The Python package stays as reference and on PyPI
  until cutover. MIT stays; no relicense.
- **Shape:** one binary that is both the HTTP server (`/v1/*`, `/health`, `/ready`,
  `/api/*`, `/ops/*`, dashboard) and the CLI (`foreground`, `setup`, `run`, `serve`). The
  dashboard is embedded at compile time, not served from `openvidia/web` at run time.
- **Equivalence bar:** equal at the app's edges, not byte-identical internals. HTTP
  status, the headers in section 5 of the analysis, JSON shapes consumed by `main.js`,
  config files and env vars must match exactly. Log line wording and stack traces may
  differ. Floats in scoring use `--float-tolerance 1e-9` at record time, agreed by the
  owner; integers, strings and "same value written differently" must match exactly.
- **Compatibility (do not change):** the files, env vars, headers, routes and security
  invariants listed in section 5 of the analysis. `failover.py` and its honest-fallback
  rule (PR #20) are product policy and must be preserved to the letter: no silent weaker
  model, visible `X-OpenVidia-Failover` swap, `503` + `Retry-After` when no
  equal-or-stronger target exists, `X-OpenVidia-Strict-Model` honoured.
- **Out of scope for the port:** `graph_engine` (separate Python library feature),
  `validate_models` and `scripts/` (operational tools, keep Python during coexistence),
  the desktop shell and the `updater` mechanism (the latter is replaced, not ported).
- **Checkpoints:** the owner sees a report and gives a go-ahead at the end of each wave
  (section 3), never mid-unit.
- **Cutover:** run Rust beside Python first (front door proxies unported routes), switch
  per route as each unit is wired, lift only at fallback rate zero. The owner decides the
  production switch; the Python package stays installable as the documented way back
  until the release after cutover.

## 2. Cargo workspace layout

Everything the port owns lives under `rust/`, so the Python tree and `tests/` are never
moved. The workspace root is `rust/Cargo.toml`; unit crates live in `rust/crates/`:

```text
rust/
  Cargo.toml                 workspace, shared [workspace.dependencies], rust-version
  rust-toolchain.toml        pinned stable channel
  deny.toml                  license allow-list and duplicate policy
  MAP.md                     plan state: every unit, open/claimed/done (skill § The map)
  DECISIONS.md               ADRs; settled decisions above become ADR-001..00n
  GLOSSARY.md                domain terms -> Rust type/module/function names
  HANDOFF.md                 written at each checkpoint for a fresh session
  research/                  one file per high-risk dependency/topic (skill § 2)
  app-cases/                 recorded HTTP + CLI cases (skill § 3)
  crates/
    ov-config/               config, safe_file
    ov-models/               model_profiles, model_validation
    ov-failover/             failover (the honest-fallback policy)
    ov-catalog/              catalog (Build metadata, off the request path)
    ov-state/                proxy_state, embedding_cache, redis_sync (feature-flagged)
    ov-http/                 _upstream_utils, upstream_router, provider_fallback, sse
    ov-rotation/             rotation engine split out of responses_shim + failure taxonomy
    ov-protocol/             responses_shim, anthropic_shim, compaction
    ov-probe/                soak probe core (endurance CLI later)
    ov-app/                  server_manager, webui, proxy_app, __main__; embeds web/
```

Rationale for grouping (not one crate per Python file):

- The skill's `bridge` makes a crate per unit; grouping modules that share types into one
  crate keeps the dependency direction clean and stops 23 crates with 23 `Cargo.toml`.
  Every module still gets its own recorded cases and its own `gate` evidence in `MAP.md`;
  grouping is a crate boundary, not a test boundary.
- `ov-config`, `ov-models`, `ov-failover`, `ov-catalog` have no async and no network, so
  they compile and test in seconds and are the first proof the toolchain and CI work.
- `ov-state` depends only on `ov-config` and `ov-models`; it is the hardest pure logic and
  the biggest test surface (301 touching functions), so it is its own crate.
- `ov-http`, `ov-rotation`, `ov-protocol` depend on `ov-state` and bring async, streams and
  the failure taxonomy. `ov-app` depends on all of them and is the only crate that binds a
  socket, reads the clock for tests, or embeds assets.
- The embedded dashboard: a `build.rs` in `ov-app` copies `openvidia/web/` into
  `OUT_DIR` and `rust-embed` embeds the copy, so Python and Rust share one source tree
  during coexistence. A gate check hashes the embedded tree against `openvidia/web/`.

## 3. Port order in waves and per-unit done criteria

> **Aggiornato il 6/12:** le righe delle ondate 2-6 sono riviste nella sezione 9.1, che prevale.

Order is pure-and-testable first, network last, and inside a wave the units that fail to
compile block nothing else. Each row lists the crate, the Python units it replaces, and
the unit's line count from the analysis. A unit is **done** only when all five hold:

1. **Recorded cases.** `rust-anything record <crate> --from-tests -- pytest` captures the
   calls the existing Python suite makes, plus `--inputs` for the edge cases the tests do
   not reach (structured args, domain strings, failure paths). For HTTP units, the
   front-door `app replay --http` cases in `rust/app-cases/http/` are the contract.
2. **Diff zero.** `rust-anything diff <crate>` is N/N. A mismatch is fixed in the port, not
   the recording. An intended difference needs an owner decision and a `known-diffs.jsonl`
   line, and `gate` fails if it no longer differs.
3. **Shadow.** `rust-anything shadow <crate>` runs the Rust unit where Python loaded it;
   `RUST_ANYTHING_MODE=shadow` reports mismatches while the original still answers.
4. **Gate.** `rust-anything gate <crate>` passes: fmt, clippy `-D warnings`, cargo tests,
   no `unwrap`/`expect`/`panic!` on a path whose original returns an error (use
   `// INFALLIBLE: <why>` for genuine impossibles), every export present, size ≤ 3× the
   original + 50 lines.
5. **Replay at the edge.** After `app wire <repo> <unit>` the fallback rate drops and
   `app replay` stays 100%. The kill switch `RUST_ANYTHING_UNIT_<NAME>=original` remains
   until the lift.

| Wave | Crate | Python units | Lines | Why now / notes |
| ---: | --- | --- | ---: | --- |
| 0 | `ov-config` | `config`, `safe_file` | 609 | Pure, no HTTP; the JSON files are the compatibility contract. Golden-file tests for every file and env var. Delete dead `lock_path()`. |
| 0 | `ov-models` | `model_profiles`, `model_validation` | 419 | Pure tables (timeouts, keepalive, 529 policy, tool evidence TTL 6 h). Mistral tool-choice normalization is behavior, pin it. |
| 0 | `ov-failover` | `failover` | 241 | The cleanest unit and the newest product rule (PR #20). Port first so the honest-fallback policy is safe before rotation moves. |
| 0 | `ov-catalog` | `catalog` | 323 | Pure parsing + cache; keep off the request path (6 s deadline). Fixture-test the parser; delete the test-only `enrich_models`/`WeakKeyDictionary`. |
| 1 | `ov-state` | `proxy_state` | 1040 | Hardest pure logic: key pool, cooldowns, sliding-window RPM + learned ceiling, per-key×model and global scores, model circuit, stats, log fan-out, breakers. Keep every constant and status mapping identical, then improve behind tests. |
| 1 | `ov-state` (sub) | `embedding_cache` | 69 | TTL cache, `sha256(model SEP inputs)` canonical key. Small, low risk. |
| 1 | `ov-state` (feature) | `redis_sync` | 93 | Opt-in behind a `redis` feature; single-node behavior unchanged. |
| 2 | `ov-http` (sub) | `_upstream_utils` | 61 | Becomes an `Arc<Semaphore>` field on `AppState`, not a module global. |
| 2 | `ov-http` (sub) | `upstream_router` | 50 | Upgrade the 60 s blacklist to the `EndpointBreaker` (section 6.3 of the analysis; section 6 below). |
| 2 | `ov-http` (sub) | `provider_fallback` | 107 | Provider rewrite + env-key resolution; never retry after first output. Port after the core chat path. |
| 3 | `ov-rotation` | rotation split out of `responses_shim` | ~400 est. | Extract `_rotation_phase`, attempt policy, pool snapshot, failover trigger and the `Failure` taxonomy. Do not edit Python: record the behavior through the app/unit and reimplement. |
| 4 | `ov-protocol` (sub) | `sse` relay (one, shared) | new | One byte-level frame splitter and commit predicate; one keepalive policy for all three surfaces; bounded buffer; cancellation via the stream, `CancellationToken` for detached work. |
| 4 | `ov-protocol` (sub) | `responses_shim` (protocol part) | ~1170 est. | Translation only, on top of the shared relay. Keeps Codex `/v1/responses`. |
| 4 | `ov-protocol` (sub) | `anthropic_shim` | 714 | `/v1/messages`; add the keepalive it lacks today (a gap fix, agreed, not preserved). |
| 4 | `ov-protocol` (sub) | `compaction` | 905 | Pure parts (tool-call pairing, trim, budget math, learned limits) first; network summarize after rotation is stable. |
| 5 | `ov-app` (sub) | `server_manager` | 118 | Dual-stack loopback listeners via axum `serve`, one shared graceful-shutdown token. |
| 5 | `ov-app` (sub) | `webui` | 606 | 28 `/api/*` routes; the JSON shape is consumed by `main.js`, test it. Read routes first, mutators and test-model next. |
| 5 | `ov-app` (sub) | `proxy_app` | 1155 | Thin axum front door that delegates; routing/rotation already out. The catch-all, header stripping, control middleware, `/health`, `/ready`, `/v1/models`. |
| 5 | `ov-app` (sub) | `__main__` | 759 | CLI commands split (`foreground`, `setup`, `run`, `serve`); client-file edits stay atomic and backed up. |
| 6 | `ov-probe` | `soak` probe core | ~200 est. | Probe contract (stream, tool call, tool-result round trip) as its own crate; endurance CLI ported last or kept Python. |
| 6 | replace | `updater` | 381 | Not ported: `cargo-dist` artifacts + checksums + GitHub attestations + documented rollback to the previous release. |
| — | keep Python | `graph_engine`, `validate_models`, `scripts/`, `__init__` | 466/202/408/30 | Out of the binary: separate library, operational CLI, CI tooling. Remove the eager `graph_engine` import from `__init__` during coexistence. |
| — | assets | `openvidia/web/` | 1479 + 392 KB | Serve the same bytes, embedded at compile time; no rewrite in phase 2. |

Two units are split before their first line of Rust and the split is behavior-preserving:
`responses_shim` becomes rotation + protocol, and `compaction` becomes pure math + network
summarize. The split is a recording decision (name the pure functions and record them),
not an edit to the Python reference.

## 4. How Python and Rust coexist, and when Python stops

1. **Record first.** `rust-anything app record . --http -- <python command>` captures the
   documented routes, the `curl` examples and `--inputs` for the tests and error paths,
   into `rust/app-cases/http/`. `app replay` must be 100% on the Python app before any
   Rust is written. Run the Python app twice per case; noise (`values`, `order`, `lines`)
   is classified, and every `order`/`lines` case is an explicit owner question, because
   that is what a port can silently change.
2. **Front door.** `rust-anything app front-door .` scaffolds `rust/crates/ov-app`: an axum
   server that starts the Python original on its own port and proxies every route not yet
   ported. `app replay` against the front door must be 100% before the first unit moves.
   The **fallback rate** is the share of HTTP cases still answered by Python, and it only
   goes down.
3. **Wire wave by wave.** After each unit's five criteria, `app wire` routes its paths to
   Rust and replay stays 100% with a lower fallback rate. The kill switch
   `RUST_ANYTHING_UNIT_<NAME>=original` sends a unit back to Python per request until the
   lift.
4. **Lift.** `app lift` refuses until fallback rate is zero and every unit passes `gate`.
   It deletes the fallback path and kill switches, drops the PyO3/bindings scaffolding,
   embeds the assets, and runs fmt, clippy `-D warnings`, `cargo test` and replay on the
   pure binary. Only then are the changes written back; a failure leaves the repo as it
   was.
5. **Python off.** After the lift, the Python package stops being the runtime but stays in
   the repo as reference and on PyPI with a deprecation notice pointing at the binary
   releases; its history is never deleted. The owner decides when the binary is the
   default and when the PyPI package is archived.

`app lift` never runs in phase 1. Phase 1 produces only this plan and the analysis.

## 5. Rust dependencies to approve before use

> **Aggiornato il 6/12:** le librerie nuove stanno nella tabella 9.3 «da approvare»; `redis` non è più usata nel percorso principale.

No dependency is added in phase 1. Every row below is a **request to the owner**; nothing is
used until approved. Versions are the December 2026 releases the analysis checked; the plan
pins exact versions in `rust/Cargo.toml` at the first execution session.

| Crate | Version (Dec 2026) | Used by | Why (what it replaces or avoids) |
| --- | --- | --- | --- |
| `tokio` (features `rt-multi-thread`, `net`, `time`, `sync`, `signal`, `macros`) | 1.54 | all async crates | Async runtime; replaces asyncio/uvicorn scheduling. `time::pause` gives deterministic timing tests. |
| `tokio-util` (`CancellationToken`) | 0.7 | `ov-http`, `ov-protocol` | Cancel detached summarize jobs and tie spawned work to the response; the Python code has no equivalent. |
| `hyper` | 1.13 | `ov-app` (via axum) | HTTP/1 and HTTP/2 connection handling and body streaming. |
| `hyper-util` | (pin) | `ov-app` | `serve_connection_with_upgrades` / legacy client helpers so axum serves without pulling a full framework. |
| `axum` (`macros`, `http2`, `json`, `tokio`) | 0.8 | `ov-app` | Routing, extractors, `Sse`, graceful `serve`; replaces FastAPI/Starlette. |
| `tower` | 0.5 | `ov-app` | Layer composition for the token middleware and per-route timeouts. |
| `tower-http` (`cors`, `trace`, `timeout`, `compression` optional) | 0.7 | `ov-app` | Explicit CORS allow-list, request tracing with redaction, timeouts; replaces hand-rolled middleware. |
| `reqwest` (`json`, `stream`, `rustls-tls`, `http2`) | 0.13 | `ov-http` | Upstream client with `bytes_stream()` and `read_timeout` (first byte + inter-chunk), the SSE relay's requirements; replaces `httpx`. |
| `http` / `http-body-util` | (pin) | `ov-app`, `ov-http` | Body and header types shared with hyper/axum; avoid ad-hoc byte handling. |
| `bytes` | (pin) | `ov-http`, `ov-protocol` | Zero-copy request/response bodies and bounded SSE buffers. |
| `futures-util` / `tokio-stream` | (pin) | `ov-http`, `ov-protocol` | Stream combinators and adapters for the one shared SSE relay. |
| `serde`, `serde_json` | (pin) | all | Config files, protocol JSON, dashboard JSON; exact key order where it reaches output (`indexmap`/`serde_json` with ordered maps). |
| `toml_edit` | 0.25 | `ov-app` (setup) | Comment-preserving edits to `opencode.json`/`jcode/config.toml`; a plain TOML writer clobbers user comments. |
| `clap` (`derive`) | (pin) | `ov-app` | CLI commands and flags with `--help`; replaces the hand-rolled `__main__` parser. Stable interface may be veiled differently — check the `run`/`setup` flags. |
| `dirs` | (pin) | `ov-config` | Platform config/data directories (`XDG`, Application Support, `%APPDATA%`); replaces the manual env checks. |
| `rust-embed` | 8.14 | `ov-app` | Compile-time embedding of `openvidia/web`; one binary with the dashboard inside. Debug builds read from disk. |
| `tracing`, `tracing-subscriber` | (pin) | all | Structured logs with redaction; never log Authorization headers or key material. |
| `sha2`, `hex` | (pin) | `ov-state` | Embedding-cache canonical key (`sha256(model SEP inputs)`), matching today's cache. |
| `subtle` | (pin) | `ov-app` | Constant-time control-token comparison; the security invariant must survive the language change. |
| `rand` (`small_rng`, `SeedableRng`) | (pin) | `ov-state`, `ov-rotation` | Jitter for cooldowns and deterministic `p2c` under a seeded RNG in tests. |
| `async-trait` or native async-in-trait | — | `ov-http` | Only if a trait needs async methods across the relay/rotation seam; prefer native AFIT on the pinned toolchain and skip this crate. |
| `redis` (optional `aio`/`tokio-comp` feature) | 1.8.3 | `ov-state` feature | `redis_sync`, opt-in, behind a feature flag; 2.0 is still RC. |
| `regex` / `fancy-regex` | (pin, only if needed) | `ov-catalog` | Only if the Build-metadata parser cannot use string splitting; check the Python pattern first (lookaround needs `fancy-regex`). |

Rejected for the port (documented so they are not re-proposed): `governor` (GCRA, not a
sliding window with a learned ceiling or per-model health; the bespoke state machine stays),
`psutil` (declared in `pyproject.toml` but never imported — drop it), any multi-provider
routing crate (section 7 of the analysis), and Tauri 3 (alpha). `cargo-dist`, `minisign`,
`cargo-deny` and `cargo-audit` are build/CI tooling, not runtime dependencies, and are
listed in the analysis section 7.6.

## 6. Reliability improvements folded into the port

These are the OmniRoute borrows the analysis selected, each mapped to the unit that owns it.
They are small, testable and do not add configuration. They are done **inside** the port of
their unit, behind the recorded cases, never as a silent behavior change:

- **Failure taxonomy** (`ov-rotation`): one `Failure` enum and one pure classifier from
  status + body + headers, replacing scattered status checks. Highest-value OmniRoute idea.
- **Scope separation** (`ov-state`, `ov-http`): `EndpointBreaker` (host, `CLOSED`/`DEGRADED`/
  `OPEN`/`HALF_OPEN`, lazy half-open probe) replaces the 60 s blacklist; keep `KeyCooldown`;
  add `KeyModelLock` so a model-specific `404`/`403`/`429` no longer cools the whole key.
- **`p2c` key selection** (`ov-state`) for large eligible pools, deterministic under a
  seeded RNG; keep the full sort for small pools.
- **LKGP for endpoints** (`ov-http`): remember the last endpoint that answered, try it
  first, never pin to a blacklisted host.
- **Incident mode** (`ov-rotation`): if more than half the eligible keys/endpoints are
  cooling or open, answer `503` + `Retry-After` immediately instead of walking the pool.
- **First-output watchdog** (`ov-http`): abort a stream with no first byte before the
  profile deadline, before commit; a stall is not a key fault and does not cool the key.
- **Explainability** (`ov-rotation`): a redacted `X-OpenVidia-Route-Decision` header
  (key index, reason, excluded reasons); never expose key material or the pool size.

The honest fallback (`ov-failover`) stays stricter than OmniRoute's emergency swap and is
not replaced by any of these. What is explicitly **not** borrowed is listed in section 7.7
of the analysis (the 22 strategies wholesale, bandit/`auto` scoring, fusion/pipeline, the
quota-share engine, the persistent database, reasoning holdback, the restatement engine).

## 7. Estimate and checkpoints

> **Aggiornato il 6/12:** le stime rivedute sono nella sezione 9.4.

Estimates are intentionally ranges in agent sessions, not calendar time; a session is one
focused port of a unit or a wave's glue with its gate and replay.

| Work | Sessions |
| --- | ---: |
| App record + front door + replay harness | 2-3 |
| Wave 0 (`ov-config`, `ov-models`, `ov-failover`, `ov-catalog`) | 3-4 |
| Wave 1 (`ov-state` core, embedding cache, redis feature) | 3-4 |
| Wave 2 (`ov-http`: semaphore, endpoint breaker, provider fallback) | 2 |
| Wave 3 (`ov-rotation` split + taxonomy + breakers) | 3 |
| Wave 4 (shared SSE relay, responses, anthropic, compaction) | 4-5 |
| Wave 5 (`ov-app`: server manager, dashboard, catch-all, CLI) | 4-5 |
| Wave 6 (`ov-probe`, packaging, `cargo-dist`, docs) | 2-3 |
| Lift, pure-binary replay, deprecation of the Python runtime | 2-3 |
| **Total** | **~26-32 sessions** |

The two biggest unknowns are the SSE/commit behavior (one shared relay must reproduce three
current relays without regressing cancellation) and compaction (pairing and the summary
boundary). Both get a research file in `rust/research/` before their unit starts.

Checkpoints (owner go-ahead, default after each wave): after wave 0 (proves toolchain, CI
and the record/replay loop on pure code), after wave 1 (the hardest pure logic is green and
the honest failover is already in Rust), after wave 3 (rotation and breakers are Rust and
the three protocols are the only inference code left in Python), and before the lift.

## 8. Deliverables of this phase and sources

- `docs/rust/ANALISI-ABLATIVA-2026-12.md` — ablative analysis, findings, best practices with
  sources, and the OmniRoute section.
- `docs/rust/PIANO-RUST.md` — this plan.
- `docs/rust/ANALYZE.md`, `docs/rust/ANALYZE-WHOLE-APP.json` — `rust-anything analyze`
  output (`analyze .` and `analyze . --whole-app --json`).

Sources are the same as the analysis (section 7.8 there): crates.io/docs.rs metadata for
each crate above, the systemd manuals, the cargo-dist book, the GitHub attestation docs, the
NVIDIA NIM API docs, and the OmniRoute public documentation read on 5 December 2026. The
OmniRoute claims were re-checked for this plan with `gh api` on
`cheaper-inference/OmniRoute` (`release/v3.8.55`, MIT, 92.3k stars): `docs/routing/AUTO-COMBO.md`
lists the 22 strategies named in the analysis, and `docs/architecture/RESILIENCE_GUIDE.md`,
`docs/routing/QUOTA_SHARE.md` exist. No OmniRoute code was installed or executed.



## 9. Revisione del 6 dicembre 2026 (sera): cosa cambia dopo l'analisi ablativa

Riassunto in italiano semplice:

1. Le ondate 0 e 1 sono fatte e fuse (`ESITO-ONDATA-0.md`, `ESITO-ONDATA-1.md`). Restano le ondate 2-6 e il taglio.
2. L'analisi ablativa (parte A-E in `ANALISI-ABLATIVA-2026-12.md`) cambia tre cose: `redis` esce dal percorso principale; `graph_engine` e l'aggiornatore restano fuori dal binario; nasce un **prober unico** (`ov-probe`) che porta la prova di ogni modello e il catalogo vivo.
3. La sezione 9.2 «Ogni modello NVIDIA al massimo» è il cuore della richiesta del titolare: sei punti, ciascuno con ondata, crate e criterio di fatto.
4. Le dipendenze nuove stanno solo nella tabella 9.3 «da approvare». Finché il titolare non risponde, non si usa nulla di nuovo.
5. L'ondata 2 è pronta a partire (9.5), con 10 criteri numerati.

Questa sezione **prevale** sulle righe delle ondate 2-6 nella sezione 3 e sulla stima della sezione 7. Il resto del piano (layout, coesistenza, criteri di «unità finita», sezione 6) resta valido.

### 9.1 Ondate 2-6 rivedute

| Ondata | Crate | Contenuto | Cambiamento rispetto alla sezione 3 e perché |
| ---: | --- | --- | --- |
| 2 | `ov-http` | `_upstream_utils` (semaforo da 14, rilevamento di «worker esaurito»), `upstream_router` (da lista nera 60 s a `EndpointBreaker`), `provider_fallback` | Invariata. Sola aggiunta: il client `reqwest` unico e le sue scadenze (primo byte, tra pezzi) vivono qui, perché `ov-probe` li riusa |
| 3 | `ov-rotation` | motore di rotazione fuori da `responses_shim`, tassonomia dei guasti, **scala chiave × modello** | Aggiunto: il guasto «modello non servito» (404) e «richiesta rifiutata» (400/422) non aprono più il circuito del modello (`proxy_state.py:269`); vedi analisi C.2 |
| 3 | `ov-probe` | prober unico: risposta, streaming, strumenti, contesto vero, uscita massima, visione, velocità; catalogo vivo | **Anticipato** dall'ondata 6: serve prima dei protocolli, perché dà la prova su cui il resto instrada. Dipende solo da `ov-http` e `ov-models` |
| 3 | `ov-state` (estensione) | misura continua per modello e chiave (TTFT, errori, 429) | Nuovo. Funzione pura sopra `ov-state` già fuso |
| 4 | `ov-protocol` | un solo relay SSE; `responses`; `messages`; parte pura di `compaction` | Aggiunto: `messages` passa le immagini ai modelli con prova «visione: sì» (oggi le toglie sempre: `anthropic_shim.py:129-132`). Il contesto per la compattazione si legge dalla prova, non dalla tabella a mano |
| 5 | `ov-app` | `server_manager`, `webui`, `proxy_app`, `__main__`; endpoint `embeddings`, `rerank`, `vision`; lettura di `instradamento.json`; due viste del cruscotto | Aggiunti gli endpoint e le viste; `redis` non entra |
| 6 | `ov-probe` (banco) + packaging | banco dei compiti veri in continuo (scrive la qualità per tipo di lavoro), `cargo-dist`, documenti | Il prober è già in ondata 3; qui resta il **banco di qualità**, che è più lento e più caro |
| — | tolti dal binario | `redis_sync` (client di rete), `graph_engine`, `updater`, `psutil` | Vedi analisi C.4, C.7, C.10. La parte pura di `redis_sync` già portata resta dietro la feature, senza altro lavoro |

### 9.2 «Ogni modello NVIDIA al massimo»

Premessa: tutto si fonda su **prove**, non sul catalogo. Cosa non è ancora noto (tetto per modello, campi di `/v1/models`, percorsi ospitati di embedding e rerank, visione) è in `research/nvidia-free-tier-2026-12.md`, sezione 6: i criteri qui sotto includono le prove vive necessarie, con limiti espliciti.

**Punto 1. Catalogo scoperto da solo ogni giorno, con prova di ogni modello.**
- Ondata 3, crate `ov-probe` (usa `ov-http`, `ov-models`, `ov-catalog`).
- Ogni giorno, e a ogni avvio se la prova è scaduta, il prober prende gli ID da `/v1/models`, poi per ogni modello di chat prova: (a) risposta breve, (b) streaming, (c) chiamata strumento forzata e ritorno del risultato, (d) **contesto vero** (salita a gradini fino al primo rifiuto, con tetto di spesa), (e) **uscita massima** (richiesta crescente fino al limite dichiarato dall'errore), (f) **visione** (immagine piccola incorporata), (g) velocità (TTFT e token al secondo).
- Scrive in `model-validation.json` (stesso schema esteso, scadenza 6 ore come oggi: `model_validation.py:14`).
- **Criterio di fatto:** su una raffica registrata di 14 modelli (il banco del 6/12 come fixture) il prober classifica `gemma-3-12b-it` e `cosmos-reason2-8b` come «non servito (404)» e `mistral-large-4-1t-a52b` come «richiesta rifiutata (400)», e `kimi-k3.1-pro` come «guasto del fornitore (503)», **senza** averli contati come guasti del circuito; i test usano trasporto simulato; una prova viva separata (con limite di 1 chiamata per prova e per modello, riportata in un documento) conferma almeno un caso reale per classe.

**Punto 2. I modelli rotti si tolgono da soli, i nuovi entrano da soli.**
- Ondata 3, `ov-probe` + `ov-catalog`.
- Regola: un modello entra nel catalogo vivo dopo una prova superata; esce dopo N prove fallite consecutive di classe «non servito» o «rifiutato»; i guasti temporanei (5xx, timeout) non lo tolgono, aprono il circuito. Ogni ingresso e uscita è scritto nel registro (`failover.jsonl`-stile) con il motivo. Nessun file di configurazione dell'utente viene riscritto.
- **Criterio di fatto:** prova a tempo simulato (`tokio::time::pause`): un modello nuovo nel catalogo compare in `/v1/models` entro un ciclo; uno che passa da 200 a 404 sparisce entro N cicli (N dichiarato in `ov-probe`, proposto 2) e ricompare se torna a 200; uno che dà 503 resta e apre il circuito.

**Punto 3. Il banco dei compiti veri si collega all'instradamento.**
- Ondata 5 (lettura in `ov-app`) e ondata 6 (banco in continuo); formato del file di er0s.
- `instradamento.json` (decisione 0065 di er0s: rotte tipo × livello × durata) **non è in questo repo**: la sua forma esatta è **da confermare con er0s prima di scrivere codice**. Il piano assume solo: una rotta nomina un tipo di lavoro, un livello e una durata, e dà un elenco ordinato di modelli. OpenVidia **legge** il file; non lo riscrive.
- Regola: il proxy sceglie il primo modello della rotta che ha prova valida; se nessuno ce l'ha, applica il ripiego onesto già in vigore (`failover.py`), con `503` + `Retry-After` se non c'è un modello pari o più forte.
- Il banco (oggi `scripts/banco_partenza.py` sul ramo `lavoro/banco-partenza`) diventa un comando che produce un file di **proposta** `instradamento.proposto.json`; chi lo applica è l'umano o er0s.
- **Criterio di fatto:** con un `instradamento.json` di prova e il banco del 6/12 come fixture, una richiesta `tipo=codice` va a Inkling 2 small e `tipo=veloce` a Nemotron 3.5 Super VL; se il primo ha prova scaduta, il ripiego sceglie un modello pari o più forte oppure risponde 503 (mai uno più debole in silenzio). **Prima** va riletta la colonna `rust` del banco (analisi B: cinque Nemotron sbagliano con 6 token).

**Punto 4. Le 30 chiavi per modello, con il tetto vero di ognuna.**
- Ondata 3, `ov-rotation` e `ov-state`.
- Il tetto appreso (oggi per chiave: `proxy_state.py:151-154`) passa a una scala chiave × modello. Il valore 28 su 40 resta il punto di partenza finché la prova viva (research §6.4) non dice se il tetto è per modello. Se la prova dice «per account», la scala resta quella di oggi e questo punto si chiude con «nessun guadagno»: nessuna promessa di moltiplicare i 840/min.
- **Criterio di fatto:** test che registra: 429 su chiave A + modello X non impedisce a A di servire Y; il tetto di A su X scende a 14 e risale di +10 per successo (`ADAPTIVE_*`); le tracce registrate dell'ondata 1 passano ancora al 100%.

**Punto 5. Embedding, rerank e visione come endpoint per er0s e Kepler.**
- Ondata 5, `ov-app` (rotte) con `ov-http` (rotazione già a posto).
- `/v1/embeddings` esiste già (con cache: `embedding_cache.py`). Si aggiungono `/v1/rerank` e la visione sul chat (immagini nei messaggi). I percorsi ospitati esatti sono **non verificati**: si fissano dopo la prova viva (research §6.2-6.3).
- **Criterio di fatto:** per ciascun endpoint, una prova con il trasporto simulato più una chiamata viva documentata; la risposta mantiene lo schema NVIDIA; le chiavi non compaiono mai nella risposta; la cache degli embedding resta (`sha256(modello ␟ input)`).

**Punto 6. Misura continua (TTFT, errori, 429) e uso della misura per scegliere.**
- Ondata 3 (misura, `ov-state`) e ondata 5 (uso nel proxy e nel cruscotto).
- Per ogni modello e chiave: TTFT, tempo totale, errori per classe, 429; finestra mobile; senza database. Il proxy usa la misura per **ordinare i candidati equivalenti** (stesso livello nella rotta), mai per scavalcare la prova di capacità o la regola di onestà.
- **Criterio di fatto:** a tempo simulato, tra due modelli equivalenti il più veloce nella finestra viene scelto prima e l'ordine si inverte se i dati si invertono; il cruscotto mostra TTFT p50 e tasso di errore; nessuna scelta dipende da un solo campione (soglia minima dichiarata).

### 9.3 Dipendenze: già approvate e da approvare

**Già approvate** nella sezione 5 e usate dalle ondate 0-1: `serde`, `serde_json`, `sha2`. **Da verificare:** `pyo3`. `ESITO-ONDATA-0.md` la elenca tra le librerie «nella tabella», ma la tabella della sezione 5 non la contiene; serve solo al banco di prova Python↔Rust e sparisce al taglio. Chiedere al titolare di ratificarla in questa stessa tabella.

**Non più usata:** `redis` (vedi analisi C.10; resta dietro la feature, nessun client di rete).

**Da approvare** (nessuna è usata prima del sì del titolare):

| Libreria | Uso | Motivo | Alternativa senza libreria |
| --- | --- | --- | --- |
| `base64` | `ov-probe` (immagine di prova per la visione), `ov-app` (immagini nei messaggi) | I messaggi con immagini usano `data:` URL in base64 | scrivere un codificatore a mano: 30 righe ma rischio di errore, sconsigliato |
| `time` (solo `formatting`, `parsing`) | `ov-probe`, `ov-config` | Date RFC 3339 per scadenze e registri compatibili con i file esistenti | usare `std::time` e un formattatore a mano |
| `wiremock` (solo dev) | prove di `ov-http`, `ov-probe` | Upstream finto reale per 404/400/503, scadenze, SSE a pezzi | server `tokio` scritto nei test: più lavoro e più errori |
| `tempfile` (solo dev) | tutti i crate | Cartelle di configurazione isolate per prova (la regola di `AGENTS.md`: i test non toccano la configurazione vera) | cartelle in `std::env::temp_dir()` con pulizia a mano |

Respinte (non riproporre): `governor` (GCRA, non finestra con tetto appreso: confermato da Helicone, che usa GCRA per rifiutare o spianare: `research/rust-llm-gateways-2026-12.md`), `hdrhistogram` (la finestra mobile per TTFT si fa con un anello di campioni: meno codice che una nuova libreria), `cron` (basta `tokio::time::interval`), qualunque libreria di instradamento multi-fornitore.

### 9.4 Stime (sessioni d'agente, non tempo di calendario)

| Lavoro | Stima del 5/12 | Stima rivista | Nota |
| --- | ---: | ---: | --- |
| Ondata 0 | 3-4 | fatta | `ESITO-ONDATA-0.md` |
| Ondata 1 | 3-4 | fatta | `ESITO-ONDATA-1.md` |
| Ondata 2 (`ov-http`) | 2 | 2 | pronta (9.5) |
| Ondata 3 (`ov-rotation` + `ov-probe` + misura) | 3 | 6-7 | il prober, il catalogo vivo e la scala chiave × modello sono nuovi; la tassonomia dei guasti era già prevista |
| Ondata 4 (relay, protocolli, compattazione pura) | 4-5 | 5-6 | + visione nei messaggi |
| Ondata 5 (`ov-app`, endpoint, instradamento, viste) | 4-5 | 6-7 | + rerank/visione, lettura di `instradamento.json` (da confermare con er0s) |
| Ondata 6 (banco in continuo, pacchetto) | 2-3 | 3-4 | banco di qualità + `cargo-dist` |
| Taglio e fine del Python come runtime | 2-3 | 2-3 | invariato |
| **Resto da fare** | — | **24-30** | più le ondate 0-1 già fatte |

I rischi più grandi restano due: il relay SSE unico e la compattazione. Se ne aggiunge un terzo: la **spesa di chiamate del prober** sul gratuito (ogni modello × 7 prove × 30 chiavi non è accettabile): il prober usa **una sola chiave a rotazione**, con tetto giornaliero dichiarato, e salta i modelli già provati e non scaduti.

### 9.5 Ondata 2 pronta a partire

**Perimetro:** crate `rust/crates/ov-http` (nuovo), dalle unità Python `_upstream_utils.py` (61), `upstream_router.py` (50), `provider_fallback.py` (107); il Python non si modifica. Dipende da `ov-config` e `ov-models` (già fusi). Nessuna libreria nuova oltre la tabella approvata della sezione 5 (`tokio`, `reqwest`, `serde`, `serde_json`, `bytes`, `futures-util` e simili); `base64`, `time`, `wiremock`, `tempfile` solo dopo il sì del titolare. Se `reqwest`/`tokio` non sono ancora approvati dal titolare per l'uso, **si ferma qui** e si chiede; non si aggira.

**Criteri di «ondata 2 fatta»** (numerati; i cinque criteri di unità della sezione 3 valgono per ciascuna unità e sono i criteri 1-3):

1. **Casi registrati.** Per ogni unità, casi dalle prove Python esistenti (`tests/test_failover.py`, `tests/test_provider_failover.py`, le prove del router) più ingressi per i casi che le prove non toccano. Elenco dei casi mancanti scritto nell'esito.
2. **Diff zero.** `rust-anything diff` N/N su `_upstream_utils` (`is_queue_timeout`, `is_resource_exhausted`: corpi JSON e non-JSON, `ResourceExhausted` in `message` e in `error`), `upstream_router` (`healthy_endpoints`, `mark_failure`, `mark_success`, `as_dict`) e `provider_fallback` (`load_provider_configs`, `rewrite_payload`).
3. **Ombra e gate.** Ombra attiva dove Python carica l'unità; `gate` verde (fmt, clippy `-D warnings`, test, niente `unwrap`/`panic!` su percorsi che in Python restituiscono errore).
4. **Semaforo come campo.** Il semaforo da 14 è un campo (`Arc<Semaphore>`) passato al motore, non un globale; una prova mostra che 15 invii insieme ne tengono 14 in volo e uno in attesa.
5. **`EndpointBreaker`.** Stati `Closed`/`Degraded`/`Open`/`HalfOpen`, rientro pigro (una lettura dopo la scadenza dà `HalfOpen`, una prova decide), nessun task di sfondo. Prove a tempo simulato con `tokio::time::pause`. Con un solo endpoint il comportamento equivale a oggi (nessun host alternativo, 503 con `Retry-After`).
6. **LKGP degli endpoint.** L'ultimo endpoint riuscito va per primo, mai uno in `Open`.
7. **Ripiego dei fornitori.** `provider_fallback` riscrive il payload e legge la chiave dall'ambiente come in Python; **mai un nuovo tentativo dopo che un byte di risposta è arrivato al client** (regola di `AGENTS.md`); prova con trasporto simulato che spezza lo stream dopo il primo pezzo.
8. **Client unico.** Un solo `reqwest::Client` per processo, scadenza primo byte e tra pezzi dichiarate come costanti in un solo posto (`ov-models`, già approvato), nessuna scadenza nuova inventata.
9. **Nessun segreto.** Prova che né il registro né i messaggi di errore contengono chiavi (stessa maschera di `config.mask_key`: `config.py:284`).
10. **Esito scritto.** `docs/rust/ESITO-ONDATA-2.md` come i due precedenti: casi, diff, gate, cosa **non** è fatto (il criterio 5 «app wire» resta fuori ondata, come nelle ondate 0-1), librerie usate e se sono nella tabella, e il numero di casi di `diff`.

**Prima di partire, chiedere al titolare:** (a) il sì per `reqwest`/`tokio` se non già dato per l'uso; (b) ratificare `pyo3` (9.3); (c) le quattro librerie della tabella da approvare, se si vogliono già in ondata 2 (`wiremock` e `tempfile` servono per i criteri 5-7).

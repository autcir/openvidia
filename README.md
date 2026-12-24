# OpenVidia

![Rust](https://img.shields.io/badge/Rust-1.99%2B-orange?logo=rust&logoColor=white)
![License: MIT](https://img.shields.io/badge/License-MIT-yellow)
![Stars](https://img.shields.io/github/stars/autcir/openvidia?style=social)
![Last Commit](https://img.shields.io/github/last-commit/autcir/openvidia)
[![Release](https://img.shields.io/github/v/release/autcir/openvidia)](https://github.com/autcir/openvidia/releases)

**One local address for all your AI models. Point your coding tool at it once, change provider whenever you want.**

<p align="center">
  <img src="rust/crates/ov-app/web/assets/dashboard.webp" alt="OpenVidia dashboard with pooled keys, model logos and the live activity log" width="800">
</p>

OpenVidia is a small program that runs on your computer and gives OpenCode,
Codex CLI, Claude Code, the Antigravity desktop app and any OpenAI-compatible
client a single endpoint, `http://127.0.0.1:1919/v1`. Behind it you connect the
providers you have a key for: NVIDIA NIM, OpenRouter, TokenRouter and
Experiential.

- **One setup.** `openvidia-rs setup` configures OpenCode and Jcode and backs up
  every file it changes.
- **Several keys per provider.** It rotates them and tracks cooldowns and requests
  per minute, so one failing key does not stop you.
- **It tells you who answered.** Failover to another provider is off until you
  write it down, and the response headers name the provider and the model that
  served the request.
- **It gives up in time.** Slow or broken models are skipped, with timeouts per
  model instead of a client that hangs.
- **You can see it.** A local dashboard shows keys, models, health and the live
  log. There is no telemetry.

It is one Rust binary, without Python, Docker or a database.

You use your own keys, and the terms of your provider account apply, for NVIDIA the
[API Trial Terms](https://assets.ngc.nvidia.com/products/api-catalog/legal/NVIDIA%20API%20Trial%20Terms%20of%20Service.pdf).

**This project is built by directing AI coding agents**, with tests and checks
on every change. That makes outside eyes valuable: try to break it and
[open an issue](https://github.com/autcir/openvidia/issues/new/choose), or tell us
how you use it in the [discussions](https://github.com/autcir/openvidia/discussions).

`main` is the Rust implementation. There is no Python runtime and no PyO3 in
the workspace. The last Python tree is archived on the `python` branch and the
`python-final` tag.

The public page of the project is [openvidia.studiocentos.com](https://openvidia.studiocentos.com);
the static site lives in `site/`, and the Pages workflow publishes it to the
`pages` branch on every change under `site/`.

---

## Quick Start

### One command (Linux x86_64)

```bash
curl -fsSL https://raw.githubusercontent.com/autcir/openvidia/main/scripts/get.sh | sh
openvidia-rs setup    # configures OpenCode and Jcode if you have them
openvidia-rs          # opens the dashboard: add your first provider key, then pick a model
```

[`scripts/get.sh`](scripts/get.sh) downloads the tarball of the latest release (or `OPENVIDIA_VERSION`), checks it
against the release's `.sha256` file, unpacks it in a temporary folder and runs the `install.sh` inside it. Nothing
is installed when the checksum differs. It never uses root. Add `| sh -s -- --service` to also enable and restart
the systemd user service. `sh scripts/get.test.sh` tests it against a fake release.

### Release tarball

```bash
# latest published release
V=$(curl -s https://api.github.com/repos/autcir/openvidia/releases/latest \
  | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p')
BASE=https://github.com/autcir/openvidia/releases/download/v$V
curl -LO $BASE/openvidia-rs-$V-x86_64-unknown-linux-gnu.tar.gz
curl -LO $BASE/openvidia-rs-$V-x86_64-unknown-linux-gnu.tar.gz.sha256
sha256sum -c openvidia-rs-$V-x86_64-unknown-linux-gnu.tar.gz.sha256
tar xzf openvidia-rs-$V-x86_64-unknown-linux-gnu.tar.gz
cd openvidia-rs-$V-x86_64-unknown-linux-gnu
./install.sh --service
openvidia-rs setup
```

The installer writes `~/.local/bin/openvidia-rs` and the systemd user unit. It
never uses root. The tarball also carries `logo.png`.

### Windows

Windows gets the same proxy in a zip.

```bash
V=$(curl -s https://api.github.com/repos/autcir/openvidia/releases/latest \
  | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p')
curl -LO https://github.com/autcir/openvidia/releases/download/v$V/openvidia-rs-$V-x86_64-pc-windows-gnu.zip
```

Extract the zip and run
`powershell -ExecutionPolicy Bypass -File .\install.ps1` inside the extracted
folder. The script copies the binary under your user profile and adds it to your
PATH; it needs no administrator rights. Then `openvidia-rs setup` and
`openvidia-rs`, as on Linux, with no service manager. Keys and configuration
live in `%APPDATA%\openvidia`. The full guide ships inside the zip as
`README-WINDOWS.md`.

The Windows package is produced from Linux with MinGW-w64 by
`packaging/windows/package.sh`, which takes the exe built with
`cargo build --release --target x86_64-pc-windows-gnu`. The release workflow
builds the zip for every tag, so the tarball and the zip sit on the same
release.

### From source

```bash
git clone https://github.com/autcir/openvidia.git
cd openvidia
./install.sh              # build the release binary and install it for this user
./install.sh --service    # also enable and restart the user service
```

`./install.sh` builds from source. With [rustup](https://rustup.rs) the pinned
toolchain (`rust/rust-toolchain.toml`) is installed for you; without it, Rust
1.99 or newer is required.
Python and Node are not required to run the proxy. Node is used only by the
dashboard behavior tests.

---

## Plugins

[`plugins/`](plugins/) holds plugins for tools that use OpenVidia. The first one is **Team for Antigravity**: swarm workers on the models that are alive, plus a side panel with Bench, Providers and Brain tabs. The Bench tab reads OpenVidia's live traffic, so it lists the models the proxy actually serves with reliability, p95 TTFT and tokens per second, next to a daily quality score measured on real coding tasks. The dashboard shows the same quality in its Daily bench cell, and a nightly systemd timer keeps it fresh. See [plugins/README.md](plugins/README.md).

## Commands

| Command | Description |
|---------|-------------|
| `openvidia-rs [--port N]` | Start the proxy if needed and open the dashboard in the browser |
| `openvidia-rs foreground [--port N]` | Run the server in the foreground |
| `openvidia-rs serve [--port N]` | Alias of `foreground` |
| `openvidia-rs setup` | Configure OpenCode and Jcode, with backups |
| `openvidia-rs run <cli> [args]` | Run a client against the proxy for one process: `opencode`, `codex`, `claude`, `antigravity` or `jcode` |
| `openvidia-rs --version` | Print the installed version |
| `openvidia-harness` | Open the native Rune desktop harness |
| `openvidia-harness serve [--root DIR]` | Run the headless harness and embedded multi-provider bridge |
| `openvidia-harness validate --root DIR` | Validate TeamSwarm orders in a project |
| `openvidia-harness status --root DIR` | Print persisted harness state as JSON |
| `openvidia-harness --snap FILE` | Render the native client headlessly to a PNG |

The dashboard URL carries a one-time token in the query string. The page moves
it into `sessionStorage` and removes it from the visible URL. The token is never
printed.

`update` is not part of the Rust binary. Replace the tarball and restart the
user service. See [rollback](#rollback).

---

## Client setup

`openvidia-rs setup` configures OpenCode and Jcode, backing up each file it
changes. A second run with no user changes writes nothing.

OpenCode manual configuration:

```json
{
  "provider": {
    "openvidia": {
      "npm": "@ai-sdk/openai-compatible",
      "options": { "apiKey": "ignored", "baseURL": "http://localhost:1919/v1" },
      "models": { "openvidia": { "name": "OpenVidia", "tools": true } }
    }
  },
  "model": "openvidia/openvidia"
}
```

Codex CLI:

```bash
openvidia-rs run codex
codex --model openvidia
```

The child process gets `OPENVIDIA_API_KEY`, `OPENAI_BASE_URL` and
`OPENAI_API_KEY`. No configuration file is edited.

Codex starts in a read-only sandbox, so an answer that has to write a file needs
`--sandbox workspace-write`. It also needs a provider block in
`~/.codex/config.toml` before it starts at all; `openvidia-rs run codex` prints
the exact block. Measured on 13 December: without the flag the answer arrives and
the file never appears.

Claude Code:

```bash
export ANTHROPIC_BASE_URL=http://localhost:1919
export ANTHROPIC_API_KEY=ignored
claude --model openvidia
```

In `-p` (print) mode Claude Code cannot write files unless the call allows it:
pass `--permission-mode acceptEdits`. Measured on 13 December, same shape as Codex.

Antigravity desktop:

```bash
openvidia-rs run antigravity
```

The app starts with `CLOUD_CODE_URL` pointing at the proxy. Sign-in, plan and
plugins still come from Google; every generation is answered by your models:
NVIDIA models through the key rotation, and Claude (`claude-*`) through an
Anthropic API key kept in the file `anthropic_key` of the config directory.
Sub-agents that ask for a Google model are answered by `openvidia` or by the
model named in `OPENVIDIA_CLOUDCODE_FALLBACK`. Options, limits and the
diagnostic dump are in [docs/antigravity/USO.md](docs/antigravity/USO.md).

OpenCode can also use the live catalog directly. Select a model in the
dashboard or use `openvidia/openvidia` to follow the active selection.

---

## How it works

```text
Client -> localhost:1919/v1 -> OpenVidia -> NVIDIA NIM      (legacy ids, on-nim/)
                              |           |-> OpenRouter    (on-opr/)
                              |           |-> TokenRouter   (on-tkr/)
                              |           `-> Experiential  (on-exp/)
                              |-- chat/completions: OpenCode, OpenAI clients
                              |-- responses: Codex adapter
                              |-- messages: Claude Code adapter
                              `-- models: merged live catalogs plus Build metadata
```

Requests pass through provider selection, endpoint selection, key rotation, model
profiles and, for chat, the optional provider fallback. A request is never
replayed after output has reached the client.

### Routing

A request that names a `provider/model` is never rewritten. The aliases
`openvidia`, `claude-*`, `gpt-*` and an empty model are classified locally from
their text: classification, extraction and short answers go to Nemotron Lightning
or Super VL, ordinary code to Inkling, and hard work to Step 5 with Kimi K3.1 as
the second choice. `x-openvidia-route` selects a route for one request and
`x-openvidia-agent` filters it by agent. Within a route, models with at least five
recent samples are ordered by reliability, then median TTFT; traffic reorders the
listed candidates but never adds a model outside the route. Details and the route
file format are in [docs/rust/SMART-ROUTING.md](docs/rust/SMART-ROUTING.md).

### Providers

Every provider has its own key pool, endpoint breaker, health and catalog. The
prefix chooses the provider; only the upstream `model` field loses the prefix.

| Prefix | Provider | Default base URL |
|--------|----------|------------------|
| `on-nim/` | NVIDIA NIM (also every unprefixed legacy id) | `https://integrate.api.nvidia.com/v1` |
| `on-opr/` | OpenRouter | `https://openrouter.ai/api/v1` |
| `on-tkr/` | TokenRouter | `https://api.tokenrouter.com/v1` |
| `on-exp/` | Experiential | `https://api.experientiallabs.ai/v1` |

- `keys.json` holds the NVIDIA NIM keys. `provider-keys.json` holds one key array
  per other provider (`openrouter`, `tokenrouter`, `experiential`); the dashboard
  writes it. `OPENVIDIA_OPENROUTER_KEYS`, `OPENVIDIA_TOKENROUTER_KEYS` and
  `OPENVIDIA_EXPERIENTIAL_KEYS` take several keys separated by commas. A provider
  is off until you add a key in one of these two ways: a generic variable such as
  `OPENROUTER_API_KEY` is never read, it may be a paid key meant for another program.
- Base URLs can be overridden with `provider-endpoints.json`
  (`{"tokenrouter":"https://..."}`) or the environment variables
  `OPENVIDIA_OPENROUTER_BASE_URL`, `OPENVIDIA_TOKENROUTER_BASE_URL` and
  `OPENVIDIA_EXPERIENTIAL_BASE_URL`. Only HTTPS or loopback HTTP is accepted.
- `GET /v1/models` merges the NIM list, with legacy unprefixed ids and the
  `openvidia` alias first, and each configured provider's prefixed **free**
  catalog. Paid provider models (including per-request or per-media prices) are
  hidden by default; `OPENVIDIA_INCLUDE_PAID=1` lists them too. Provider catalogs
  are cached for five minutes; a failure keeps the last good list and waits
  thirty seconds before retrying.
- An explicit prefixed model is never silently rewritten to another model. The
  payload of a non-NIM provider is not altered beyond stripping the prefix from
  `model`: NIM thinking/effort options and compaction apply only to NIM.
- Cross-provider failover happens only through an explicit
  `provider-failover.json` map such as
  `{"on-nim/vendor/a": ["on-tkr/vendor/a"]}`. `X-OpenVidia-Strict-Model: 1`
  disables it. Every failover is visible in `X-OpenVidia-Provider`,
  `X-OpenVidia-Served-Model` and `X-OpenVidia-Failover` and recorded in
  `failover.jsonl`.
- `/ops/providers`, `/ops/keys?provider=on-opr`, `/api/providers` and the
  dashboard Providers panel expose per-provider pools, keys, health and catalog
  state.

### Rotation and timeouts

- The catch-all route uses a 90 second first-attempt probe, then the model
  profile timeout. Without streaming the first attempt gets the profile timeout
  when it is longer, because the first byte is the whole answer.
- Responses and Messages use the model profile from the first attempt.
- Kimi K3.1 uses 180 seconds, Nemotron 3 Ultra 170 seconds, z-ai 120 seconds,
  MiniMax 60 seconds, the other NVIDIA models use 45 seconds and the default is 60
  seconds.
- Gateway failures spend the bounded attempt budget. Worker exhaustion has its
  own retry bound.
- A queue deadline from NVIDIA returns `503` with `Retry-After: 15`.
- A successful stream sends keepalive comments while the model has not produced
  its first byte, where the client protocol supports them.

Profiles live in `rust/crates/ov-app/src/model_profiles.rs`. Rotation behavior
lives in `rust/crates/ov-rotation/src/engine.rs`.

### Thinking and effort

The thinking and effort choice follows the model the proxy actually serves, not
a single switch for every model. An explicit per-model entry wins, then the
shipped model policy, then the global value for models without a policy:

| Model | Default |
|-------|---------|
| `moonshotai/kimi-k3.1-pro` | native `reasoning_effort: max` |
| `z-ai/glm-5.3-flash` | native `reasoning_effort: low` |
| `thinkingmachines/inkling-2-small` | native `reasoning_effort: none` (thinking off) |
| `nvidia/*`, `poolside/*` | thinking off (fast first token) |
| everything else | the model default |

Inkling ignores the chat-template toggle, so the proxy turns its reasoning off
through the native level instead. MiniMax M3.1 and Step 5 Preview also read
`reasoning_effort` directly, but they already run fast on the default and only
change when a per-model or global effort asks for it.

The dashboard buttons write the per-model entry for the active model; `auto`
removes it and restores the policy. A global value set there still applies to
models without a policy. Aliases routed to another model get that model's
settings, so `openvidia` on a Nemotron does not inherit Kimi's effort.

### Fallback

Fallback is off by default. Turn it on in the dashboard or with
`"fallback": "auto"` in `model_options.json`. A swap only happens for chat
requests when the requested model is queued, has an open circuit or fails every
key rotation. A model without a quality class is never swapped implicitly.

Swaps are announced in `X-OpenVidia-Served-Model` and
`X-OpenVidia-Failover` headers, in the reply's `model` field and in
`failover.jsonl`. `X-OpenVidia-Strict-Model: 1` disables swaps for one request.
When no allowed target exists the proxy answers `503`; it does not silently use
a weaker model.

### Compaction

When a history exceeds the estimated budget, OpenVidia reuses a cached summary,
summarizes only the oldest new slice, or trims the history. The client waits at
most `inline_deadline` seconds. A summary that misses the deadline continues in
the background and is used on the next turn.

Configuration is optional in `~/.config/openvidia/compaction.json`. The most
important field is `model_budgets`, because NVIDIA does not advertise the
context window on `/v1/models`. The proxy can learn a real limit from an
overflow rejection and stores it in `model_limits.json`.

---

## Native harness (preview)

The harness is a preview: it is not in the release packages yet, you build it
from source, and some of its messages are still in Italian.

`openvidia-harness` is the native Rust desktop harness in this workspace. It is
like herdr in shape: a persistent headless runtime owns projects, workers,
child processes and state, and the Rune client is a native front over that
runtime. TeamSwarm is ported into Rust inside the binary (`.teamswarm` and
`docs/squadra/giro-*/` formats stay compatible); it is not a Node plugin or
sidecar. The OpenVidia multi-provider engine is embedded in the same process as
the bridge, so `openvidia-harness serve` offers `/v1/*`, `/v1/messages`,
`/v1/responses` and `/v1internal:*` while also exposing the harness API.

```bash
cargo build --release -p ov-harness --bins    # openvidia-harness and teamswarm
openvidia-harness --snap harness.png          # headless proof of the Rune client
openvidia-harness serve --root .
teamswarm docs/squadra/giro-N --parallel 2    # native round engine (OpenCode workers in ~/.cache/teamswarm)
teamswarm --status | --vote | --guard --once
```

The Rune window has Board, Providers and Workers views, project and round
navigation, order cards, a native "Plan worker" action, provider pool and free
catalog status, and worker logs/status. The addressable state, commands and API
are documented in [docs/rust/HARNESS.md](docs/rust/HARNESS.md). To write your first
order, follow [docs/rust/ORDERS.md](docs/rust/ORDERS.md). Rune is pinned
to its `dev` revision in `rust/Cargo.toml`; the existing web dashboard remains
as a compatibility surface on the proxy port.

---

## Dashboard

`openvidia-rs` opens the browser dashboard; the native Rune desktop window is
`openvidia-harness`. The proxy binary itself keeps no native window or tray.

| Section | Contents |
|---------|----------|
| Status | Proxy state, port, active model, thinking and effort for the active model, fallback, start/stop/restart |
| Stats | Requests, success, rotations, cooldowns, RPM |
| Models | Tested tools, Recent, Favorites, All, provider filter, search and checks, model logos, Antigravity list scope, p95 TTFT and tokens/s from live traffic |
| Keys | NVIDIA NIM per-key health, cooldown, RPM, add and remove |
| Providers | Per-provider pools, endpoint health, catalog counts, add and remove provider keys |
| Model health | Per-model reliability, p95 TTFT and tokens/s from live traffic |
| Activity | Live SSE log stream |
| Daily bench | Quality score from the daily coding bench, marked stale after 24 hours |
| CLI Setup | Copy-paste snippets for the supported clients |

The default **Tested tools** view requires fresh local evidence of streaming,
a forced tool call and a tool-result round trip. It is evidence, not a quality
ranking. A model can be listed by NVIDIA and still return 404 or time out.

---

## Configuration

The configuration directory is `~/.config/openvidia/` on Linux. Existing Python
installations use the same files and schemas.

| File | Purpose |
|------|---------|
| `keys.json` | NVIDIA NIM API keys |
| `provider-keys.json` | API keys for OpenRouter, TokenRouter and Experiential (`{"openrouter":[...]}`) |
| `provider-endpoints.json` | Optional base URL overrides per prefixed provider |
| `provider-failover.json` | Optional explicit cross-provider failover targets per prefixed model |
| `presets.json` | Starred models |
| `active_model` | Active model |
| `model_options.json` | Thinking/effort policy and fallback |
| `compaction.json` | Compaction tuning |
| `timeouts.json` | Global timeout overrides |
| `model_limits.json` | Learned context windows |
| `model-validation.json` | Expiring tool-check evidence |
| `build-catalog.json` | NVIDIA Build metadata cache |
| `endpoints.json` | Additional NVIDIA endpoints |
| `providers.json` | Optional legacy fallback providers (unchanged) |
| `cloudcode_model` | Model the `openvidia` alias uses inside Antigravity |
| `control_token` | Token the dashboard and `/api/*` use, generated on first start |
| `cli_targets.json` | Per-client command lines used by `openvidia-rs run` |

Measurements live in the data directory, not the configuration one:
`~/.local/share/openvidia/traffic.jsonl` and `failover.jsonl` on Linux,
`%LOCALAPPDATA%\openvidia` on Windows and `~/Library/Application Support/openvidia`
on macOS. No prompt, response text, header or key is written there.

Keys are stored in cleartext in the configuration directory. File permissions
reduce accidental exposure; they do not protect against malicious code running
as the same user.

### Environment

These variables are read at start and win over the configuration files. The
configuration and data directories follow `XDG_CONFIG_HOME` and `XDG_DATA_HOME`
when they are set.

| Variable | Default | Purpose |
|----------|---------|---------|
| `OPENVIDIA_PORT` | `1919` | Port to listen on. `--port` wins over it. |
| `OPENVIDIA_API_KEY` | unset | Key for one process. `openvidia-rs run` sets it for the child it starts and writes nothing. |
| `OPENVIDIA_MAX_IN_FLIGHT` | off | A positive integer caps concurrent forwarded requests; when the cap is reached the proxy answers `429` with `Retry-After: 5`. |
| `OPENVIDIA_LOAD_THRESHOLD` | off | A positive number turns on a load cap (Linux): while the host one-minute load average is above it, the effective cap is tightened (never loosened) to `OPENVIDIA_LOAD_MAX_IN_FLIGHT`, and the other requests get `429` with `Retry-After: 5`. 16 suits a laptop. |
| `OPENVIDIA_LOAD_MAX_IN_FLIGHT` | 3 | Concurrent forwarded requests allowed above the load threshold. |
| `OPENVIDIA_UPSTREAM_ENDPOINTS` | from `endpoints.json` | Comma-separated upstream endpoints, and it wins over the file. |
| `OPENVIDIA_INCLUDE_PAID` | off | `1` includes paid models in prefixed provider catalogs; by default only free models are listed. |
| `OPENVIDIA_OPENROUTER_BASE_URL` | `https://openrouter.ai/api/v1` | OpenRouter base URL; wins over `provider-endpoints.json`. |
| `OPENVIDIA_TOKENROUTER_BASE_URL` | `https://api.tokenrouter.com/v1` | TokenRouter base URL; wins over `provider-endpoints.json`. |
| `OPENVIDIA_EXPERIENTIAL_BASE_URL` | `https://api.experientiallabs.ai/v1` | Experiential base URL; wins over `provider-endpoints.json`. |
| `OPENVIDIA_OUTBOUND_PROXY` | `HTTPS_PROXY`, then `HTTP_PROXY` | Proxy used for upstream calls. |
| `OPENVIDIA_HTTP2` | on | `0`, `false`, `no` or `off` disables HTTP/2 to the upstream. |
| `OPENVIDIA_LOG_FORMAT` | text | `json` writes the log lines as JSON. |
| `OPENVIDIA_LIVE_CATALOG` | off | `1` starts the live catalog cycle, which spends upstream requests; it never starts by itself, and a fully saturated key pool skips the cycle and logs it. |
| `OPENVIDIA_LIVE_CATALOG_INTERVAL_HOURS` | `24` | Hours between live catalog cycles. |
| `OPENVIDIA_LIVE_CATALOG_MAX_MODELS` | every model | How many models one live cycle probes. |
| `OPENVIDIA_CLOUDCODE_UPSTREAM` | `https://daily-cloudcode-pa.googleapis.com` | Upstream for the Antigravity Cloud Code adapter. |
| `OPENVIDIA_CLOUDCODE_GOOGLE_MODELS` | off | `1` sends Google model names to Google; ours answer a `429` that follows. |
| `OPENVIDIA_CLOUDCODE_FALLBACK` | `openvidia` | Alias that answers Google model names for the adapter. |
| `OPENVIDIA_CLOUDCODE_DUMP` | off | Directory where the adapter saves request bodies and error messages for diagnosis. Headers and tokens are never written. |
| `OPENVIDIA_ANTHROPIC_BASE` | `https://api.anthropic.com` | Base used when the adapter answers with a Claude model and an Anthropic key. |


---

## API

| Method | Path | Description |
|--------|------|-------------|
| `*` | `/v1/{path}` | Forward to the prefixed provider, or NVIDIA NIM for legacy ids |
| `POST` | `/v1/responses` | OpenAI Responses adapter |
| `POST` | `/v1/messages` | Anthropic Messages adapter |
| `POST` | `/v1internal:{method}` | Antigravity Cloud Code adapter: our models answer, everything else goes to Google with the account token the app sent |
| `GET` | `/v1/models` | Merged NIM and prefixed free provider catalogs plus Build metadata |
| `GET` | `/health` | Health and key count |
| `GET` | `/ready` | Whether the proxy can serve requests |
| `GET` | `/api/status` | Dashboard state, token protected |
| `GET` | `/api/stats` | Counters, token protected |
| `GET` | `/api/keys` | Masked keys, token protected |
| `GET` | `/api/keys/stats` | Live per-key counters, cooldowns and RPM, token protected |
| `POST` | `/api/keys/add` | Add a key, token protected |
| `POST` | `/api/keys/remove` | Remove a key, token protected |
| `POST` | `/api/keys/reveal` | Show one stored key, token protected |
| `GET/POST` | `/api/model` | Get or set the active model |
| `GET/POST` | `/api/presets` | Get or save starred models |
| `GET/POST` | `/api/thinking` | Reasoning mode |
| `GET/POST` | `/api/reasoning-effort` | Reasoning effort |
| `GET/POST` | `/api/fallback` | Fallback policy |
| `GET/POST` | `/api/cloudcode-scope` | Antigravity list scope (favorites only) |
| `POST` | `/api/start`, `/api/stop`, `/api/restart` | Proxy lifecycle, token protected |
| `GET` | `/api/model-health` | Learned per-model health across all providers |
| `GET` | `/api/providers` | Per-provider pools, masked keys, catalogs and endpoints, token protected |
| `POST` | `/api/provider-keys/add`, `/api/provider-keys/remove` | Add or remove a provider key, token protected |
| `GET` | `/api/logos` | Model family logo index |
| `GET` | `/logos/{file}` | Bundled model family logo |
| `GET` | `/logos/catalog.json` | Logo catalog for sidecars |
| `POST` | `/api/test-model`, `/api/validate-model` | Bounded tool and availability probes, token protected |
| `GET` | `/api/logs/stream` | Live SSE activity stream, token protected |
| `GET` | `/ops/health` | Pool, endpoints and recent logs |
| `GET` | `/ops/keys` | Per-key counters and cooldowns (`?provider=on-opr` selects a provider) |
| `GET` | `/ops/providers` | Per-provider pool, endpoint and catalog summary |
| `GET` | `/ops/traffic` | Per-model samples, reliability, TTFT p50/p95, total p50 and tokens/s |
| `GET` | `/ops/bench` | Daily quality bench merged with the live model list |

`/v1/*` is deliberately unauthenticated, as in the Python version. Any local
process that can reach the port can consume the configured quota. `/api/*` and
`/ops/*` require the control token.

---

## Rollback

The last Python-capable tree is archived at tag `python-final` and branch
`python`, both at commit `e36ec6d`. The Python package reads and writes the same
configuration files.

1. Stop the Rust unit:

   ```bash
   systemctl --user disable --now openvidia-rs.service
   ss -ltnp 'sport = :1919'
   ```

2. Install or start the Python front end from the archive, or use the Python
   environment already installed on the machine.

3. Check `/health`, then send one real request through your client.

Never run both services at the same time. Detailed file formats and restore
steps are in `docs/rust/ROLLBACK.md`.

---

## Development

Use English for code, comments, documentation, commits and pull requests.

```bash
cd rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
node --test crates/ov-app/web/dashboard.test.cjs
```

The harness tests need Node and `bwrap` on the `PATH`: without them some of them fail.

From the repository root: the plugin, version and skills checks.

```bash
node --test plugins/team/sidecars/team_board/test/
node scripts/check-versions.mjs
node scripts/check-skills.mjs
```

`timeouts.json` overrides the client defaults for `connect`, `read`, `write`
and `pool`. A positive finite number replaces only its own key; an invalid or
malformed file leaves the defaults in place. The per-model read profile still
wins for the first and later attempts on its route.

One process per configuration directory is enforced by `proxy.lock`.

Build the release tarball and checksum:

```bash
packaging/rust/package.sh <version>
packaging/windows/package.sh <version>
```

Tests isolate user configuration and mock upstream traffic. Live provider
checks need real keys and spend quota; they are separate from the offline
suite. Do not infer model quality, tool support or availability from catalog
metadata alone.

### Workspace

| Crate | Responsibility |
|-------|----------------|
| `ov-app` | HTTP server, dashboard, CLI, adapters and app state |
| `ov-config-core` | Config paths, keys, token, atomic writes |
| `ov-http` | Upstream client, endpoint breaker, relay and provider fallback |
| `ov-rotation` | Key rotation, failure taxonomy and RPM ladders |
| `ov-protocol` | SSE, compaction, Responses and Messages translation |
| `ov-probe` | Validation probes and live catalog cycle |

---

## Security

The proxy binds loopback only. See [SECURITY.md](SECURITY.md) before exposing
it through a proxy, tunnel or shared host. Report vulnerabilities privately,
not in a public issue.

## License

MIT.

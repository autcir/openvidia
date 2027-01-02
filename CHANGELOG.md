# Changelog

All notable changes to TeamSwarm (OpenVidia up to 4.2.0) will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [5.0.0] - 2027-01-02

### Changed

- OpenVidia is now TeamSwarm. The repository is `autcir/teamswarm`, the site is `teamswarm.studiocentos.com`, and the old addresses redirect.
- The command is `teamswarm`. The installers keep `openvidia-rs` as a second name for it, so scripts keep working.
- The systemd unit is `teamswarm.service`. Run the installer with `--service` to move: it copies your overrides, stops `openvidia-rs.service` and keeps a backup of it. Without `--service` the old unit stays and keeps working.
- Release files start with `teamswarm-`. `scripts/get.sh` still finds the older releases.
- `install.sh` in the source tree builds and then runs the same installer as the releases.

### Kept

- Nothing to change in your settings: `~/.config/openvidia`, `.openvidia/team.json`, the `OPENVIDIA_*` variables, the `X-OpenVidia-*` headers, the model name `openvidia`, the provider name `openvidia`, the plugin ids and port 1919 are the same.

### Fixed

- An installer that finds another program called `teamswarm` leaves it alone and installs the command as `openvidia-rs`.

### Removed

- `scripts/passa-a-rust.sh`, the move from the Python service of 2026. `scripts/torna-a-python.sh` stays.

## [4.2.0] - 2027-01-02

### Added

- `openvidia-rs team` runs several OpenCode workers on one Git project. Each works on its own copy, and a change is applied only when it stays inside its order and the project's checks pass. See `docs/TEAM.md`.

### Changed

- The site publish and the release run on GitHub-hosted machines. Released packages carry a build-provenance attestation again.

## [4.1.0] - 2027-01-01

### Changed

- The repository is now `autcir/openvidia-harness`. The program is still called `openvidia-rs`, and the old address redirects.
- The README is shorter. The details moved to `docs/HOW-IT-WORKS.md`, `docs/CONFIGURATION.md` and `docs/API.md`.
- The manual install in the README follows redirects, so it keeps working when the repository moves.
- The site links the privacy notice and the studio pages of Barcelona and Salerno.
- The checks run on GitHub Actions, on GitHub-hosted machines. They replace CircleCI.
- Dependencies: tokio 1.55, toml_edit 0.25.22 and next 16.5.3.

### Fixed

- When the provider answers `404` three times in a row for the active model, that model is replaced, so a withdrawn
  model no longer fails every request.
- A `403` about one model no longer retires the key, and a retired key is tried again after its cooldown.

## [4.0.0] - 2026-12-25

### Added

- Multi-provider proxy with explicit model prefixes: `on-nim/` (NVIDIA NIM,
  also every unprefixed legacy id), `on-opr/` (OpenRouter), `on-tkr/`
  (TokenRouter) and `on-exp/` (Experiential).
- Per-provider key pools, endpoint breakers, base URLs, health, RPM tracking
  and catalog caches (`providers.rs`, `provider_registry.rs`).
- `provider-keys.json` for non-NIM keys (or `OPENVIDIA_*_KEYS` variables) and
  `provider-endpoints.json` for base URL overrides.
- Merged `/v1/models` catalog: legacy NIM rows stay unprefixed, each configured
  provider contributes prefixed rows with metadata, health, validation and
  `free` flags.
- Explicit cross-provider failover through `provider-failover.json`, disabled
  by `X-OpenVidia-Strict-Model: 1`, with visible `X-OpenVidia-Provider`,
  `X-OpenVidia-Served-Model` and `X-OpenVidia-Failover` headers.
- Dashboard Providers panel (pools, catalogs, endpoint health, add/remove
  provider keys) and provider model filter.
- `/ops/providers`, `/ops/keys?provider=`, `/api/providers`,
  `/api/provider-keys/add` and `/api/provider-keys/remove`.
- Provider catalogs list free models only by default: OpenRouter, TokenRouter
  and Experiential rows must be marked free (`:free`/`-free`) or have every
  published price at zero. `OPENVIDIA_INCLUDE_PAID=1` includes paid models.
- Model ids with `:` (for example `on-exp/gpt-6-luna:free`) are valid in model
  selection, presets and validation.
- Replay tests for prefixed chat and SSE streaming, provider pools and catalogs,
  ops routes, explicit failover and the `/v1/messages` and `/v1/responses`
  bridges.
- `OPENVIDIA_LOAD_THRESHOLD`, off by default: above that one-minute load average at most 3 requests are forwarded at a time.
- `scripts/get.sh`: one command installs the released Linux x86_64 build (`curl -fsSL <raw URL> | sh`, add `| sh -s -- --service` for the user service). It downloads the latest release, checks the `.sha256` file, unpacks the tarball and runs its `install.sh`; nothing is installed when the checksum differs. `scripts/get.test.sh` tests it against a fake release and runs in the Shellcheck job. The README and the site show the command.
- `scripts/check-versions.mjs` compares the version in `rust/Cargo.toml` with
  `site/package.json` and the page fallback, and the Site build job runs it, so
  the published install snippet cannot drift from the binary again.
- The Site build job runs `npm run check`, the browser checks in
  `site/README.md`, on the export it just built.

### Changed

- `install.sh` copies a systemd unit that differs from ours to `openvidia-rs.service.bak-<date>` before it writes the new one,
  and says so. Your own lines belong in `systemctl --user edit openvidia-rs.service`: no installer touches that file.
- Extra provider keys from the environment go in `OPENVIDIA_OPENROUTER_KEYS`, `OPENVIDIA_TOKENROUTER_KEYS` and
  `OPENVIDIA_EXPERIENTIAL_KEYS`, separated by commas. Generic names such as `OPENROUTER_API_KEY` are never read.
- Protocol adapters and the dashboard treat non-NIM providers as pass-through:
  only the upstream `model` field loses its prefix; NIM thinking/effort options
  and compaction apply only to NIM.
- `/ready` and `/health` count keys across all configured providers.
- On the site, a jump to a section no longer counts the header offset twice: it landed exactly on the 20% line the contents rail uses, so the rail could mark the previous section.
- Pull request checks moved from the self-hosted GitHub workflow to CircleCI (`.circleci/config.yml`): Rust formatting, Clippy,
  tests and unused dependencies, the dashboard and plugin tests, the Windows package, the site build with its browser checks
  and Shellcheck. `.github/workflows/ci.yml` is removed. The site publish and the release stay on GitHub workflows.
- The public page names the Windows zip next to the Linux tarball, with the
  download name, `install.ps1` and the `%APPDATA%\openvidia` configuration
  directory.
- The README documents every environment variable the binary reads, the files
  in the configuration and data directories, and the Antigravity adapter row in
  the API table.
- The `wayfinder` tracker for the Python graph engine moved from `docs/` to
  `docs/archive/python/`, and the finished Rust improvement loop moved to
  `docs/archive/rust/loop/`: both describe work that is not in `main`.

### Fixed

- The dashboard asks the provider before it saves a key. An invented key was stored and shown as live. If the provider
  does not answer in time the key is saved and the message says it is not checked yet.
- Without a key the dashboard says so, and shows the key form first with the link to get one. It used to show a green
  light, with the form below the fold.
- Adding the first key loads the model list at once instead of within a minute.
- The status panel no longer breaks its labels into pairs of letters: it has a row of its own at every width.
- A new user lands on the list of chat models, with whole buttons on a phone, instead of on an empty list.
- The All list shows the models that can chat. Embedding, safety and detection models appear when you search for them,
  and `/v1/models` marks them with `"chat": false`.
- `openvidia-rs run codex` reaches OpenVidia. Codex ignores `OPENAI_BASE_URL`, so the prompt went to
  `api.openai.com` unless `~/.codex/config.toml` had a provider block. The provider is now on the command line of that run.
- Building from source without rustup needs Rust 1.99, as the README now says.
- `openvidia-rs setup` connects an OpenCode that was just installed. It used to skip it, because
  OpenCode writes no configuration file until somebody creates one.
- `model: auto` no longer offers again a model that just failed, and says what to do when none answers.
- A hard question asked in English or Spanish reaches the strong model. The words that marked a
  request as hard were almost all Italian, so it went to a light one.
- A model that the provider no longer serves or has retired, or that stays silent, rests for a few minutes and is tried again later. The question moves to the next model of its route within the same 170 seconds, and the answer names both models. A hard question can also go to a model that did as well on the hard tasks of the bench. While another model can answer, one that has not answered lately has 25 seconds to start and, for a whole answer, one minute to stop thinking and write. A model that spends every token on reasoning gives way to the next one instead of returning an empty answer.
- NVIDIA is always asked to stream. A client that wants a whole answer still gets one JSON: OpenVidia puts it together. A model that writes a long answer is no longer cut, and a silent one is found at once.
- A connection that breaks is tried again instead of being reported as a slow model.
- A request without streaming is no longer cut after 90 seconds when its model is allowed more.
- Nemotron 3 Ultra gets 170 seconds before the first byte instead of 45. Without streaming, long
  answers came back as `504`.
- When the proxy itself refuses a request, the error body and the traffic log carry a `reason`:
  `slots_full`, `keys_resting` or `account_throttled`.
- A new installation without keys starts and opens the dashboard, where the first key is added. It used to stop and
  point at `setup`, which never asked for one. A key of any provider is enough: only NVIDIA keys used to count.
- `install.sh` builds with the pinned Rust toolchain. It used the default one of the machine, whatever its version.
- `setup`, `run` and the dashboard snippets name the installed command, `openvidia-rs`.
- A route no longer picks a model whose recent requests all failed: its circuit
  closes again after two minutes, so each hard request waited for the whole
  timeout. With no other model in the route the answer is an immediate 503.
- An edited `instradamento.json` applies to the next request, without a restart.
- The Antigravity model picker keeps our models in one section per provider
  when the proxy merges them into Google's real `fetchAvailableModels` answer:
  they are no longer appended to every Google group, which hid the provider
  sections and listed `openvidia` twice.
- The shipped systemd unit no longer sets `OPENVIDIA_HTTP2=0`. That line came
  from the Python front end and contradicted the documented default; the Rust
  client negotiates HTTP/2 with ALPN and falls back to HTTP/1.1 when the
  upstream or a proxy refuses, so nothing needs to disable it.

## [3.0.3] - 2026-12-14

### Added
- `GET /ops/bench` returns the daily quality bench (real coding tasks) merged
  per served model with the daily ranking, plus the age of each file. The
  dashboard has a **Daily bench** cell that marks a result older than 24 hours as
  stale, next to the existing live traffic health.
- `plugins/team/bin/bench-daily.mjs` and the `openvidia-bench` systemd units run
  the Team bench every morning on the models the proxy actually served, so the
  Team Bench tab and the dashboard show a fresh quality score instead of a
  months-old file.
- Traffic measurements on completed client requests, saved in
  `<data_dir>/traffic.jsonl` with the requested and served model, TTFT, total
  duration, completion tokens, outcome and status. `GET /ops/traffic` reports
  per-model samples, reliability, TTFT p50/p95, total p50 and tokens/s; the
  dashboard model-health panel shows p95 TTFT and tokens/s from the same store.
  No prompts, response text, headers or keys are recorded.
- Chat streams request the final `stream_options.include_usage` chunk when the
  client has not chosen, so completion tokens and tokens/s are measured on real
  streaming traffic. An explicit client value is never overwritten.
- Claude Code and Codex plugin marketplace at the repo root
  (`.claude-plugin/marketplace.json`): `openvidia-team` for the Team plugin and the new
  `openvidia-usage` skill plugin, which teaches any coding agent the endpoint, model
  choice per job, provider spread and what to do on a 429 or a quota end.
- `scripts/check-skills.mjs` checks the Agent Skills frontmatter of every `SKILL.md` under
  `plugins/` and every source in the marketplace index, with tests in
  `scripts/check-skills.test.mjs`. `plugins/NVIDIA-SKILLS.md` explains how to use NVIDIA's
  official skills next to OpenVidia.
- `plugins/` folder. First plugin: Team for Antigravity (swarm rules, skill, four
  agents and a side panel with Bench, Providers and Brain tabs added to the native
  swarm panel at runtime). Install with `plugins/install-antigravity.sh`.
- Antigravity desktop support. `openvidia-rs run antigravity` starts the app
  against the proxy (`CLOUD_CODE_URL`). The `/v1internal` Cloud Code adapter
  answers generation with NVIDIA models and with Claude (Anthropic API key in
  `anthropic_key`); everything else (sign-in, plan, plugins, model list) comes
  from Google and our models are merged in. Sub-agents asking for Google models
  are answered by `OPENVIDIA_CLOUDCODE_FALLBACK` (default `openvidia`).
- `cloudcode_model` file in the config directory: model used for the
  `openvidia` alias inside Antigravity.
- `OPENVIDIA_CLOUDCODE_DUMP` saves request bodies and error messages for
  diagnosis (headers and tokens are never written).
- The public site is a product page: one route, verified in a real browser,
  with the live dashboard screenshots and the install, routing, rotation,
  fallback, dashboard, API and rollback sections. The Pages workflow publishes
  the export to the `pages` branch.
- The release workflow builds the Windows zip with MinGW-w64 and attaches it
  next to the Linux tarball, with provenance attestations for both files, so a
  tag produces a complete release without a manual upload.
- The Pages workflow reads the binary version from `rust/Cargo.toml` at build
  time, so the install snippet on the public site cannot drift from the release.
- `scripts/check-skills.mjs` reads the marketplace sources and fails when a
  plugin ships a root manifest and the Claude Code manifest disagrees or is
  missing, naming the fields that differ.

### Changed
- Team Bench: a Quality column from the daily bench or ranking, one row per
  served model (`openvidia/` prefix removed to meet live traffic), and the cache
  is read from `~/.cache/teamswarm` when `~/.cache/squadra` does not exist.
  Models from other providers in the shared cache are not shown.
- `/ops/traffic` rows now carry a `recent` window with the last 20 samples. The
  Team Bench tab prefers it once the routing minimum is met, and no longer
  reports a missing bench cache as an error, so a model change shows up within a
  few requests instead of waiting for the 256-sample history to roll over.
- Inkling 2 Small now turns reasoning off through its native
  `reasoning_effort: none`; the chat-template toggle does nothing on this model.
  Median total time on a two-sentence question fell from 15.6 s to 3.4 s and the
  generated tokens from 273 to 90, with a complete answer. MiniMax M3.1 and Step
  5 Preview already answered in about 2 s at the median and are unchanged by
  default; an explicit effort now reaches them in the levels they document.
- GLM-5.3 Flash now sends its native `reasoning_effort: low` by default. Its
  template ignores `enable_thinking` and otherwise falls back to maximum
  reasoning, which inflated long answers; the first byte remains bound by
  NVIDIA's upstream queue. A client value still wins.
- Thinking and reasoning effort now follow the model the proxy actually serves: an
  explicit per-model entry wins, then the shipped policy (Kimi native `max`,
  `nvidia/*` and `poolside/*` thinking off), then the global value for models
  without a policy. An alias routed elsewhere gets that model's settings, and the
  dashboard shows the resolved value for the active model.
- Team for Antigravity: the Bench tab now merges OpenVidia's live traffic
  (`/ops/traffic`: samples, reliability, p95 TTFT, tokens/s) over the cached
  bench files, so it shows the models the proxy actually serves and how fast.
- Client aliases (`openvidia`, `claude-*`, `gpt-*`, empty model) are routed by the
  request content: classification, extraction and short answers go to Nemotron
  Lightning or Super VL, ordinary code to Inkling, hard work to Step 5 with Kimi
  K3.1 as the second choice. An explicit `provider/model` and `x-openvidia-route`
  are never rewritten. Thinking stays off for ordinary routed traffic, and
  compaction uses Lightning.
- Within a route, models with a fresh proof and at least five recent samples are
  ordered by reliability, then median TTFT, so faster equivalent models win
  automatically. The route file lists the candidates; traffic can reorder them,
  never add a model outside the route.
- Kimi K3.1 Pro now defaults to its native `reasoning_effort: max`. Explicit `low`,
  `high` and `max` request values are preserved, including through the Responses
  adapter; `none`/`minimal` map to `low`, `medium` to `high`, and `xhigh` to `max`.
  The dashboard offers `max`, with `auto` restoring the model default. On other
  models `max` currently uses the same generic thinking payload as `high`.
- Claude in the Antigravity adapter now uses Anthropic's native `POST /v1/messages`
  instead of the OpenAI-compatibility endpoint, which has no prompt caching. Requests
  carry `cache_control` on the last system block, the last tool and the last block of
  the last user message (skipped for prompts under about 1500 characters), so each step
  of an agent reads the growing context from cache. Cache creation and read tokens are
  counted in the prompt usage and logged once per request. `OPENVIDIA_ANTHROPIC_BASE`
  overrides the API base for tests.
- The dashboard drops emoji glyphs, endless pulses and the background grid.
- Team ships one manifest instead of two that had drifted:
  `plugins/team/plugin.json` and `plugins/team/.claude-plugin/plugin.json`
  carry the same bytes, because Antigravity reads the root file and Claude Code
  reads the dot-directory one.

### Fixed
- A request body that is not a JSON object is refused locally with 400 instead of
  being forwarded without a `model`: the provider used to answer an opaque
  `400` under an empty model name, and the log said nothing about the cause.
- Every failed upstream attempt now logs the provider's own sentence next to the
  status, on one line and cut at 160 characters. On 13 December 34,000
  rejections were logged as a bare `HTTP 400`, so the cause could not be found
  afterwards.
- An empty `tools: []` list is dropped before forwarding, with `tool_choice` and
  `parallel_tool_calls`, because NVIDIA NIM refuses it with "tools array cannot
  be empty; omit the field entirely". An empty list means what an absent field
  means; the client no longer gets a 400 for it.
- A `404` from the provider now reaches the configured fallback. On 13 December
  `moonshotai/kimi-k3.1-pro` answered `404 page not found` to 15,994 requests in
  one hour while `stepfun-ai/step-5-preview`, its `fallback_to` target, was
  healthy, and the failover log recorded a single swap. A 404 says the provider
  does not serve the model, not that the request is wrong, so the phase tags it
  `NotServed` and `forward` swaps once and tries again. Without a configured
  fallback the client still receives the 404, never a silent swap.
- `traffic.jsonl` no longer loses a sample under concurrency. `TrafficStore`
  wrote `serde_json::to_writer` and the newline as two separate calls after
  releasing the lock, and two concurrent requests could interleave them: line
  1013 of the live file is a corrupt record, dropped on the next restart. The
  line is now built in memory and written with one `write_all`, inside a lock
  that also covers the rotation.
- Client disconnects no longer lower a model's reliability in route ordering.
  `nvidia/nemotron-3.5-super-vl-120b-a12b` had 0 HTTP errors and 66 dropped
  clients, and was demoted to 0.68 reliability. A client closing its connection
  says nothing about the model, so `ClientDisconnected` leaves both terms of the
  ratio, and a model left without usable samples counts as unmeasured.
- The 90 s probe deadline no longer cuts a model that already answered. Every
  first catch-all attempt of a known model was limited to 90 s while its profile
  allowed 180 s (kimi: `no first byte in 180s` 20 times, glm at 90 s 33 times).
  A model with a clean recent record now uses its profile timeout; one failure
  puts the short deadline back.
- The Daily bench cell and `GET /ops/bench`, like the Team Bench tab, list only
  the models OpenVidia serves. The shared teamswarm cache also holds models from
  other providers, and their scores appeared as if OpenVidia had benchmarked
  them. Each row also shows a short date and a `stale` badge after 24 hours.
- Tool schemas sent to providers that validate JSON Schema: upper-case types
  become lower-case and string limits become numbers.
- Models advertised to Antigravity carry a context window above the app's
  summarisation floor, so the agent no longer stops before calling the model.
- Every rejection line and traffic row names the client (`opencode`, `codex`,
  `claude`, `antigravity`, or the raw user agent), so a fault can be traced to
  the program that caused it.

## [3.0.2] - 2026-12-12

### Added
- Model logos: `GET /api/logos` and `GET /logos/<file>` serve the bundled model
  family logos, the dashboard draws them for every served model with the
  official name, the live ID, the Build date and the use cases, and the Team
  board sidecar draws the same pictures in its Providers tab.
- Antigravity list scope: `GET`/`POST /api/cloudcode-scope` plus a dashboard
  checkbox **Antigravity list: favorites only**. The choice is saved in
  `cloudcode_scope.json` and limits the Antigravity model list to the favorites
  it already had.
- A Windows package: `packaging/windows/` ships `install.ps1` (user install, no
  administrator rights), `README-WINDOWS.md`, `package.sh`, and the release
  attaches `openvidia-rs-3.0.2-x86_64-pc-windows-gnu.zip` with its checksum next
  to the Linux tarball.

### Fixed
- The Team board reads the logo catalog from the proxy instead of bundling its
  own copy, so a new family logo reaches the board without a plugin update.
- Two unused-variable warnings in the Windows-only branches (`exec_child` argv,
  `atomic_write` mode) so `x86_64-pc-windows-gnu` builds clean.

## [3.0.1] - 2026-12-09

### Added
- `OPENVIDIA_MAX_IN_FLIGHT` sets an optional cap on concurrent forwarded
  requests (off by default). When full the proxy answers `429` with
  `Retry-After: 5`; the slot is released when the reply ends or the client
  disconnects.
- `OPENVIDIA_LIVE_CATALOG_INTERVAL_HOURS` and
  `OPENVIDIA_LIVE_CATALOG_MAX_MODELS` tune the opt-in live-catalog cycle. A
  fully cooling or throttled key pool skips the cycle and logs it.
- One process per configuration directory is enforced by an exclusive
  `proxy.lock`; a second `foreground` exits with a clear error.

## [3.0.0] - 2026-12-09

The first Rust-only release. It replaces the Python `2.x` line, which remains
installable as the documented rollback for one release.

### Changed
- Dashboard metrics are measured instead of placeholder values: `/api/status` reports endpoint breaker health, `/api/stats` reports real rotations and the active key, and `/api/keys/stats` names the last served model per key.
- `main` is now Rust only. The Python package, its tests, packaging, CI jobs and release path were removed; the last Python tree is archived on branch `python` and tag `python-final` (`e36ec6d`). The dashboard bundle and catalog fixtures now live under `rust/crates/ov-app`.
- Fallback never moves a request to a weaker model. Models have a quality class (`small` < `fast` < `strong` < `frontier`, overridable with `model_classes`); the automatic target must be of the same class or higher, or come from an ordered per-model `fallback_to` list (default `moonshotai/kimi-k3.1-pro` -> `z-ai/glm-5.3-flash`). With no allowed target the proxy answers `503` with `Retry-After` and a clear message, on circuit-open, queue-deadline and failed rotation, for chat completions, Responses and Messages.
- A gateway `503` no longer puts the key on cooldown, and a queue deadline (`queue max_wait_ms limit reached`) no longer counts against the model circuit. Equally loaded keys are ranked by their record on the requested model, and summaries wait after an upstream timeout (changes made on 4 December and first committed here).
- `X-OpenVidia-Strict-Model: 1` is now honoured on every fallback path, including the Responses circuit check.

### Added
- Visible failover: `X-OpenVidia-Served-Model` and `X-OpenVidia-Failover: <from> -> <to>; motivo=<queue|circuit|rotation>` headers, the real model in the `model` field of Responses events, one line per swap in `failover.jsonl`, and a 24-hour failover count per model in the dashboard.

## [2.3.0] - 2026-11-20

### Fixed
- Prevent upstream hangs during tool loops on `mistralai/mistral-large-4-1t-a52b` by automatically omitting conflicting `tool_choice` on tool-result turns.
- Prevent agent socket drops during long Time-To-First-Token reasoning phases (e.g. `moonshotai/kimi-k3.1-pro`) via periodic SSE `: keepalive\n\n` comments and extended read timeouts.
- Treat HTTP 529 (*Service temporarily overloaded*) as transient cluster saturation: retry with brief backoff without penalizing keys with 30s cooldowns or opening circuit breakers.
- Eliminate HTTP 503 agent interruptions through multi-tier fallback: automatically route around circuit-open or failing models to user Starred presets or verified healthy models (e.g. `nvidia/nemotron-3-ultra-550b-a55b`).
- Prevent dashboard availability checks from crashing on null/reasoning-only responses; use the configured proxy path and a bounded deadline.
- Keep metadata probes from clearing inference cooldowns, including failures arriving during a probe.
- Reject malformed validation responses and prevent fallback models from receiving another model’s validation evidence.
- Preserve log occurrence times when replaying activity history, and distinguish metadata reachability from inference availability.
- Bound background compaction jobs, cancel owned jobs on shutdown, and consume late Python 3.14 task failures.
- Toggle dashboard visibility from the tray icon, add an explicit Hide action, and restore minimized windows correctly.
- Keep the catalog and healthy models reachable after a model-specific 504; retry configured endpoints when all are temporarily blacklisted.
- Authenticate dashboard setting changes and report rejected writes without false success.
- Replace hardcoded model recommendations with observed responses from the live catalog; expose stale selections and refresh failures.
- Reuse the managed proxy from the desktop and keep it running when the dashboard closes.
- Restart the serving process after bounded draining without racing the supervisor.
- Preserve incremental SSE and tool messages during explicitly configured Chat Completions provider failover.
- Bound gateway retry attempts and honor upstream Retry-After in adaptive rate limiting.
- Write configuration on platforms without Unix fchmod.

### Added
- Dynamic Model Profiles (`model_profiles.py`) with hierarchical matching for NVIDIA model families (`mistralai/*`, `moonshotai/*`, `minimaxai/*`, `nvidia/*`), per-model timeouts, and automatic payload normalization.
- Opt-in streaming/tool-result model validator with sanitized identity evidence, plus dated API and real OpenCode integration reports.
- Default Tested tools filter with expiring local streaming/tool evidence, authenticated Check tools action, and separately attested OpenCode badges.
- Recent model picker using official Build modification dates and exact inference API intersections; preserve the complete catalog under All.
- Headless base installation and optional desktop dependencies.
- Verified isolated release installation, atomic activation, rollback, and opt-in daily update checks.
- Independent health/readiness routes, isolated real-process lifecycle tests, and a resumeless duration-audited soak monitor.
- Daily live model tuning checks, dashboard behavior tests, Python 3.12/3.14 CI, and an explicit portable compatibility workflow.

## [2.2.0] - 2026-10-24

### Fixed
- **Desktop window on Linux desktops other than KDE** (Hyprland/Omarchy,
  GNOME, Sway): pywebview picked GTK while the tray is Qt, so no tray
  appeared, closing the window hid it for good, and on Omarchy GTK died with
  `Error 71 (Protocol error) dispatching to Wayland display`. The window now
  runs on the Qt backend on Linux
- **Arch package**: `python-uvicorn` does not exist on Arch (`uvicorn`), so
  pacman could not resolve the package; `python-h2` and `python-qtpy` added,
  `webkit2gtk` (AUR-only) and `gobject-introspection` dropped
- Deploy workflow pointed at `~/apps/openvidia`, which does not exist on the
  hub; it now updates `~/.local/share/openvidia`
- The Shellcheck CI job named a script that no longer exists and passed only
  because shellcheck was missing on the runner
- **Compaction summaries on a retired model.** `summary_model` defaulted to
  `meta/llama-3.1-8b-instruct`, which NVIDIA no longer serves: every
  compaction spent its attempts on 404s and fell back to trimming. The
  default is now empty (the user's selected model), a 404 stops key rotation
  at once, and a summary model that 404s is retried once on the user's model
- HTTP/2 to the upstream can be turned off with `OPENVIDIA_HTTP2=0` (#10)

### Added
- Upstream health badge, per-model health status and auto-refreshing model
  catalog in the dashboard
- `Model catalog` workflow: weekly, fails when a model id the code ships is
  no longer in `GET /v1/models`
- Issue forms for bugs, model presets and feature requests
- Release workflow publishes the wheel and sdist to PyPI through Trusted
  Publishing (`pipx install openvidia`)

### Changed
- Linux installs no longer pull PyGObject and pycairo (unused with Qt;
  PyGObject builds from source and broke pip installs without headers)
- The repository is English-only: remaining Italian comments, docs and two
  prompt strings sent to models translated
- CI runs on the `soliso-autcir-openvidia` runner; release actions are
  pinned to commit SHAs and the OIDC token that can publish to PyPI exists
  only in the PyPI job
- Per-model presets follow the October 2026 catalog: `deepseek-v4-pro` and
  `glm-5.2` (retired) removed, `deepseek-ai/deepseek-v4.1-flash` added with
  the sampling values from its model card
- Dashboard "Popular" filter lists the current free-tier chat models
- Repository URLs point to `autcir/openvidia`

## [2.1.0] - 2026-08-01

### Added
- **Thinking toggle** — `auto` / `on` / `off` next to the active model. A
  hybrid reasoning model emits nothing while it thinks, which is the
  difference between a 2s and a 160s first token. Per-model, stored
  server-side so every CLI picks it up. The flag's *name* lives in
  `model_options.json`, not in code: a future model that wants
  `reasoning_effort` instead needs a config edit, not a release
- **Context windows are learned, not configured** — the proxy asks the
  provider once, caches the answer in `model_limits.json`, and also harvests
  it from any real overflow error. A model added by the provider tomorrow
  runs at full context with no configuration
- **Per-model health from live traffic** (`/api/model-health`) — success
  rate, median time to first token, gateway timeouts and 429s, measured from
  requests that were happening anyway. When a model degrades the Activity log
  names the cause and says it is the provider struggling, not your keys
- `model_budgets` guidance in the README: NVIDIA NIM does not advertise a
  context window, but an oversized request answers with the exact number
- `inline_deadline` — an upper bound on how long a client waits for
  compaction, independent of upstream latency
- `summary_model` — summarization runs on a separate, fast model so it never
  competes for keys with the stream the agent is saturating
- `compact_ratio` — compact below the trigger instead of onto it
- Regression tests for the rolling cache, the latency budget, and concurrent
  compaction of the same conversation (81 tests total)
- Declared dev dependencies, so a fresh clone runs `uv run pytest` directly
- Unit tests for proxy rotation, cooldown management, and compaction
- GitHub issue templates for bugs, features, enhancements, and questions
- CONTRIBUTING.md guide for new contributors
- SECURITY.md with vulnerability disclosure process
- Error logging improvements for better debugging
- **Graph Engine** — `openvidia.graph_engine`: a `Hub` with mailboxes, `run_agent`
  with `max_iterations` / `budget_tokens` / `timeout_s` caps, spawn-and-kill
  subagent tools with a depth bound, and `generate_and_verify` generator-verifier
  loops with explicit rubrics (`APPROVED` / `REJECTED`). 10 regression tests in
  `tests/test_graph_engine.py`
- **Per-key × per-model scoring** — `KeyModelHealth` learns a composite score
  (success rate + median time to first token) from live traffic; candidate
  selection now prefers the best key for the requested model
- **Adaptive RPM ceiling** — each key's sliding window learns the real ceiling
  from `Retry-After` headers on 429s and never spends the full 28 RPM budget
  against a tighter upstream limit
- **Multi-endpoint NVIDIA routing** — extra upstream endpoints via
  `endpoints.json` or `OPENVIDIA_UPSTREAM_ENDPOINTS`; 60s blacklist on ≥500
  errors, automatic recovery on success
- **Multi-node sync via Redis (opt-in)** — cooldowns, invalid keys, pool
  throttling and model circuit breakers shared across instances over pub/sub
  (`redis_config.json` / `OPENVIDIA_REDIS_URL`, extra `openvidia[redis]`)
- **Embedding cache** — in-memory cache for `/v1/embeddings` (TTL 300s, SHA-256
  keyed by model + input); hit/miss counters on `/ops/health`
- **Free-tier provider fallback** — when every NVIDIA key is exhausted, the
  catch-all fails over to OpenAI-compatible providers declared in
  `providers.json` (unresolved keys skip the provider silently)
- **Ops endpoints** — `/ops/keys` and `/ops/health`, protected by the
  control-plane token, exposing pool, models, endpoints, embedding cache and
  Redis state
- Jcode as a first-class CLI target (`openvidia setup` configures it)
- **Smart key rotation** — rotation ordered by in-flight cost, per-key RPM and
  consecutive failures, so concurrent traffic spreads across the pool instead
  of piling onto key[0]
- **Network-error circuit breaker** — three consecutive network errors stop
  rotation (503) instead of burning every key; 504 timeouts cool the key for
  30s without consuming the attempt budget

### Changed
- Compaction serves a cached summary plus every later message verbatim while
  it fits the budget, so the steady state costs zero upstream calls
- The verbatim tail is sized to fill the budget; `keep_recent` is now only a
  floor for the trim fallback
- A summarize slower than the deadline continues detached and lands in the
  cache for the next turn instead of blocking the request
- Concurrent requests on one conversation share a single summarize
- Version bumped from 2.0.0 to 1.0.0 (first stable release)
- Test suite uses pytest with async support
- Key selection is model-aware: candidates are ordered by a per-key × per-model
  score learned from live traffic (see Added)
- The test suite ships 297 regression tests (proxy, shims, compaction, graph
  engine, delivery features)

### Removed
- **The pinned default model.** `DEFAULT_MODEL = "deepseek-ai/deepseek-v4-pro"`
  was the last hardcoded model name in the codebase — a liability the day the
  provider retires it, and a silent override of what you selected. The model
  is now resolved live: active selection → first starred preset → an error
  saying none is selected
- **Preset-based model fallback.** A request for a model that failed on every
  key was silently retried on the next starred model, so output could come
  from a model you did not choose without the response saying so. The selected
  model is now the only model a request runs on; when it fails you get a 503
  naming it. ★ Starred presets remain a quick-switch shortlist.

### Fixed
- **Closing the desktop window killed the proxy.** The window's `closed` event
  stopped the proxy even with a tray icon present, so every dashboard control
  went dead at once — Start, Stop and the model switch all POST to an API that
  was no longer answering. With a tray, the window is a view onto a background
  service: closing it hides the view
- **The Codex and Claude Code paths never joined the key load balancer.** Only
  the catch-all claimed a key before sending, so concurrent requests through
  the shims scored the whole pool at zero, tie-broke on index, and piled onto
  key[0] — a 26-key pool with 713 RPM of headroom producing 429s while 25 keys
  idled
- **502/503/504 no longer cool a key down.** A gateway timeout is the provider
  giving up on a slow model; every key hits the same wall, and charging it to
  the key that carried the request empties the pool one timeout at a time
- **The installer reported failure on a successful install.** It slept 3
  seconds and probed once, while startup pre-warms every key and takes tens of
  seconds. It now polls until healthy, gives up if the launcher dies, and
  exits non-zero with the command to see the error. It also no longer `pkill`s
  by pattern — the app frees its own port
- **A slow model took the whole key pool down with it.** The 30s upstream read
  timeout is the wait for the *first byte*, and a reasoning model emits nothing
  while it thinks (measured: `z-ai/glm-5.2` at 117-162s to first token, at any
  prompt size, while `deepseek-v4-flash` answered in 2.1s on the same keys in
  the same minute). Every request to such a model timed out on every key, and
  each timeout put a healthy key on cooldown. Timeouts now default to 240s,
  live in `timeouts.json`, and a read timeout no longer blames the key
- SSE keepalive comments during the wait, so a thinking model is
  distinguishable from a dead connection
- **Compaction re-summarized the whole history every turn.** The rolling cache
  could never hit: the conversation key included the message count (new key
  each turn) and the stored fingerprint was compared against a longer prefix
  than it covered. Summaries blew the timeout and every request silently fell
  back to trimming
- **Restarts failed silently.** `SIGTERM` alone does not stop uvicorn while a
  client holds an SSE stream open; the launcher waited 3s and started anyway,
  leaving the previous build answering every request on the port. It now
  escalates to `SIGKILL`, verifies the port is free, and refuses to start
  otherwise
- The desktop launcher waits for the proxy to answer instead of `sleep(3)`,
  and reports the exit code when the server dies during startup
- Tray "Quit" now actually stops a proxy with active streams
- `_trim()` is O(n) instead of O(n²) on its safety loops
- `.gitignore` was wrapped in Markdown fences; build artifacts (`dist/`,
  `*.egg-info/`) are no longer tracked
- Cooldown key handling in candidate selection
- Token estimation edge cases in compaction

---

## [1.0.0] - 2025-01-XX

### Added
- **Multi-key proxy** with intelligent rotation across NVIDIA NIM API keys
- **Adaptive rate limiting** with per-key RPM tracking (28 RPM safe limit)
- **Automatic cooldown management** based on HTTP status codes:
  - 401/403: 1 hour (invalid keys)
  - 429: 3 minutes with jittered backoff (rate-limited)
  - 400/404: 2 minutes (bad requests)
  - 5xx: 30 seconds (server errors)
- **Auto-compaction** for conversation history to prevent context overflow
- **Health check system** with background probing of cooldown-expired keys
- **Weighted load balancing** - prefers least-loaded keys (in-flight + RPM)
- **Desktop dashboard** with real-time stats and key management
- **Web UI** accessible at `http://localhost:3940`
- **OpenAI-compatible API** shim for seamless integration with:
  - VS Code Copilot / Codex
  - Claude Code (via Anthropic Messages shim)
  - Any OpenAI SDK client
- **Cross-platform installation** script for Linux, macOS, and Windows
- **PyPI package** - installable via `pip install openvidia`
- **Configuration management** with JSON-based settings
- **SSE logging** for real-time dashboard updates
- **Key persistence** with atomic writes

### Changed
- httpx timeout configuration for bounded rotation attempts (max 5 attempts)
- Pool saturation detection (<20% live keys skips rotation)
- Adaptive RPM ceiling halving on 429 responses
- Graceful RPM rehabilitation (+4 RPM per successful window)

### Technical Details
- **Python 3.12+** required
- **FastAPI** for async HTTP server
- **httpx with HTTP/2** for connection reuse
- **Threading + asyncio locks** for thread-safe state management
- **Sliding window** RPM tracking (60-second window)
- **SHA-256 fingerprints** for conversation cache identity

### Architecture
```
openvidia/
├── proxy_app.py      # Main proxy logic, catch-all route, streaming
├── proxy_state.py    # Thread-safe shared state, cooldowns, RPM tracking
├── compaction.py     # Auto-summarization for long conversations
├── config.py         # Configuration management
├── key_factory.py    # Key validation and management
├── account_manager.py # Account/key provisioning helpers
├── server_manager.py # Server lifecycle management
├── webui.py          # Dashboard Web UI
├── responses_shim.py # OpenAI Responses API → chat/completions
└── anthropic_shim.py # Anthropic Messages API compatibility
```

---

## [0.x.x] - Pre-release

Initial development versions with core proxy functionality.

# OpenVidia — multi-provider, multi-key proxy

## Scope and architecture

OpenVidia runs a local OpenAI-compatible endpoint for NVIDIA NIM, OpenRouter,
TokenRouter and Experiential models, with optional provider failover and a
browser dashboard. It does not provide offline inference or guarantee
uninterrupted provider availability.

```text
Client -> localhost:1919/v1 -> proxy -> NVIDIA NIM      (legacy ids, on-nim/)
                                     |-> OpenRouter    (on-opr/)
                                     |-> TokenRouter   (on-tkr/)
                                     `-> Experiential  (on-exp/)
                            |-- chat/completions: OpenCode and OpenAI-compatible clients
                            |-- responses: Codex adapter
                            |-- messages: Claude Code adapter
                            `-- models: merged provider catalogs plus official Build metadata
```

| Crate | Responsibility |
|---|---|
| `ov-app` | HTTP server, dashboard, CLI, adapters and application state |
| `ov-harness` | Native Rune desktop client, native TeamSwarm round/vote/guard/bacheca CLI (`teamswarm`), Rust runtime and harness API; embeds the OpenVidia bridge |
| `ov-config-core` | Config paths, key store, control token, atomic writes |
| `ov-http` | Upstream client, endpoint breaker, relay and provider fallback |
| `ov-rotation` | Key rotation, failure taxonomy and RPM ladders |
| `ov-protocol` | SSE, compaction, Responses and Messages translation |
| `ov-probe` | Validation probes and live catalog cycle |

`main` has no Python runtime and no PyO3. The last Python tree is archived on
the `python` branch and the `python-final` tag. The workspace and released
binary are Rust only.

Rotation is shared by the chat route and protocol adapters. It separates
request errors, key failures, shared-account throttling and worker exhaustion.
Gateway failures spend the bounded attempt budget; worker exhaustion has its
own retry bound. Keep timeout and rotation constants in their shared modules.
Never replay tool calls after output has reached a client. Model availability,
tool support and provider compatibility require evidence; catalog presence
alone proves none of them.

Providers live in `ov-app/src/providers.rs` (prefix parser, endpoint resolution,
failover map, catalog normalization and free-model filter) and `ov-app/src/provider_registry.rs`
(per-provider `NativePool`, `EndpointBreaker`, catalog cache). Prefix parsing
rewrites only the upstream `model` field. Explicit prefixed requests never swap
to a different model; cross-provider failover follows only
`provider-failover.json` and is blocked by `X-OpenVidia-Strict-Model: 1`.
Failover and provider identity are visible in response headers and logs. See
[docs/rust/MULTIPROVIDER.md](docs/rust/MULTIPROVIDER.md).

## Installation and lifecycle

```bash
./install.sh                      # build and install the Rust binary for this user
./install.sh --service            # also enable and restart the user service
openvidia-rs setup                # persistent OpenCode and Jcode configuration
openvidia-rs                      # open the dashboard, start the proxy if needed
openvidia-rs foreground           # own the proxy in this terminal/service
openvidia-rs run codex            # process-local client environment; no config edits
```

The release tarball is built by `packaging/rust/package.sh`. `openvidia-rs` has
no native window or tray; `openvidia-harness` is the native Rune desktop client
and headless runtime (`--snap` renders it headlessly). Starting the application
must not rewrite client configuration or terminate an existing listener. The
launcher only opens the dashboard; restart is requested through the
authenticated process owner.

## Development

Use English for code, comments, documentation, commits and PRs.

```bash
cd rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
node --test crates/ov-app/web/dashboard.test.cjs
```

The test count changes with the suite; do not freeze it in contributor
instructions. Tests must isolate user configuration and use mocked transports
for upstream requests. Treat live API checks and long operational probes as
separate validation with explicit limits and reports.

The static site under `site/` is a single route with `output: 'export'`,
published by the Pages workflow on every push to `main` that touches it: the
export is pushed to the `pages` branch, which GitHub Pages serves. Build it
with `cd site && npm run build`; its checks run in a real browser and are
described in `site/README.md`.

The dashboard defaults to **Tested tools**: local evidence of successful
streaming, forced tool calls and tool-result round trips, expiring after six
hours. Current model failures exclude entries; historical failure ratios do not
prevent recovery. **Check tools** runs an authenticated, bounded protocol probe;
the availability button is a separate check. The OpenCode badge requires actual
client evidence. **Recent** orders live API models by official Build update
dates; **All** retains the full API catalog. Do not hardcode changing model
rankings or invent API IDs from preview cards. Build dates and successful probes
are not quality benchmarks.

## Automation

Checks run on CircleCI (`.circleci/config.yml`). They cover Rust formatting, Clippy,
workspace tests and unused dependencies, a build with the oldest supported Rust, the
dashboard behavior tests, the team plugin tests, the Linux and Windows packages, the site build with its browser checks and
Shellcheck. CircleCI never starts a pipeline for an external-fork pull request;
maintainers must review code and use an isolated environment before running
untrusted changes. The site publish and the release workflows stay on GitHub, on
the self-hosted `soliso-autcir-openvidia` runner.

The release workflow is triggered by `v*` tags. It publishes the GitHub release
and attaches the Linux x86_64 tarball and the Windows x86_64 zip, each with its
SHA-256 and a build-provenance attestation. The changelog section for the tag
becomes the release body. Publishing to PyPI was part of the Python release line
and is not part of the Rust-only workflow.
Source checkouts, published releases and installed copies are separate and do
not update together.

## Local state

Keys and administrative tokens live under the platform configuration directory
(`~/.config/openvidia/` on Linux by default). Never commit them or include them
in reports. Important files include `keys.json` (NIM), `provider-keys.json` (OpenRouter,
TokenRouter, Experiential), `control_token`, `presets.json`, `active_model`,
`compaction.json`, `timeouts.json`, `model_limits.json`, `model_options.json`,
`model-validation.json`, optional `provider-endpoints.json`,
`provider-failover.json`, and the optional `build-catalog.json` metadata cache.
Never commit `keys.json` or `provider-keys.json`.

See [security policy](SECURITY.md) before changing access controls or exposing
any endpoint beyond loopback. Rollback to the archived Python tree is documented
in [docs/rust/ROLLBACK.md](docs/rust/ROLLBACK.md).

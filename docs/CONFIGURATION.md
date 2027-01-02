# Configuration

The configuration directory is `~/.config/openvidia/` on Linux and
`%APPDATA%\openvidia` on Windows. Existing Python installations use the same files
and schemas.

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

## Environment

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
| `OPENVIDIA_TEAM_DIR` | `~/.cache/openvidia/team` | Copies, logs and results of `openvidia-rs team`. |
| `OPENVIDIA_OPENCODE` | `opencode` | The OpenCode program that `openvidia-rs team` starts. |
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

One process per configuration directory is enforced by `proxy.lock`.

## Timeouts

`timeouts.json` overrides the client defaults for `connect`, `read`, `write`
and `pool`. A positive finite number replaces only its own key; an invalid or
malformed file leaves the defaults in place. The per-model read profile still
wins for the first and later attempts on its route.

# HTTP API

OpenVidia listens on `http://localhost:1919`. Set `OPENVIDIA_PORT` or pass `--port` to change the port.

## Model endpoints

| Method | Path | Description |
|--------|------|-------------|
| `*` | `/v1/{path}` | Forward to the prefixed provider, or NVIDIA NIM for legacy ids |
| `POST` | `/v1/responses` | OpenAI Responses adapter |
| `POST` | `/v1/messages` | Anthropic Messages adapter |
| `POST` | `/v1internal:{method}` | Antigravity Cloud Code adapter: our models answer, everything else goes to Google with the account token the app sent |
| `GET` | `/v1/models` | Merged NIM and prefixed free provider catalogs plus Build metadata |

## Health

| Method | Path | Description |
|--------|------|-------------|
| `GET` | `/health` | Health and key count |
| `GET` | `/ready` | Whether the proxy can serve requests |

## Dashboard API

| Method | Path | Description |
|--------|------|-------------|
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

## Operations

| Method | Path | Description |
|--------|------|-------------|
| `GET` | `/ops/health` | Pool, endpoints and recent logs |
| `GET` | `/ops/keys` | Per-key counters and cooldowns (`?provider=on-opr` selects a provider) |
| `GET` | `/ops/providers` | Per-provider pool, endpoint and catalog summary |
| `GET` | `/ops/traffic` | Per-model samples, reliability, TTFT p50/p95, total p50 and tokens/s |
| `GET` | `/ops/bench` | Daily quality bench merged with the live model list |

## Access

`/v1/*` has no authentication, so any local process that can reach the port can consume the configured quota. `/api/*` and `/ops/*` require the control token stored in `control_token` in the configuration directory. The proxy binds loopback only, and [SECURITY.md](../SECURITY.md) must be read before exposing it.

# How TeamSwarm works

The [README](../README.md) has the short version. This page covers routing, providers,
key rotation, thinking, fallback and compaction.

## Routing

A request that names a `provider/model` is never rewritten. The aliases
`openvidia`, `claude-*`, `gpt-*` and an empty model are classified locally from
their text: classification, extraction and short answers go to Nemotron Lightning
or Super VL, ordinary code to Inkling, and hard work to Step 5 with Kimi K3.1 as
the second choice. `x-openvidia-route` selects a route for one request and
`x-openvidia-agent` filters it by agent. Within a route, models with at least five
recent samples are ordered by reliability, then median TTFT; traffic reorders the
listed candidates but never adds a model outside the route. Details and the route
file format are in [SMART-ROUTING.md](rust/SMART-ROUTING.md).

## Providers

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

## Rotation and timeouts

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

## Thinking and effort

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

## Fallback

Fallback is off by default. Turn it on in the dashboard or with
`"fallback": "auto"` in `model_options.json`. A swap only happens for chat
requests when the requested model is queued, has an open circuit or fails every
key rotation. A model without a quality class is never swapped implicitly.

Swaps are announced in `X-OpenVidia-Served-Model` and
`X-OpenVidia-Failover` headers, in the reply's `model` field and in
`failover.jsonl`. `X-OpenVidia-Strict-Model: 1` disables swaps for one request.
When no allowed target exists the proxy answers `503`; it does not silently use
a weaker model.

## Compaction

When a history exceeds the estimated budget, TeamSwarm reuses a cached summary,
summarizes only the oldest new slice, or trims the history. The client waits at
most `inline_deadline` seconds. A summary that misses the deadline continues in
the background and is used on the next turn.

Configuration is optional in `~/.config/openvidia/compaction.json`. The most
important field is `model_budgets`, because NVIDIA does not advertise the
context window on `/v1/models`. The proxy can learn a real limit from an
overflow rejection and stores it in `model_limits.json`.

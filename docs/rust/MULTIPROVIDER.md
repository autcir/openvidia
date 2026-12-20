# Multi-provider expansion and v4.0.0 scope

Decisions agreed with the owner on 18 December 2026 during a grilling round.

## Product and repository

- OpenVidia stays one repository (`autcir/openvidia`) and one Rust binary (`openvidia-rs`).
- `teamswarm` and `opencode-ip-rotator-rs` are references or idea sources, not repositories merged
  into this product.
- Production code is Rust only. Bridges (OpenAI, Anthropic, Responses, CloudCode, CloudCode pass
  through) stay inside the binary; no Node or Python sidecar runs in production.
- TeamSwarm is the delivery fleet for this work, not an application dependency. Its visual ideas may
  be reimplemented in Rust, not embedded.
- Keep repository identity and GitHub stars. Do not create a new repository.

## Interface

- The embedded HTML dashboard remains the canonical interface and is reachable from any browser,
  including remote and headless machines. It is the bridge surface clients already use.
- Rune is deferred to a separate spike after v4.0.0, pinned to a `dev` revision, with headless PNG
  tests and a feature flag. It is not on the critical path for 26 December.

## Enterprise definition

- Enterprise means production quality for a single-operator or team local proxy: reliability,
  security, observability, stable contracts, verified Linux and Windows packages, and no secrets in
  logs. Multi-tenancy, login, RBAC and a database are out of scope; Kepler is the separate product
  for that.

## v4.0.0 scope (target 26 December 2026)

- Provider prefixes: `on-nim`, `on-opr`, `on-tkr`, `on-exp`, `on-zen`.
- Per-provider key pools, endpoint breakers, catalogs, health and RPM tracking.
- Merged `/v1/models` catalog with prefixed IDs for non-NIM providers and existing NIM IDs preserved
  as legacy aliases. `on-nim/<id>` is accepted as an explicit alias for a NIM model.
- Dashboard and `/ops/*` support per provider (keys, health, catalog counts, provider status).
- Historical NIM request behaviour, `providers.json` fallback, aliases and client bridges stay
  compatible.

## Failover law

- An explicit prefixed model selects the provider. The prefix is removed only from the upstream
  `model` field; the requested model is never rewritten to a different model silently.
- Cross-provider failover happens only through explicit configuration (`provider-failover.json`),
  never by guessing a cheaper or weaker model.
- `X-OpenVidia-Strict-Model: 1` disables every failover. Every failover is visible in response
  headers (`X-OpenVidia-Served-Model`, `X-OpenVidia-Failover`, `X-OpenVidia-Provider`) and in the
  logs.

## Implementation

- `rust/crates/ov-app/src/providers.rs`: provider ids and prefixes, `resolve`
  (unknown or missing prefix stays NIM), key environment names, endpoint
  resolution (`provider-endpoints.json`, then environment), explicit failover
  map (`provider-failover.json`) and catalog normalization into prefixed
  OpenAI-style rows with `provider`, `provider_prefix`, `upstream_id`, `free`,
  `slug` and `display_name`. Non-NIM catalogs keep free rows only by default
  (`retain_free`, `OPENVIDIA_INCLUDE_PAID=1` opts into paid rows; every published
  price must be zero, so per-request media prices count as paid).
- `rust/crates/ov-app/src/provider_registry.rs`: one `NativePool`, one
  `EndpointBreaker`, one base URL and one catalog cache per provider. The NIM
  runtime shares `AppState.pool` and `AppState.breaker` for compatibility.
- `rust/crates/ov-config-core/src/provider_keys.rs`: `provider-keys.json`
  loader and atomic 0600 writer, keyed by provider id (`openrouter`,
  `tokenrouter`, `experiential`).
- `rust/crates/ov-app/src/forward.rs`: `forward_explicit` handles every
  prefixed request in isolation: per-provider key rotation, no implicit model
  swap, explicit `provider-failover.json` chain, visible headers and failover
  log. Unprefixed requests keep the legacy NIM path unchanged.
- `rust/crates/ov-app/src/proxy.rs`: merged `/v1/models` (NIM legacy rows plus
  one cached prefixed catalog per configured provider, health and validation
  annotations, `providers` summary), `/ops/providers`, `/ops/keys?provider=`
  and all-provider readiness.
- `rust/crates/ov-app/src/webui.rs` and `web/`: `/api/providers`,
  `/api/provider-keys/add|remove`, combined `/api/model-health`, provider
  panel and provider model filter in the embedded dashboard.
- Tests: `rust/crates/ov-app/tests/multi_provider.rs`,
  `rust/crates/ov-app/tests/multi_provider_protocol.rs` and
  `rust/crates/ov-app/web/dashboard.test.cjs`.

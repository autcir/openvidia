# OpenVidia Rust port: glossary

The original's domain terms, their meaning, and the Rust name they must use.
Names may move between crates during the port; the meaning and the public
spelling must not.

| Term | Meaning | Python reference | Rust name |
| --- | --- | --- | --- |
| App case | One recorded input and expected output at the app edge | `tests/`, README examples | `rust/app-cases/` trycmd file or HTTP case |
| Replay | Run a build against the recorded app cases | n/a | `rust-anything app replay` |
| Gate | Per-unit proof: fmt, clippy, tests, cases, no stubs | n/a | `rust-anything gate <crate>` |
| Unit | One ported piece with its own cases and gate | one Python module or split | one crate or module in `rust/crates/` |
| Front door | The binary that owns the entry point and assembles the app | `__main__.py`, `proxy_app.create_app` | `ov-app` |
| Shadow | Python import that calls the Rust unit and reports mismatches | generated `*_shadow.py` | `shadow/` in a bridge crate |
| Key | One NVIDIA API key | `state.keys` | `Vec<String>` in `pool` / `state` |
| Key pool | The set of keys with their live state | `ProxyState` | `NativePool`, later `ov_state` |
| Key state | Validity, in-flight count, consecutive failures | `KeyState` | `KeyState` |
| Cooldown | Time a key is not selected after a failure or 429 | `cooldown_until` | `cooldown` |
| RPM ceiling | Per-key requests-per-minute cap, learned from 429s | `RpmTracker` | `Rpm` |
| In-flight | Requests currently using a key | `in_flight` | `in_flight` |
| Circuit | Per-model breaker that stops repeated failures | `ModelHealth` | `health`, `breaker` |
| Model health | Success/failure/latency evidence for a model | `ModelHealth` | `ModelHealth` |
| Rotation | Choosing the next eligible key or endpoint | `_rotation_phase` | `ov_rotation::engine` |
| Failover | Switching to another provider or model under policy | `failover.py` | `ov_failover` |
| Swap | A visible model change recorded for the client | `Failover` | `Swap` |
| Honest fallback | No silent weaker model; visible swap or 503 | `failover.py`, PR #20 | `ov_failover`, `ov_rotation` |
| Strict model | Header that forbids any model swap | `X-OpenVidia-Strict-Model` | same header |
| Provider fallback | Optional second upstream provider | `provider_fallback.py` | `ov_http::provider` |
| Upstream endpoint | NVIDIA-compatible base URL used by the router | `upstream_router.py` | `EndpointBreaker`, `Endpoints` |
| Route | A model choice by work type, level and duration | `instradamento.json` | `routing` |
| Route decision | Redacted explanation of the chosen route | not in Python | `X-OpenVidia-Route-Decision` |
| Compaction | Trim or summarize a long conversation before sending | `compaction.py` | `ov_protocol::compaction` |
| Probe | Bounded live check of a model: response, stream, tools, context, vision | `soak.py` | `ov_probe` |
| Validation | Persisted probe evidence with a TTL | `model_validation.py` | `ov_probe::validation` |
| Shim | Protocol translator between a client and chat/completions | `responses_shim.py`, `anthropic_shim.py` | `ov_protocol::responses`, `anthropic` |
| SSE relay | Byte-level stream forwarding with commit and keepalive rules | three Python relays | `ov_protocol::sse` |
| Control token | Secret that authenticates `/api/*` and `/ops/*` | `control_token` | `control_token` |
| Dashboard | The local web UI and its JSON routes | `webui.py` | `ov_app::webui` |
| CLI target | A client command and its environment overrides | `_DEFAULT_CLI_TARGETS` | `cli_targets` |
| Setup | Additive, backed-up edits to client configuration | `_setup_cmd` | `setup` |
| Run | Execute one client with process-local environment, writing nothing | `_run_cmd` | `run` |
| Fallback rate | Share of app cases still answered by Python | n/a | replaced by the coverage table in `MAP.md` |
| Coverage | Routes and commands served by Rust | n/a | `MAP.md`, app replay report |

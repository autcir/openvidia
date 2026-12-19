# Multi-provider live verification, 18 December 2026

Branch `lavoro/multiprovider` at `4.0.0`, debug binary built from the branch,
served on `127.0.0.1:1925` with a temporary configuration directory. Keys came
from the user vault into the private temporary config and were never printed.
No key value or prompt content is stored in this report.

## Live catalog and pools

`GET /v1/models` returned `200` in 2.4 s with 957 rows:

| Source | Rows in `data` | Catalog cache | Endpoints healthy |
|--------|----------------|---------------|-------------------|
| NVIDIA NIM (legacy rows, including `openvidia`) | 34 | upstream path | 1/1 |
| OpenRouter (`on-opr/`) | 418 | 418 models, error null | 1/1 |
| TokenRouter (`on-tkr/`) | 173 | 173 models, error null | 1/1 |
| Experiential (`on-exp/`) | 332 | 332 models, error null | 1/1 |

`GET /ops/providers` reported 40 keys total (30 NIM, 4 OpenRouter, 4
TokenRouter, 2 Experiential), all live, and `X-OpenVidia-Provider` values came
from the provider that served each request. A later catalog refresh returned
HTTP 429 from TokenRouter; the last good 173-model list stayed served and the
catalog error was reported honestly in `/api/providers`.

## Live chat and bridges

- `on-tkr/deepseek/deepseek-v4.1-flash-1214-free` non-stream chat: `200`,
  `X-OpenVidia-Provider: tokenrouter`, `X-OpenVidia-Served-Model` prefixed,
  content `OK`. The first TokenRouter key hit 429 and rotation moved to a
  working key.
- Same model with `stream: true`: `200`, SSE bytes include `OK` and `[DONE]`.
- Legacy `nvidia/nemotron-3.5-lightning-30b-a3b`: `200`, content `OK`.
- `on-nim/nvidia/nemotron-3.5-lightning-30b-a3b`: `200`, provider `nim`,
  served model prefixed, content `OK` (bare model sent upstream).
- `on-opr/nvidia/nemotron-3.5-super-vl:free`: `200` from OpenRouter after key
  rotation past a 429 on the first key.
- `on-exp/gpt-6-luna:free`: `429` with the provider daily free-limit message
  and no `X-OpenVidia-Failover` header. No silent fallback happened.
- `/v1/messages` and `/v1/responses` with the prefixed TokenRouter model:
  `200`, `X-OpenVidia-Provider: tokenrouter`, content `OK`.
- `/ops/keys?provider=on-tkr`: `200`, provider `tokenrouter`, 4 keys, no key
  values in the payload.

## Real browser check

Headless Chromium loaded the running dashboard with its control token:

- Provider panel showed 4 providers; status reported 4/4 with live keys and 40
  keys total.
- Models `All` showed 957 rows; the TokenRouter provider filter showed 173 rows,
  all `on-tkr/`.
- Adding a dummy key through the Providers panel moved Experiential from 2 to 3
  keys; removing it moved it back to 2.
- Mobile viewport 390 x 844: no horizontal overflow.
- Console errors: 0.

## Automated checks

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`
- `cargo test --workspace --locked --offline`: all suites green, including
  `multi_provider` (8 tests) and `multi_provider_protocol` (2 tests).
- `node --test crates/ov-app/web/dashboard.test.cjs`: 47 passed.
- `node --test plugins/team/sidecars/team_board/test/main.test.mjs
  plugins/team/sidecars/team_board/test/data.test.mjs`: 19 passed.
- `node scripts/check-versions.mjs`: `4.0.0` in Cargo.toml, site/package.json
  and the site page.

## Free-only catalog filter

After the owner asked to keep free models only, prefixed provider catalogs are
filtered to free rows by default (all published prices must be zero, or the id
must end in `:free`/`-free`). `OPENVIDIA_INCLUDE_PAID=1` keeps the full catalog.

Re-run on the same setup: `GET /v1/models` returned 56 rows in 2.3 s:
34 NIM (legacy ids plus `openvidia`), 12 OpenRouter, 4 TokenRouter and 6
Experiential. Every prefixed row had `free: true`; `/api/providers` reported
catalog counts 12, 4, 6 with no errors. OpenRouter's per-request priced models
(for example `lyria`) and all paid rows were excluded.

## Native harness (Rune + embedded bridge)

- `openvidia-harness validate --root <repo>`: 2 rounds, 4 orders, 0 invalid.
- `openvidia-harness --snap harness.png` rendered the Rune Board view headlessly
  (1 frame, 89 layout nodes, 1514 glyphs, 339 KB PNG) and
  `--scene providers` rendered the Providers view with the live bridge snapshot
  (4 providers, 55 free models).
- `openvidia-harness serve --root <repo> --proxy-port 1926 --api-port 1927`
  started the embedded multi-provider proxy and harness API in one process.
  `/health` reported 1 project, 2 rounds, 4 orders and a 4-provider bridge;
  `/api/state` returned 401 without the token and 200 with it; the embedded
  `/v1/models` returned 56 rows (34 NIM, 12 OpenRouter, 4 TokenRouter,
  6 Experiential), all prefixed rows free.
- Through the harness API: planned `giro-1/model-id-colon` with an automatically
  selected free model, started `sh -c 'echo harness-worker-ok'`, observed
  `status=done`, `exit_code=0`, and the log marker in `/api/workers/{id}/log`.

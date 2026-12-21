# Antigravity desktop with OpenVidia and Claude

`openvidia-rs run antigravity` starts the desktop app with `CLOUD_CODE_URL` pointing at the local proxy.
Everything the app needs that is not a model comes from Google as usual (login, plan, plugins, marketplace).
Generation never goes to Google: it is answered by our models.

| Model asked by the app | Answered by |
| --- | --- |
| `claude-*` | Anthropic, with the key in the file `anthropic_key` in the OpenVidia config dir (first line, mode 600; never logged) |
| `openvidia` | the model named in `cloudcode_model` (or the app's active model), any provider |
| `on-nim/…`, `on-opr/…`, `on-tkr/…`, `on-exp/…`, `on-zen/…` | the matching provider pool (NVIDIA NIM, OpenRouter, TokenRouter, Experiential, OpenCode Zen) |
| any other `provider/model` | the NVIDIA rotation (all keys) |
| any Google model (sub-agents such as the browser) | `OPENVIDIA_CLOUDCODE_FALLBACK`, default `openvidia` (a provider-prefixed model is accepted) |

Every provider's free models appear in the app's model picker through the merged
`/v1/models` catalog, so the `on-…/` ids can be chosen directly inside Antigravity.

The picker's sections are the provider names (NVIDIA NIM, OpenRouter, TokenRouter,
Experiential, OpenCode Zen, Anthropic, OpenVidia). A model that reads `reasoning_effort`
becomes one row per level: selecting `high` sends the model id without the suffix plus
`reasoning.effort` (OpenRouter) or `reasoning_effort` (NIM, Experiential, TokenRouter,
Zen). The levels come from the live catalog: `supported_reasoning_efforts`,
`reasoning.supported_efforts`, `supports_thinking`, `supported_parameters`.

## Options (environment of the proxy)

- `OPENVIDIA_CLOUDCODE_FALLBACK=claude-haiku-5-5` makes Claude answer the Google-named sub-agent calls.
- `OPENVIDIA_CLOUDCODE_GOOGLE_MODELS=1` sends Google model names to Google again; on a 429 ours answer.
- `OPENVIDIA_CLOUDCODE_UPSTREAM` changes the Google endpoint (tests use a fake server).
- `OPENVIDIA_CLOUDCODE_DUMP=<dir>` saves request bodies and error messages for diagnosis. Headers and tokens are never written.

The alias `openvidia` inside Antigravity uses the model named in the file `cloudcode_model` of the config dir
(one `provider/model` id), otherwise the app's active model.

## What the proxy fixes for the app

- Tool schemas: upper-case types become JSON Schema, string limits (`"maxItems": "12"`) become numbers (Anthropic rejects both).
- Advertised context window is at least 131k: below 90k the app computes a zero summarisation budget and stops.
- Without a Google login the proxy answers plan, tier and model list itself.

## Known limits

- The browser sub-agent needs a model with vision; the default NVIDIA model may not have it.
- Kimi k2.x are retired by NVIDIA (410); use `moonshotai/kimi-k3.1-pro`.

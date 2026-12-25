---
name: openvidia-usage
description: >-
  Teaches a coding agent to work through a local OpenVidia proxy: the OpenAI-compatible
  endpoint, the live model list, which model to pick for code, review, long reasoning and
  drafts, how to spread parallel workers over providers, and what to do on a 429 or a
  quota end.
  Use when a task must run on OpenVidia models, when the client is OpenCode, Codex, Claude
  Code or Antigravity pointed at 127.0.0.1:1919, when a request returns 429 or 503, or when
  you must choose between the models the proxy lists.
license: MIT
metadata:
  author: autcir
  tags: [openvidia, nvidia-nim, openai-compatible, proxy, model-choice, rate-limits]
---

# Work through OpenVidia

OpenVidia is a local proxy in front of NVIDIA NIM. It pools several free-tier keys,
rotates them, tracks cooldowns and RPM, applies per-model timeouts and serves one
OpenAI-compatible endpoint. It runs loopback only.

## 1. Endpoint

```text
base URL   http://127.0.0.1:1919/v1     OpenAI-compatible
chat       POST /v1/chat/completions
responses  POST /v1/responses           for Codex-style clients
messages   POST /v1/messages            for Anthropic-style clients
models     GET  /v1/models
health     GET  /health                 outside /v1: http://127.0.0.1:1919/health
```

`/v1/*` needs no key: the value of the API key is ignored, OpenVidia reads the real
NVIDIA keys from its own configuration directory. Never put a key in a prompt, a file,
a commit or a client config. `/api/*` and `/ops/*` are dashboard routes and require the
control token; leave them alone unless the task is about the dashboard.

## 2. Is it up

```bash
curl -s http://127.0.0.1:1919/health
# {"service":"openvidia","status":"ok","keys":<n>,"port":1919}
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:1919/ready
# 200 ready, 503 not ready
```

`keys` is the pool size. Zero keys means nothing can be served. `/ready` answers 200 only
when the proxy is running, at least one key is live and the pool is not throttled.

## 3. What it serves now

```bash
curl -s http://127.0.0.1:1919/v1/models | jq -r '.data[].id'
```

The reply is an OpenAI-style list: `data` and a `models` copy (some clients read that
name), plus a `catalog` object. Each entry has `id`, `slug` and `display_name`, and may
carry `validation`, `health` and `failovers_24h`. The first entry is the alias
`openvidia`: selecting it follows whatever model the dashboard has active. A model that
is listed is a model the proxy will try; it is not a promise that this key can serve it
today. A `404` or a timeout on one model means pick another, not that the proxy is
broken.

## 4. Pick by job, not by name

Model ids change. Read `/v1/models` every time and choose by class of job.

| Job | What matters | Ask for |
|---|---|---|
| Code with a check command | passes the check, follows the file perimeter | a coder model with a large context |
| Cold review | does not agree by default, cites file and line | a different provider than the author |
| Long reasoning, plans, sums | step quality, patience | the strongest reasoning model alive |
| Drafts, summaries, translations | speed and cost | a small fast model |

The read timeout is per provider family: `moonshotai/*` and any id containing `kimi` or
`moonshot` get 180 s, `nvidia/nemotron-3-ultra-550b-a55b` 170 s, `z-ai/*` 120 s, `mistralai/*`
90 s, the rest of `nvidia/*` and any `nemotron` 45 s, everything else 60 s. A long reasoning pass on a 45 s profile is cut
mid-answer: put that work on a long-timeout model.

## 5. Parallel workers

Rotation happens per key and per model, so two workers on the same provider and model
share one rate limit. Give each parallel worker a different provider. The proxy can also
enforce a global cap (`OPENVIDIA_MAX_IN_FLIGHT`, off by default): when it is reached the
answer is `429` with `Retry-After: 5`, not a silent queue.

## 6. Antigravity

```bash
openvidia-rs run antigravity
```

The app starts with `CLOUD_CODE_URL` pointing at the proxy, so generations are answered by
OpenVidia models. Sign-in, plan and plugins still come from Google. Use a secondary Google
account, as OpenVidia's own launch note says.

## 7. A 429, a 503, a quota end

| Answer | Meaning | What to do |
|---|---|---|
| `429`, no `Retry-After` | every key was rate limited for this model; rotation already lowered their RPM | wait, or move the work to another model |
| `429`, `Retry-After: 15` | the limit is on the whole NVIDIA account, so rotating keys cannot help | wait, and spread workers over other models |
| `429`, `Retry-After: 5` | the global in-flight cap is full | finish or shorten the other requests, then retry once |
| `503`, `Retry-After: 15` | NVIDIA queued the model past the deadline | switch model, do not spin |
| `503`, other | the model circuit is open, or every key failed on it | switch model or provider, then report |

Fallback is off by default and only ever swaps chat requests between models that carry a
quality class. A swap is announced in `X-OpenVidia-Served-Model` and `X-OpenVidia-Failover`;
`X-OpenVidia-Strict-Model: 1` forbids swaps for one request. When no allowed target exists
the proxy answers `503` and refuses to use a weaker model silently.

Never retry the same model in a loop. A quota end is not a transient error: pick the next
model, and when the list is exhausted say so instead of hiding it.

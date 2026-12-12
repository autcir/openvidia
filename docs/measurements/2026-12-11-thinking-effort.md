# Thinking and effort: per-model probe, 2026-12-11

Service on `127.0.0.1:1919`, explicit `provider/model` ids so routing was not
involved. One request per cell, prompt `Rispondi solo con il risultato: 17*3`,
`max_tokens: 48`, non-streaming. These numbers are a shape check, not a
benchmark: they show whether a parameter is accepted and whether output length
moves, with the load of the moment.

| Model | no payload | thinking off | effort low | effort none |
|---|---|---|---|---|
| nvidia/nemotron-3.5-lightning-30b-a3b | 200, 0.29 s, 3 tok | 200, 0.28 s, 3 | 200, 0.47 s, 3 | 200, 0.34 s, 3 |
| nvidia/nemotron-3.5-super-vl-120b-a12b | 200, 0.47 s, 3 | 200, 0.48 s, 3 | 200, 0.48 s, 3 | 200, 0.48 s, 3 |
| nvidia/nemotron-3-ultra-550b-a55b | 200, 0.60 s, 3 | 200, 0.71 s, 3 | 200, 2.44 s, 3 | 200, 0.60 s, 3 |
| thinkingmachines/inkling-2-small | 200, 1.19 s, 11 | 200, 0.76 s, 11 | 200, 1.30 s, 42 | 200, 5.88 s, 5 |
| minimaxai/minimax-m3.1-flash | 200, 0.60 s, 2 | 200, 1.41 s, 2 | 200, 1.38 s, 18 | 200, 0.85 s, 2 |
| stepfun-ai/step-5-preview | 200, 0.80 s, 31 | 200, 2.72 s, 48 | 200, 1.51 s, 42 | 200, 0.85 s, 30 |

Every variant was accepted. `reasoning_effort` changes the output length even on
models whose profile carries no thinking toggle (Inkling, MiniMax, Step), so it
is a real control and not a no-op; `none` is not uniformly faster.

Kimi K3.1 was probed separately, one request per level, same prompt:

| effort | result |
|---|---|
| max | 504 after 90.0 s, no first byte |
| low | 504 after 90.0 s, no first byte |
| none | 503, circuit already open |

Kimi was unresponsive upstream for every level, so the failures in
`traffic.jsonl` are not caused by the effort value. Hard work stays on Step 5
first, with Kimi second.

Consequence: thinking and effort are resolved per served model (per-model entry,
then the shipped policy, then the global value for models without a policy).
The global toggle is no longer copied onto every model.

## A/B on the live service

The saved global off payload also carried `reasoning_effort: none`. None is not a
standard effort level, and the probe above showed it is not uniformly faster. To
separate the effect from load noise, the same prompt was sent through the running
service five times with `reasoning_effort: none` and five times without, one
model at a time, streaming, `max_tokens: 64`:

| Model | none: TTFT / total / tokens | plain: TTFT / total / tokens |
|---|---|---|
| stepfun-ai/step-5-preview | 0.42 s / 1.86 s / 64 | 0.34 s / 1.63 s / 64 |
| minimaxai/minimax-m3.1-flash | 0.73 s / 2.69 s / 64 | 0.57 s / 1.92 s / 64 |
| nvidia/nemotron-3.5-lightning-30b-a3b | 0.43 s / 0.74 s / 41 | 0.27 s / 0.80 s / 48 |

All medians over the five requests. Plain is faster to the first byte on all
three, and it produced more content on Lightning in the same time. The
`reasoning_effort: none` entry was therefore removed from the saved
`thinking_off_payload`; the shipped default already had only the chat-template
toggle.

The first fifteen requests after the new binary showed the same direction on the
same prompt (`Spiega in due frasi perché il cielo è azzurro.`): TTFT p50 went
from 1.97 s to 0.67 s on MiniMax, from 2.21 s to 0.32 s on Step and from 0.51 s
to 0.26 s on Lightning. Inkling did not improve (0.75 s to 1.27 s across six
samples, one 35 s reasoning response); its chat-template toggle is stripped by
its profile, so the remaining lever there is the request content, not this
setting.

## GLM 5.3 Flash: what is upstream and what is not

Traffic on 49 requests had a median TTFT around 37 s, with 33 completed
responses and one 90 s 504. The first suspect was the thinking payload. Six
variants through the proxy, same short prompt, `max_tokens: 64`, streaming:

| Variant | TTFT | total | completion tokens |
|---|---|---|---|
| no payload | 38.12 s | 38.65 s | 60 |
| `enable_thinking: false` | 50.26 s | 50.44 s | 15 |
| `reasoning_effort: none` | 44.03 s | 44.48 s | 45 |
| `reasoning_effort: low` | 40.64 s | 40.70 s | 4 |
| `reasoning_effort: high` | 40.79 s | 40.82 s | 3 |
| `temperature: 0.2`, `top_p: 0.7` | 34.41 s | 35.49 s | 46 |

Every variant paid 34 to 50 seconds before the first frame. A direct call to
`integrate.api.nvidia.com` with the same key and prompt took 38.45 s to the first
frame, and the proxy 51.30 s on the next request. The delay is upstream queue and
prefill, not the proxy or the thinking level.

Two facts constrain the fix. GLM-5.3's template no longer reads `enable_thinking`
(the toggle is stripped for `z-ai/*` already), and its only real knob is
`reasoning_effort` with `low` and `high` branches. Sending `low` cut the generated
tokens from 60 to 4 on the same question without moving the first byte. That is
still worth doing: long answers spend the saved reasoning after the first frame,
and the default was the model's maximum.

Policy: `z-ai/glm-5.3-flash` sends native `reasoning_effort: low` unless the
client sets its own value. The profile keeps stripping `enable_thinking`, which
the model ignores. The first byte stays slow on NVIDIA's shared endpoint; no
proxy setting can remove that queue.

## Inkling, MiniMax and Step: only one had a thinking bill

Real traffic from the store, before any change on these models:

| Model | n | TTFT p50 / p95 | total p50 / p95 | tokens p50 |
|---|---|---|---|---|
| thinkingmachines/inkling-2-small | 185 | 1.05 s / 5.52 s | 11.36 s / 53.08 s | 176 |
| minimaxai/minimax-m3.1-flash | 69 | 0.69 s / 2.33 s | 1.65 s / 4.53 s | 11 |
| stepfun-ai/step-5-preview | 70 | 0.40 s / 2.29 s | 1.96 s / 5.48 s | 50 |
| nvidia/nemotron-3.5-lightning-30b-a3b | 55 | 0.36 s / 0.45 s | 0.53 s / 0.80 s | 10 |

Inkling's first byte was fine; the answer body took eleven seconds at the
median. The other two were already near their floor.

A probe through the proxy, three requests per variant, medians:

| Model | Variant | TTFT | total | completion tokens |
|---|---|---|---|---|
| Inkling | default | 0.54 s | 15.57 s | 273 |
| Inkling | `reasoning_effort: none` | 0.43 s | 3.40 s | 90 |
| Inkling | `reasoning_effort: low` | 0.55 s | 23.10 s | 164 |
| Inkling | `reasoning_effort: medium` | 0.41 s | 7.51 s | 207 |
| MiniMax M3.1 | default | 0.53 s | 3.77 s | 160 (cap) |
| MiniMax M3.1 | `thinking_mode: disabled` | 0.55 s | 5.39 s | 160 (cap) |
| MiniMax M3.1 | `reasoning_effort: low` | 0.53 s | 4.08 s | 160 (cap) |
| MiniMax M3.1 | `reasoning_effort: high` | 0.72 s | 3.86 s | 160 (cap) |
| Step 5 | default | 0.33 s | 4.67 s | 160 (cap) |
| Step 5 | `reasoning_effort: low` | 0.32 s | 5.48 s | 160 (cap) |
| Step 5 | `reasoning_effort: high` | 0.33 s | 3.14 s | 160 (cap) |

The NVIDIA page for Inkling-2-Small states that the `chat_template_kwargs` flags
`enable_thinking` and `thinking` have no effect on the model and that
`reasoning_effort: none` turns reasoning off. That matches the probe: only the
native level moved the numbers. A control request for a small Python function
with `none` still returned a complete, working answer (207 tokens, 6.7 s,
`def` and `return` present).

MiniMax M3.1 documents low, medium, high, xhigh and max (no off level); Step 5
Preview documents low, medium and high. Neither moved with effort on the default
request, so their shipped policy stays `auto`: the proxy sends nothing and the
model uses its default. When a per-model or global effort is configured, the
proxy maps it to the documented levels (`none` becomes `low`; Step's `max`
becomes `high`) instead of forwarding a level the model may reject.

Policy for Inkling is thinking off; the request carries `reasoning_effort: none`
and never the inert chat-template toggle. A client value still wins, and a
per-model effort raises it through the native levels.

After the service reload, three Inkling requests with no effort field through
the live proxy measured 0.56 s TTFT, 3.13 s total and 86 tokens at the median;
the dashboard reports thinking `off` inherited for the active model. An explicit
`reasoning_effort: high` request took 21.8 s and produced 177 tokens, so a client
value still wins over the policy.

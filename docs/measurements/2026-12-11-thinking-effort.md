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

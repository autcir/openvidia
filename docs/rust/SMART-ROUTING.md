# Smart routing and traffic measurements

OpenVidia chooses a model in three steps, in this order:

1. An explicit `provider/model` in the request is never changed.
2. `x-openvidia-route: <tipo>:<facile|medio|difficile>:<breve|lunga>` selects a route.
3. Client aliases (`openvidia`, `claude-*`, `gpt-*`, empty model) are classified
   locally from their text and use the matching route.

Step 3 runs on `/v1/chat/completions`, `/v1/messages`, `/v1/responses` and the
Cloud Code adapter. It makes no model call and no network request: the same
payload always gets the same key.

## Route file

`~/.config/openvidia/instradamento.json` is read at every routed request. OpenVidia never
writes it.

```json
{"rotte": {
  "classificazione:facile:breve": [
    {"agente": "", "modello": "nvidia/nemotron-3.5-super-vl-120b-a12b"},
    {"agente": "", "modello": "nvidia/nemotron-3.5-lightning-30b-a3b"}
  ],
  "codice:medio:breve": [
    {"agente": "", "modello": "thinkingmachines/inkling-2-small"}
  ],
  "ragionamento:difficile:breve": [
    {"agente": "", "modello": "stepfun-ai/step-5-preview"},
    {"agente": "", "modello": "moonshotai/kimi-k3.1-pro"}
  ]
}}
```

An entry with an empty `agente` matches every agent; `x-openvidia-agent` filters
the entries when it is present. The list order is the preference order.

The classifier recognizes these families from keywords in `messages`, `input`,
`instructions` and `system`:

| Family | Typical signal |
|---|---|
| `classificazione` | classifica, sentiment, etichetta, categoria |
| `estrazione` | estrai, extract, solo JSON, campi strutturati |
| `codice` | code, funzione, Python, Rust, SQL, stack trace, `tools` present |
| `ragionamento` | analizza, dimostra, architettura, sicurezza, optimize |
| `veloce` | rispondi solo, sì o no, traduci, risposta breve |

A request is `difficile` when it mentions analysis/architecture/security or when
it is long (12,000+ characters or more than 12 messages). `max_tokens` is a
client cap, not a difficulty signal. Requests that match no family keep the
active model.

## Ordering measured candidates

Within a route, only models that pass the current proof check are candidates;
traffic can reorder them but can never add a model that the route did not list.
Once a model has at least 5 samples in the last 20 completed requests:

1. higher reliability wins (`complete` / attempts);
2. then lower median TTFT wins.

Models without enough samples stay after measured ones and keep the file order.
The file therefore carries the quality decision; runtime measurements only
break ties between models the route already considers equivalent.

## When a model does not answer

A model that the provider does not serve (404) rests for 10 minutes, one that used up its
time in silence for 5. The rest doubles, up to an hour, while the model keeps failing, and
ends with its first answer. A resting model goes to the end of the list: it is never refused,
only tried last.

The same question moves to the next model of the route. All the attempts have 170 seconds to start,
and 45 of them are kept for the next model while there is one. While
another model can answer, one that has not answered lately has 25 seconds for its first word. The
times are for the start: a model that is writing is left to finish.

Some models spend every token of the client on reasoning and return no word. While another model can
answer, a whole answer that is still only reasoning after one minute, or that ends that way, is
dropped and the next model is asked (`motivo=only-thinking`). The last model gives what it has. Among
the models that the bench adds to a hard route, those that answered lately come first.

A client that does not stream is served the same way. OpenVidia asks NVIDIA for a stream, reads it
to the end and gives the client one JSON answer, so a dead model is not mistaken for one that
writes a long answer. Requests with `n` above 1, `logprobs` or audio are sent as they are. A route whose difficulty is
`difficile` continues, after its own models, with those that scored at least as well as the
first scored model of the route on the hard tasks of the bench (`banco.json` next to the
configuration, or the one the bench writes in the cache). The score decides who may
answer. Among those, the one that needed the least time for a hard task comes first: a better score is of no
use to a client that has left. The time counts from three finished tasks on. A model that left one
unfinished has expired, it is not slow: it comes last. Models of other providers are left out. Without a bench nothing is added.

The answer carries `x-openvidia-served-model` and `x-openvidia-failover`, the log has a line
for each move, and the dashboard shows the time left to rest. A request that names a model
follows its own fallback setting.

## Traffic store

Every completed client request appends one JSON line to
`<data_dir>/traffic.jsonl` (rotated at 1 MB, one previous file kept). A line
contains the requested and served model, provider, TTFT, total duration,
`completion_tokens`, outcome and HTTP status. `requested_model` is what the
client sent (an alias such as `openvidia` or `claude-sonnet-4-5`, or an explicit
id); `served_model` is the model that actually answered. It never contains
prompts, response text, headers, keys or the control token.

Outcomes:

| Outcome | Meaning |
|---|---|
| `complete` | response ended with `[DONE]` or a readable JSON body |
| `incomplete` | stream ended without `[DONE]` |
| `http_error` | the proxy answered with an error status |
| `upstream_error` | the upstream stream broke |
| `invalid_response` | an SSE frame or JSON body could not be parsed |
| `client_disconnected` | the body was dropped before it finished |

`GET /ops/traffic` (control token required) returns per-model sample counts,
success and error counts, TTFT p50 and p95, total p50, summed completion tokens
and tokens per second. Each row also carries a `recent` object for the last 20
samples, the same window routing uses, so a client that shows the tab reflects a
policy change quickly instead of waiting for 256 samples to roll over. The
in-memory window holds the last 256 samples per model; the API does not re-read
the file.

`GET /ops/bench` (control token required) returns the daily quality bench from
the Team plugin cache: `~/.cache/teamswarm/banco.json` (or
`~/.cache/squadra/banco.json` when it exists) and
`~/.cache/modelli-migliori-oggi.json`. Only entries for models OpenVidia serves
(the `openvidia/` prefix) are included: the teamswarm cache also holds other
providers, and their scores must not appear as OpenVidia models. Each model
appears once, with the `openvidia/` prefix removed so it matches the traffic
rows, plus `quality`, `quality_source`, `quality_when`, `seconds` and
`ranking_score`. The `bench` and `ranking` objects carry `updated_epoch_s`,
`fresh` (24 hours) and an `error` only for a file that exists but cannot be
parsed: a missing file is normal and leaves the live traffic as the only
evidence.

TTFT is measured from the proxy receiving the request to the first non-comment
SSE frame. For non-streaming responses it is not recorded. Chat streams ask the
upstream for the final `stream_options.include_usage` chunk when the client has
not chosen, so completion tokens and tokens/s cover streaming traffic too.

## Thinking and effort per model

The two controls are resolved for the model actually served:

1. an explicit `per_model` entry;
2. the shipped policy: Kimi K3.1 native `max`, GLM-5.3 Flash native `low`,
   Inkling native `none`, `nvidia/*` and `poolside/*` thinking off;
3. the global value, which applies only to models without a policy.

GLM-5.3 no longer reads `enable_thinking`; its template only has
`reasoning_effort` levels, so the proxy sends the level and never the toggle. A
client value in the request always wins. The dashboard shows the resolved value
for the active model, so an alias routed to Nemotron shows `off` without writing
it into the file. The probe behind the policy is in
[`../measurements/2026-12-11-thinking-effort.md`](../measurements/2026-12-11-thinking-effort.md).

## Limits

- Classification is a deterministic keyword heuristic, not a benchmark.
- Until model proofs are wired into route selection, `has_proof` means "circuit
  closed". List only valid NVIDIA model ids in the route file.
- Traffic ordering reflects transport health and speed, not answer quality.
- The route file is loaded at startup: restart the service after editing it.

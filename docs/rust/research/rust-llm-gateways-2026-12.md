# Gateway LLM in Rust e come li costruiscono (ricerca del 6 dicembre 2026)

Come leggere: solo ricerca web con estratti; **non ho letto il codice né provato nessun gateway**. Le cifre di prestazione dei progetti sono dichiarazioni loro, **non verificate**. Le fonti qui sono quasi tutte secondarie (README, blog); le primarie sono i README dei repository. Nessun risultato era datato 2026 con certezza.

## 1. Progetti trovati

| Progetto | Cosa dice di sé | Fonte | Valore per OpenVidia |
| --- | --- | --- | --- |
| AISIX (api7) | Apache-2.0, API OpenAI, modelli virtuali con sei strategie (round-robin pesato, consistent hash...), SSE, strumenti, JSON | <https://github.com/api7/aisix> | idea: instradare per «modello virtuale» (come le rotte di er0s). Circuit breaker: non confermato |
| LLM Inference Gateway (LLM-Dev-Ops) | SSE, salute dei fornitori, breaker a tre stati Closed/Open/Half-Open, 10.000+ richieste/s (non verificato) | <https://github.com/LLM-Dev-Ops/inference-gateway> | conferma lo schema a tre stati già scelto |
| Secure LLM Gateway | «circuit-breaker-lite»: timeout, tetto di concorrenza globale, rifiuto del carico | <https://github.com/JeffSkynird/secure-llm-gateway> | è ciò che OpenVidia ha già con il semaforo da 14 |
| litellm-rs | porta di LiteLLM, soglie `failure_threshold`, recupero, successo | <https://docs.rs/crate/litellm-rs/0.6.0> | stessa famiglia di soglie |
| Helicone AI Gateway | limiti GCRA per chiave con burst; rifiuta o spiana, non mette in coda | <https://docs.helicone.ai/ai-gateway/concepts/rate-limiting> | conferma che `governor`/GCRA non fa «finestra 60 s con tetto appreso» (già respinto nel piano) |
| SMG (lightseekorg) | API OpenAI e Anthropic su motori di inferenza propri | <https://github.com/lightseekorg/smg> | non pertinente (inferenza propria) |
| OmniRoute (TypeScript) | 22 strategie, tre strati di resilienza | già letto il 5/12, vedi `docs/archive/rust/ANALISI-ABLATIVA-2026-12.md` §7.7 | già selezionato cosa prendere |

## 2. Le cinque pratiche richieste, con quello che le fonti dicono davvero

- **Routing per capacità.** AISIX e OmniRoute instradano per «modello virtuale» o combo. Nessuna fonte trovata instrada per **prova di capacità** (strumenti, visione, contesto): è un punto dove OpenVidia può essere più preciso di loro perché ha una prova per modello. *Altro: non verificato.*
- **Circuit breaker.** Schema a tre stati (Closed/Open/Half-Open) in più progetti; la regola utile, da OmniRoute, è separare gli ambiti (fornitore, chiave, chiave×modello). Fonti: sopra.
- **Coda per chiave.** I risultati parlano di rifiuto (429) o di spianamento (GCRA), **non di coda per chiave con contropressione**. Un estratto su Envoy dice «rifiuta o mette in coda» senza dettagli. Sulla coda per chiave in streaming: **non verificato**; la scelta di OpenVidia (semaforo + attesa in coda con scadenza, `_upstream_utils.py:18`) resta senza riferimento esterno.
- **Relay SSE.** Un solo articolo di Solo.io (vendor) dice che lo streaming bidirezionale stateful non si adatta a Envoy: <https://www.solo.io/blog/why-traditional-gateways-failed-ai-workloads-and-how-kgateways-rust-powered-agentgateway-fixes-it>. La buona pratica Rust (axum `Sse`, `KeepAlive`, contropressione per `Body::from_stream`, cancellazione per drop) resta quella già documentata il 5/12 (§7.2, docs.rs).
- **Cache e misura continua.** Helicone e Langfuse vendono osservabilità e cache come servizio (<https://langfuse.com/blog/2026-11-11-building-the-langfuse-ai-gateway>, 11/11/2026, secondaria); nessun dettaglio tecnico letto. Non trovata una fonte primaria su *scegliere con la misura* (TTFT, 429). **Non verificato**: il piano lo progetta da zero e lo verifica con un criterio di fatto.

## 3. Cosa ne ricavo (e cosa no)

1. La ricerca **non rivela un'architettura migliore** da copiare: i gateway Rust trovati sono multi-fornitore, OpenVidia ha un fornitore e molte chiavi. Si tiene il motore proprio.
2. Si prende solo ciò che è confermato da più fonti: breaker a tre stati e ambiti separati.
3. Dove il mandato chiedeva «come li costruiscono» e la fonte primaria manca (coda per chiave, misura per scegliere), il piano lo dice e mette un criterio di fatto misurabile al posto del riferimento.

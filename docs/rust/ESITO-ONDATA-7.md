# Esito ondata 7

Niente è stato compilato né provato da me (regola del mandato). Il coordinatore ha compilato `a4fb653`:
clippy pulito, 225 test verdi, 2 rossi (corretti in `63f2e9b`, non ancora riprovati) e messages/responses
dal vivo corretti. Tutto il resto di questo documento è **scritto, non provato**.

## Difetti misurati dal vivo (prima di tutto)

1. **Modello chiesto ignorato** — `shims.rs::choose_model`: un modello `provider/modello` nella richiesta è
   usato; alias dei client (`claude-*`, `gpt-*`, `openvidia`, vuoto) vanno al modello attivo.
   *Nota onesta:* il Python **non** fa così: `anthropic_shim.py:195-198` e `responses_shim.py:792-798` usano sempre
   `state.active_model`. Il comportamento dal vivo del Python con inkling non si spiega con quelle righe;
   la scelta qui segue la richiesta del coordinatore, non il codice Python. Un ID esplicito del client batte quindi
   la scelta della dashboard.
2. **Cambio di modello automatico** — `swap.rs` (port di `failover.py`, senza PyO3) e `forward.rs`: su circuito aperto
   (`proxy_app.py:845-880`) e su scadenza di coda (`:960-985`); intestazioni `x-openvidia-served-model` /
   `x-openvidia-failover`; registro `failover.jsonl`. Regola onesta intatta: mai classe più debole, `fallback: off`
   (default) e `X-OpenVidia-Strict-Model: 1` vietano lo scambio.
   Correzione del 410: ora conta contro il modello (apre il circuito) e non mette le chiavi in cooldown
   (`taxonomy.rs`, `engine.rs`). Il vecchio test falliva perché 410 era «guasto della chiave».
   Il Python tratta ancora il 410 come guasto della chiave: differenza voluta.

## Punti del mandato

| Punto | Scritto | Dove |
|---|---|---|
| 1 Prober di rete | 7 prove (risposta, streaming, strumenti, contesto vero a gradini con tetto, uscita massima, visione, velocità) su trasporto iniettato; `model-validation.json` stesso schema del Python; prova estesa nel file a parte `model-proof.json` (il caricatore Python scarta i campi ignoti) | `ov-probe/net.rs`, `validation.rs`, `driver.rs`; `ov-app/prober.rs` |
| Rotte | `/api/test-model` = controllo di disponibilità come `webui.py:411` (il cruscotto usa `res.response`); `/api/validate-model` = le 7 prove + scrittura (`proxy_app.py:476`, usata dal bottone «Check tools») | `prober.rs`, `webui.rs` |
| 2 Catalogo vivo | ciclo asincrono sopra `LiveCatalog` (ingresso dopo prova superata, uscita dopo `REMOVE_AFTER`=2 prove 404/rifiutate, 5xx non toglie), registro `live-catalog.jsonl` con motivo, `/v1/models` filtrato quando il catalogo non è vuoto. **Opt-in** `OPENVIDIA_LIVE_CATALOG=1`: spende richieste. 410 → «non servito» nel prober | `driver.rs`, `prober.rs::spawn_live_catalog`, `proxy.rs` |
| 3 Opzioni modello | lettura/riempimento di `model_options.json`, interruttore del pensiero, effort, fallback (GET/POST dashboard), applicati a chat, messages, responses e alle richieste scambiate | `model_options.rs`, `webui.rs` |
| 4 Compattazione di rete | riassunto in background per conversazione, attesa `inline_deadline`, cache rolling 256 FIFO, finestre apprese (`model_limits.json`) da «maximum context length», ripiego 404→modello dell'utente, scala riassunto→trim; usata da chat, messages, responses | `compact.rs` |

Ogni test cita `file:line` del Python nel commento.

## Cosa non è provato / differenze note

- Niente compilato da me. Il coordinatore deve rifare clippy, fmt e test.
- Compattazione: tentativi e timeout per tentativo sono quelli della rotazione condivisa, non
  `max_summarize_attempts`/`summarize_timeout`. `_render` usa `serde_json` per contenuti non stringa
  (separatori diversi dal `json.dumps`: cambia solo il testo del riassunto e le chiavi di cache, mai scambiate col Python).
- Prober: le regole di `ModelProfile.normalize_payload` sono portate solo per Mistral (`tool_choice`); non quella dei
  `chat_template_kwargs`. Il contesto «vero» è la conta `prompt_tokens` del fornitore o il limite dichiarato nel rifiuto
  (analisi del testo dell'errore: euristica, testata solo su frasi d'esempio). Tetto di spesa del ciclo: 40k token di contesto per modello.
- La velocità (TTFT) è il tempo a `forward` (primo gruppo letto), non al primo token di contenuto.
- Nessuna prova viva per classe e nessun tetto per modello misurato (punto 1, criterio «prova viva»).
- Il filtro `/v1/models` e il ciclo vivo non hanno test di integrazione propri (solo il ciclo in `driver.rs`).
- Punto 2 a tempo simulato (`tokio::time::pause`) non scritto: il test usa cicli espliciti.

## Cosa manca per il taglio

`setup` e `run`; banco in continuo; `cargo-dist`/attestazioni/ritorno indietro; criterio 5 e replay HTTP al 100 %;
conferma con er0s su intestazioni e file di rotta; prova viva dei sette passi; scelta definitiva sul modello
chiesto (punto 1 sopra: il Python non lo fa).
Il taglio **non** è pronto.

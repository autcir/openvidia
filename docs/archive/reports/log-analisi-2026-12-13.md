# Analisi log OpenVidia — 13 dicembre 2026

Fonti lette: `journalctl --user -u openvidia-rs` dal 6 al 13 dicembre (121.867 righe),
`~/.local/share/openvidia/traffic.jsonl` e `traffic.previous.jsonl` (8.012 campioni),
`~/.local/share/openvidia/failover.jsonl` (937 righe), `~/.cache/banco-giornaliero.log`,
`~/.cache/ovlog-week.txt` (estratto della settimana).

Il servizio è vivo dalle 01:12 del 13 (PID 2286437, 0 riavvii). Tutto quello che segue
è traffico vero, non prove sintetiche.

## 1. 43.000 righe di HTTP 400 e 404 in quattro ore

| fascia | modello | tentativi | esito cliente |
|---|---|---|---|
| 05:45–08:20 | `stepfun-ai/step-5-preview` | 18.520 | 400 |
| 05:45–07:35 | `minimaxai/minimax-m3.1-flash` | 16.413 | 400 |
| 08:20–09:59 | `stepfun-ai/step-5-preview` | 9.711 | 404 |
| 08:46–09:59 | `moonshotai/kimi-k3.1-pro` | 15.994 | 404 |

Ogni riga è un tentativo singolo (`tentativi / richieste = 1.0`): il proxy non ha
ritentato, ha risposto al cliente con l'errore del fornitore. Il corpo della risposta
non finisce nel registro, quindi il log dice «HTTP 400» e non dice perché: la diagnosi
di 34.000 richieste è oggi impossibile a posteriori.

Riproduzione diretta sul proxy vivo delle regole di validazione NVIDIA:

```
tools: []                       -> 400 Validation: tools array cannot be empty; omit the field
max_tokens: 0                   -> 400 Validation: Max tokens must be greater than 0
temperature: 3                  -> 400 Validation: Temperature must be between 0 and 2
model: "vendor/does-not-exist"  -> 404 404 page not found
model: "openvidia/kimi-k3.1-pro"-> 404 404 page not found
model: "kimi-k3.1-pro " (spazio) -> 404 404 page not found
```

Il 404 non è un errore della richiesta: è il modello che l'account non serve in quel
momento. Nella fascia 08:46–09:59 kimi ha risposto 404 a 15.994 richieste mentre
`stepfun-ai/step-5-preview` (il `fallback_to` configurato per kimi in
`model_options.json`) era sano, e `failover.jsonl` registra **un solo** passaggio in
quella fascia. La tassonomia classifica 404 come `NotServed`, che non fa girare le
chiavi (giusto) ma ferma anche tutta la rotazione e restituisce l'errore al cliente
(sbagliato): il failover configurato non entra mai in gioco.

## 2. `traffic.jsonl` si corrompe sotto concorrenza

Riga 1013 del file:

```
{"ts":1797157801,"requested_model":{""moonshotai/kimi-k3.1-prots"",:"1797157801served_model,...
```

Due `Observation` hanno scritto nello stesso file mentre il mutex era già rilasciato:
`TrafficStore::record` prende il lock per la memoria, lo lascia, e poi `append` apre il
file e scrive `serde_json::to_writer` + `\n` senza serializzazione. Con due scritture
interleccate la riga si rompe e il campione è perso al riavvio (il caricamento scarta le
righe non parsabili). Il campione perso è del 13 dicembre 09:10, dentro la fascia dei
404.

## 3. La latenza dei client abbassa la reputazione dei modelli

`/ops/traffic`, adesso:

| modello | campioni | completi | disconnessi cliente | affidabilità |
|---|---|---|---|---|
| `nvidia/nemotron-3.5-super-vl-120b-a12b` | 206 | 140 | 66 | 0.68 |
| `moonshotai/kimi-k3.1-pro` | 256 | 170 | 11 | 0.66 |
| `z-ai/glm-5.3-flash` | 256 | 191 | 0 | 0.75 |

`TrafficStore::order` calcola l'affidabilità come `completi / campioni` e ci mette
dentro anche `client_disconnected`, che è il cliente che chiude la connessione: non è
un guasto del modello. Il super-vl, che ha 0 errori HTTP, viene demotato nell'ordine
dei candidati per 66 disconnessioni del client.

## 4. Corpo non JSON spedito al fornitore con modello vuoto

```
Dec 13 15:27:14  catch-all:  key[20] HTTP 400
Dec 13 15:27:14  catch-all:  HTTP 400 is a request error — not rotating
```

Modello vuoto nella riga: il corpo non era un oggetto JSON, quindi `catch_all` non ha
trovato `model`, ha tenuto il corpo grezzo e l'ha mandato a NVIDIA, che ha risposto 400.
Il proxy poteva rispondere 400 in casa dicendo cosa manca. Stessa forma per le righe
`catch-all:  key[N] connect error` del 13/12 alle 11:44.

## 5. Ogni prima chiamata paga un tetto di 90 s anche su modelli sani

`phase_config` mette `probe_timeout = MODEL_PROBE_TIMEOUT` (90 s) sul primo tentativo di
ogni richiesta catch-all, contro i 180 s che il profilo kimi dichiara. Nel registro:

```
20x  moonshotai/kimi-k3.1-pro key[N] no first byte in 180s
33x  z-ai/glm-5.3-flash      key[N] no first byte in 90s
```

I 90 s sono attese pagate da chi chiama prima di ruotare a un altro modello, su un
modello che ha già prove di risposta.

## Ticket riparati

Tutti chiusi sul ramo `lavoro/log-fix`, con prove sul binario vero.

1. `traffic.rs`: scrittura serializzata in un solo `write_all`, rotazione del file sotto
   lo stesso lock, test con due thread che registrano 400 righe e ognuna deve essere valida.
2. `traffic.rs`: `client_disconnected` fuori dal calcolo di affidabilità e dall'ordine; un
   modello senza campioni utili resta «senza misura».
3. `ov-rotation/engine.rs`: ogni tentativo fallito scrive il motivo del fornitore sulla
   stessa riga, schiacciato in una riga e tagliato a 160 caratteri. Prova: `temperature: 3`
   sul binario vecchio scrive `HTTP 400` e basta, sul nuovo scrive
   `HTTP 400: Validation: Temperature must be between 0 and 2, got 3`.
4. `proxy.rs`: un corpo che non è un oggetto JSON riceve `400 request body must be a JSON
   object` in casa; i metodi senza corpo (`GET`, `DELETE`) passano ancora al fornitore.
5. `forward.rs`: `NotServed` (404) prova il fallback configurato una volta sola. Prova:
   `vendor/ghost-model` con `fallback_to: stepfun-ai/step-5-preview` risponde 200 con
   `x-openvidia-failover: vendor/ghost-model -> stepfun-ai/step-5-preview; motivo=not-served`
   e una riga in `failover.jsonl`. Senza fallback l'errore resta 404.
6. `proxy.rs`: `tools: []` viene tolto con `tool_choice` e `parallel_tool_calls`. Prova: la
   stessa richiesta che il fornitore rifiutava con 400 ora risponde 200.
7. `forward.rs`/`pool.rs`: il tetto di 90 s resta solo per un modello senza successi
   recenti; dopo un successo vale il timeout del profilo (kimi 180 s), dopo un guasto
   torna il tetto corto.

8. `caller.rs` (nuovo) e `engine.rs`: ogni riga della rotazione nomina anche il client
   (`User-Agent` e indirizzo della connessione), e le righe in `traffic.jsonl` portano
   `client` e `client_addr`. Prova: secondo esemplare isolato su porta 1920, `stderr` in
   `OPENVIDIA_LOG_FORMAT=json`; una richiesta a `vendor/modello-che-non-esiste-xyz` con
   `-A prova-caller/1.0` produce tre righe con `← prova-caller/1.0 @ 127.0.0.1:40700`
   (i numeri dopo il tag del modello, i rifiuti singoli, la frase finale) e una riga
   di traffico con `"client": "prova-caller/1.0", "client_addr": "127.0.0.1:40700"`.
   Senza `User-Agent` la riga tiene il peer e nient'altro; senza né l'uno né l'altro la
   riga resta pulita (nessun `←` vuoto). I chiamanti interni hanno il proprio nome:
   `openvidia compaction` e `openvidia prober`. Prove dei test: `engine.rs`
   (`every_line_of_an_attempt_names_the_client`) e `traffic.rs`
   (`the_jsonl_row_names_the_client_that_asked`).
   `server.rs` passa a `axum::serve` l'indirizzo della connessione: senza quello il peer
   non si vede e resterebbe solo lo `User-Agent`.

### Dati già riparati

`traffic.jsonl` aveva 4 righe corrotte (1013, 1014, 3650, 3651) prodotte dalla corsa di
scrittura; tolte quelle, le altre 3775 righe restano. Copia di sicurezza:
`~/.cache/traffic-prima-pulizia-20261213.tar.zst`.

### Cosa resta aperto

- 34.000 dei 400 della tempesta restano senza causa accertata: il dettaglio non era nel
  registro e il corpo del client non è ricostruibile a posteriori. Il difetto vero era
  l'assenza del motivo nel log, ed è chiuso. Il corpo reale di OpenCode 2.5.1 (12 tool,
  `max_completion_tokens`, nessun `max_tokens`) oggi passa con 200.
- `provider.mjs` di TeamSwarm può ripiegare su un modello di un altro fornitore
  (`opencode/…`) quando il richiesto è fermo; il 400 `http-400` del banco su kimi è di
  quel percorso, non di OpenVidia.

# Passaggio finale: dove siamo davvero

Stato al 6 dicembre 2026, ramo `lavoro/rust-ondata-6`. Il codice delle ondate 2-6 è stato scritto senza
compilare (mandato). Il titolare lo prova su soliso e riporta i rossi.

## Mappa dei rami e delle PR (ognuna sopra la precedente)

| Ondata | Ramo | PR | Contenuto |
| ---: | --- | --- | --- |
| 2 | `lavoro/rust-ondata-2` | #25 → `main` | `ov-http` |
| 3 | `lavoro/rust-ondata-3` | #26 | `ov-rotation`, `ov-probe` (parte pura) |
| 4 | `lavoro/rust-ondata-4` | #27 | `ov-protocol`: SSE, compattazione pura, richiesta e risposta di `messages` e `responses` |
| 5 | `lavoro/rust-ondata-5` | #28 | `ov-app`: il proxy come binario `openvidia-rs` |
| 6 | `lavoro/rust-ondata-6` | #29 | proposta dal banco, esiti, questo documento |

## Fatto, in codice e non provato

Un binario che ascolta su loopback, protegge `/api` e `/ops`, ruota le chiavi, passa per gli endpoint con
interruttore, serve chat, embeddings, `messages` e `responses` anche in flusso, ripiega su fornitori
opzionali senza mai rinviare dopo il primo byte, serve il pannello e le sue rotte principali.

## Ancora fuori (la lista vera)

- **Compattazione di rete** e suo uso nella richiesta; **cambio di modello automatico** (serve un
  `ov-failover` senza PyO3); **opzioni modello** (`model_options.json`, interruttore del pensiero).
- **Prober di rete** (le 7 prove), scrittura di `model-validation.json`, `/api/test-model`, prove vive
  (una per classe; tetto per modello; percorsi di rerank e visione).
- **Banco** vero in continuo; **`setup`** e **`run`**; `cargo-dist`, attestazioni, ritorno alla versione precedente.
- Criterio 5 («app wire») e replay HTTP al 100 % di nessuna unità; tasso di ripiego mai misurato.
- Conferma con er0s: nomi delle intestazioni di rotta e posizione del file.

Il taglio **non** è pronto e questo documento non lo dichiara tale.

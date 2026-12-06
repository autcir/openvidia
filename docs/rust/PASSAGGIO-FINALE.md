# Passaggio finale: dove siamo davvero

Stato al 6 dicembre 2026, ramo `lavoro/rust-ondata-6`. Le ondate 2-6 sono state scritte **senza
compilare né eseguire nulla** (mandato), quindi nessuna riga delle ondate 2-6 è provata.

## Mappa dei rami e delle PR (ognuna sopra la precedente)

| Ondata | Ramo | PR | Stato |
| ---: | --- | --- | --- |
| 2 | `lavoro/rust-ondata-2` | #25 → `main` | scritta; criteri 1-3 non chiusi (nessun `diff` reale) |
| 3 | `lavoro/rust-ondata-3` | #26 → ondata 2 | `ov-rotation` e `ov-probe` (parte pura) |
| 4 | `lavoro/rust-ondata-4` | #27 → ondata 3 | parziale: SSE, compattazione pura, richiesta `messages` |
| 5 | `lavoro/rust-ondata-5` | #28 → ondata 4 | molto parziale: ascolto, guardia, cache, lettura rotte |
| 6 | `lavoro/rust-ondata-6` | PR finale → ondata 5 | molto parziale: proposta dal banco |

Le PR sono impilate: si fondono dall'ondata 2 in avanti, o si cambia la base una volta fusa la precedente.
Il CI parte solo per le PR verso `main`.

## Cosa serve prima di qualsiasi fusione

1. `cd rust && cargo generate-lockfile`, poi `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`. Aspettati errori di compilazione: il codice non è mai stato compilato.
2. Versioni scelte perché presenti nella cache locale: `reqwest 0.12` (piano: 0.13), `tower-http` non usata (piano: 0.7). Da decidere.
3. Registrare i casi con `rust-anything record` per `_upstream_utils`, `upstream_router`, `provider_fallback` e sostituire i casi letti a mano.

## Cosa manca per il taglio (il Python smette di essere il programma in servizio)

- Porting non fatto: `responses_shim` (lato protocollo), risposta e flusso di `anthropic_shim`, compattazione di rete, `proxy_app`, `webui`, `__main__`, il banco.
- Collegamenti non fatti: `ov-http` + `ov-rotation` + `ov-protocol` non sono ancora un motore che risponde a una richiesta.
- Criterio 5 «app wire» e replay HTTP al 100 % per nessuna unità; tasso di ripiego mai misurato.
- Prove vive (una chiamata per classe, tetto per modello, percorsi di rerank e visione): nessuna.
- Conferma da er0s della forma di `instradamento.json`.
- Pacchetti (`cargo-dist`), attestazioni e ritorno alla versione precedente.

Il taglio **non** è pronto e questo documento non lo dichiara tale.

# Esito ondata 3 — `ov-rotation` e `ov-probe`

Ramo `lavoro/rust-ondata-3`, creato da `lavoro/rust-ondata-2` (PR #25 ancora aperta). Come per
l'ondata 2: **nulla è stato compilato né provato** (mandato: niente cargo, Python, pytest qui).

## Cosa c'è

| Crate | Contenuto | Piano |
| --- | --- | --- |
| `ov-rotation` | `taxonomy.rs` (classi di guasto), `engine.rs` (`rotation_phase` su due tratti `KeyPool` e `Sender`), `ladder.rs` (tetto chiave × modello) | punto 4 e tassonomia |
| `ov-probe` | `proof.rs` (classi di prova, scadenza 6 h, banco del 6/12 come dati), `live.rs` (catalogo vivo), `measure.rs` (anello di campioni) | punti 1, 2, 6 |

## Criteri di 9.2 (ondata 3)

- **Punto 1, classi.** `bench_burst_is_classified_without_opening_circuits`: `gemma-3-12b-it` e
  `cosmos-reason2-8b` → non servito, `mistral-large-4-1t-a52b` → rifiutato, `kimi-k3.1-pro` →
  guasto del fornitore; nessuno conta sul circuito (`ov-rotation/tests/engine.rs`). Dei 14 modelli
  del banco ho scritto solo i quattro nomi reali citati dal piano; **gli altri dieci ID, prima segnaposto, ora vengono da `banco-partenza-2026-12-06.json`**,
  da sostituire con la raffica vera. **Non fatto:** il prober di rete (le 7 prove su NVIDIA), la
  scrittura di `model-validation.json`, la prova viva (1 chiamata per classe) e il tetto di spesa.
- **Punto 2.** `live.rs`: entra dopo una prova, esce dopo `REMOVE_AFTER = 2` prove di classe
  non servito/rifiutato, un 503 non lo toglie, ritorna su un 200, ogni cambio ha un motivo. La
  prova a tempo simulato (`cycles_follow_the_interval`) usa `tokio::time::pause`. Il registro è in
  memoria (`events`); la scrittura su file non c'è.
- **Punto 4.** `ladder.rs`: 429 su (A,X) non tocca (A,Y); tetto 28→14, +10 per successo. Non è
  collegato a `ov-state`: la prova viva sul tetto per modello (research 6.4) non è fatta, quindi nessuna
  promessa di guadagno.
- **Punto 6.** `measure.rs`: anello di 20 campioni, soglia minima 5, ordine dei soli equivalenti,
  si inverte coi dati. Il cruscotto (TTFT p50) arriva con l'ondata 5.

## Differenze volute dal Python (da fissare con casi registrati)

1. 404 e 400/422/405/413/415 non contano più sul circuito del modello né sulla salute chiave × modello.
2. Una scadenza di lettura **ferma la fase**. Il Python lo dice nel commento ma il suo `break` esce solo dal
   ciclo dei candidati e il passaggio dopo rimanda la richiesta: è un difetto, non l'ho riprodotto.
3. Dopo un 529 recuperato, la rotazione riprende il «claim» in volo che il tentativo fallito aveva rilasciato.

`prepare_response` e il sonno tra passaggi esistono ma la lettura del corpo e il callback di preparazione
non sono portati: il chiamante (ondata 4) li aggiunge sul tratto `Sender`.

## Librerie

Nessuna nuova oltre alla tabella (`tokio`, `serde`, `serde_json`); `ov-rotation` dipende da `ov-http` (ondata 2).
`Cargo.lock` non aggiornato (vedi esito 2).

## Da lanciare su soliso

```sh
cd rust && cargo generate-lockfile
cargo fmt --all -- --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --workspace --locked
```

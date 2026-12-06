# Esito ondata 2 — `ov-http` (_upstream_utils, upstream_router, provider_fallback)

Ramo `lavoro/rust-ondata-2` da `main` (`21a59b9`). Il Python non è stato toccato.
**Niente di questo codice è stato compilato né provato**: il mandato vieta cargo, Python e
pytest su questa macchina. Tutto ciò che segue come «verde» va confermato su soliso.

## Cosa c'è

Crate `rust/crates/ov-http` (Rust puro, senza ponte PyO3):

| Modulo | Da | Criteri |
| --- | --- | --- |
| `upstream_utils.rs` | `_upstream_utils.py` | 2, 4 |
| `breaker.rs` | `upstream_router.py` + sezione 6.3 dell'analisi | 5, 6 |
| `provider.rs`, `relay.rs` | `provider_fallback.py` | 7, 9 |
| `client.rs`, `redact.rs` | `config.py` (scadenze, `mask_key`) | 8, 9 |

## Criteri

| # | Criterio | Stato |
| ---: | --- | --- |
| 1 | Casi registrati | **Parziale.** 20 + 17 + 4 casi in `crates/ov-http/cases/`, ma letti dal codice Python, non registrati. Elenco dei mancanti in `cases/MANCANTI.md` |
| 2 | Diff zero | **Non fatto.** `rust-anything diff` non è eseguibile (Python vietato; il crate non ha ponte). Al suo posto `tests/cases.rs` rigioca i casi letti e confronta i valori attesi. Numero di casi di `diff`: 0 |
| 3 | Ombra e gate | **Ombra non fatta** (serve il ponte). Del gate: `#![forbid(unsafe_code)]` e lint clippy `unwrap_used`, `expect_used`, `panic` su `deny` nel crate. `rust-anything gate` non lanciato |
| 4 | Semaforo come campo | Fatto in codice: `UpstreamGate` (`Arc<Semaphore>`); prova `fifteen_sends_hold_fourteen_in_flight` |
| 5 | `EndpointBreaker` | Fatto in codice: 4 stati, rientro pigro, nessun task, prove a tempo simulato; un endpoint = comportamento di oggi (`candidates_or_all`, `retry_after_s`) |
| 6 | Ultimo endpoint buono | Fatto in codice: `last_known_good_goes_first_and_never_open` |
| 7 | Ripiego fornitori | Fatto in codice: `never_replays_after_first_output` rompe lo stream dopo il primo pezzo su un vero socket |
| 8 | Client unico | Fatto in codice: `client.rs`, scadenze in un solo posto. **Scostamento:** stanno in `ov-http`, non in `ov-models`, perché `ov-models` e `ov-config` sono estensioni PyO3 (`extension-module`) e un crate che le usasse rischia errori di link nei test. Valori identici a `config.py:57`, bloccati da una prova |
| 9 | Nessun segreto | `Debug` di `ProviderConfig` maschera la chiave; `redact::scrub`; prova `no_secret_in_debug_or_error_text` |
| 10 | Esito | Questo file |

## Librerie

- Nella tabella della sezione 5: `tokio`, `reqwest`, `bytes`, `futures-util`, `serde`, `serde_json`.
- Approvate dal titolare durante il lavoro (9.3): `tempfile`, `wiremock` (solo prove). `base64` e `time` sono dichiarate nel workspace ma **non ancora usate**.
- **`reqwest` è fissato a `0.12`**, non `0.13` come dice la tabella: è la linea presente nella cache locale del registro, la 0.13 non era verificabile senza rete. Se si vuole la 0.13 i nomi delle feature (`rustls-tls`) vanno ricontrollati.
- `Cargo.lock` **non è aggiornato** (non si può lanciare cargo): su soliso serve `cargo generate-lockfile` o `cargo update -w` prima di `--locked`.

## Differenze volute o note

- `is_resource_exhausted`: JSON non standard (`NaN`) e UTF-16/32 si comportano diversamente da Python solo nel ripiego a sottostringa.
- `try_fallback` non ha più il parametro `stream` (reqwest legge sempre a flusso); la scadenza di 30 s vale fino alle intestazioni, poi valgono primo byte e tra pezzi.
- Il proxy in uscita è già risolto da `ov-config`: `ClientConfig.outbound_proxy = None` vuol dire nessun proxy, l'ambiente non si rilegge.
- Python è stato lanciato una volta per sbaglio, solo per aggiungere una riga a `lib.rs`: nessun codice del progetto è stato eseguito.

## Non fatto

Criterio 5 di unità (`app wire`), ombra, `diff` reale, `gate`, Cargo.lock. `EndpointBreaker` e relay non sono ancora usati dal Python.

## Comandi da lanciare su soliso

```sh
cd rust && cargo generate-lockfile
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Poi `rust-anything record` sui tre moduli Python per sostituire i casi letti con casi registrati.

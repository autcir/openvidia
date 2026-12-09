# OpenVidia, revisione ablativa finale (9 dicembre 2026)

Ramo: `lavoro/port-rust-puro`, base `main` a `00da9d7`.
Scadenza dichiarata: prima del 26 dicembre 2026.
Decisioni: `rust/DECISIONS.md`, in particolare ADR-014, ADR-015 e ADR-016.

## Verdetto in una riga

Il prodotto è Rust puro: sei crate, nessun Python nel binario, nessun PyO3 nel
lock, nell'albero delle dipendenze o nel processo. Il rilascio è pronto per il
replay dei client, non ancora per il taglio.

## Metodo e limiti

Ho letto il codice, misurato il binario release, eseguito il gate completo,
provato il servizio in una home isolata e fatto una prova viva breve con una
chiave reale e modelli NVIDIA economici. Non ho eseguito Python e non ho un
banco di throughput. I numeri valgono su questo PC. Il confronto testa a testa
con Python non c'è, perché il mandato vieta di eseguirlo.

## Cosa è stato tolto

| Tolto | Prova | Perché |
| --- | --- | --- |
| `ov-config`, `ov-models`, `ov-failover`, `ov-catalog`, `ov-state` | 96 file toccati, 18.443 righe cancellate dai cinque crate | Erano `cdylib` PyO3 di confronto. Il binario non li linkava, ma il workspace li compilava ancora |
| 5 file `*_shadow.py` | `git status` della rimozione | Servivano solo al confronto con Python |
| `build.rs` e wrapper generati | stessi crate | Producevano il bordo PyO3, non prodotto |
| `serde` in `ov-http` e `ov-config-core` | `cargo machete` | Dipendenza non usata |
| `tempfile` come dipendenza normale del core | `grep` e `Cargo.toml` | Usata solo nei test, ora è `dev-dependencies` |
| `model_options`, `timeout`, `validation` duplicati nel core | `grep` di chiamanti | Il prodotto ha già le sue versioni in `ov-app`, `ov-http`, `ov-probe` |
| `is_valid_model_id` duplicato in `webui` | confronto con `ov-probe` | Una sola funzione, stessa regex |

Il workspace è passato da undici crate a sei. `Cargo.lock` non contiene PyO3.
`cargo tree -p ov-app` non contiene PyO3. `ldd` non mostra Python.

## Cosa è rimasto

| Crate | Ruolo | Stato |
| --- | --- | --- |
| `ov-app` | server axum, dashboard, shim, CLI, pool, swap, prober | prodotto |
| `ov-config-core` | percorsi, chiavi, scritture atomiche, token, endpoint, permessi | prodotto |
| `ov-http` | client upstream, router, provider, tassonomia errori | prodotto |
| `ov-rotation` | rotazione chiavi, tetti, cooldown, circuiti | prodotto |
| `ov-probe` | prove modello, validation store, catalogo vivo | prodotto |
| `ov-protocol` | SSE, `responses`, `messages`, compattazione pura | prodotto |

## Cosa è stato unito o rifatto

- `ov-app::config` non tiene più una copia della configurazione: delega a
  `ov-config-core`. Stessi percorsi e stessi formati di Python.
- `write_private` usa la scrittura atomica del core: file temporaneo unico,
  `fsync`, mode `0600`, rinomina. `write_locked` mette la stessa scrittura sotto
  lock, per i due pannelli che salvano `keys.json`.
- `webui` usa `ov_probe::validation::is_valid_model_id`. Una sola regex.
- Il profilo release è LTO grasso, una codegen unit, simboli tolti.

## Prestazioni misurate

| Voce | Valore | Come |
| --- | --- | --- |
| Binario release | 5,8 MB | `ls -lh target/release/openvidia-rs` |
| Avvio CLI (`--help`) | 2-4 ms | cinque giri, `date +%s%N` |
| Servizio pronto (`/health`) | 16 ms | avvio in home isolata, polling ogni 10 ms |
| Memoria a riposo | 8,7 MB RSS | `ps -o rss=` dopo l'avvio |
| Build release | 1 min 11 s | `cargo build -p ov-app --release`, due job |
| Test | 239 verdi | `cargo test --workspace` |

Scelte deliberate:

- Niente `panic = "abort"`. Un panic in una richiesta non deve spegnere il
  proxy: con unwind il task muore, il processo resta.
- Niente `target-cpu=native`. Il binario deve girare anche su un'altra macchina.
- Niente `opt-level` esplicito: il default release è già 3.

## Prova viva NVIDIA (9 dicembre)

Binario release in una home isolata, porta 1972, una chiave reale, endpoint
NVIDIA vero. Nessuna chiave stampata. Il modello di prova è
`nvidia/nemotron-3.5-bolt-e4b`, instruct e senza pensiero.

| Prova | Esito | Dettaglio |
| --- | --- | --- |
| Chat non in flusso | 200 | contenuto `ok`, 2 token di uscita |
| Streaming SSE | 200 | TTFT 0,156 s, totale 0,156 s, 4 righe `data:`, `[DONE]` presente, contenuto `ok` |
| Codex `/v1/responses` | 200 | testo `ok`, 2 token di uscita |
| Claude `/v1/messages` | 200 | testo `ok`, 2 token di uscita |
| Modello di ragionamento `nemotron-3.5-lightning` | 200 | 32 token spesi nel pensiero, contenuto finale vuoto per il tetto basso, non un errore del proxy |

### Velocità: modello contro proxy

Tre chiamate nella stessa connessione, stesso modello, stesso prompt:

| Giro | Diretto a NVIDIA | Attraverso il proxy |
| ---: | ---: | ---: |
| 1, apre la connessione | 0,338 s | 0,357 s |
| 2 | 0,161 s | 0,166 s |
| 3 | 0,146 s | 0,164 s |

A regime il proxy aggiunge circa 5-20 ms per una risposta da 2 token. La
differenza grossa vista nei primi giri (0,37 s contro 0,15 s) era il costo della
connessione TLS nuova del curl diretto, non un guadagno del proxy. Con la
connessione calda i due percorsi sono quasi uguali.

Questa prova non dice che i modelli NVIDIA sono più veloci. La velocità del
modello è di NVIDIA. Il proxy aggiunge un passaggio locale piccolo e può tenere
calda la connessione, ma non cambia l'inferenza.

### Difetti visti nel catalogo vivo

- `google/gemma-3-4b-it` e `thinkingmachines/inkling-2-mini` sono elencati da
  `/v1/models` ma hanno risposto 404.
- `minimaxai/minimax-m3.1-flash` e `z-ai/glm-5.3-flash` non hanno risposto entro
  30 s.
- Questo conferma perché U3, catalogo e prove per modello, non è un dettaglio
  del pannello: la lista dell'API non prova che un modello risponda.

## SOTA dicembre 2026

- Edition 2024, MSRV 1.89, toolchain fissata.
- axum 0.8.9, hyper 1.x, tokio 1.54, reqwest 0.12 con rustls. Niente OpenSSL.
- `#![forbid(unsafe_code)]` in tutti e sei i crate.
- Scritture atomiche con `fsync`, backup a 5 copie, permessi `0600`.
- SSE con cancellazione e backpressure già nel codice, da provare nel replay.
- Unit systemd dalla ondata 8, ancora da impacchettare.
- `cargo machete` pulito. Restano due doppioni minori nel lock: `base64` 0.22 e
  0.23, `getrandom` 0.2 e 0.4. Vengono da reqwest, hyper-util e tempfile. Non
  toccano il percorso di richiesta e non valgono un pin forzato.
- reqwest 0.13 non è usato: la cache locale non lo rendeva verificabile offline.
  Va rivalutato quando il registro è aggiornato.

## Buchi onesti

| Buchi | Impatto | Priorità |
| --- | --- | --- |
| U0, replay di CLI e HTTP contro il binario | È il cancello di rilascio. Senza replay non si taglia | P0 |
| Replay completo della dashboard con token vero | Il launcher passa `?token=`, ma le rotte non sono state provate tutte | P0 |
| U2, profili per modello | `forward.rs` usa un profilo di rotazione unico. Python può variare timeout e backoff per modello | P1 |
| U3, catalogo Build e Recent | `/v1/models` restituisce la lista viva con il filtro delle prove, senza date Build né ordinamento Recent | P1 |
| U5, Redis e storico per chiave | Fuori scope per ADR-005. Il pool del prodotto copre cooldown, circuiti e tetti | P2 |
| Pacchetto release, checksum, rollback | La unit systemd c'è, il tarball no | P1 |
| Prova viva dei tre programmi client | Le rotte chat, `responses` e `messages` rispondono 200; manca l'esecuzione di OpenCode, Codex CLI e Claude Code veri | P0 |
| Protezione di `main` | Separata dal diff, prima della PR di taglio | P1 |

## Ordine prima del 26 dicembre

1. Entro il 12: casi CLI e HTTP ricostruiti, replay Rust al 100%. Correggere
   solo i rossi che un client vero vede.
2. Entro il 19: replay della dashboard con token, revisione dei buchi U2 e U3,
   decisione se portarli o dichiararli come differenza nota.
3. Entro il 24: tarball con checksum e nota di rollback, prova viva dei tre
   client, candidato di rilascio affiancato.
4. Il 26: verifica finale e decisione go/no-go di Ciro. Il push e il taglio
   restano suoi.

## Prove eseguite

```text
cargo fmt --all -- --check                                  pulito
cargo clippy --workspace --all-targets --locked --offline  pulito, -D warnings
cargo test --workspace --locked --offline                   239 verdi
cargo machete                                               nessuna dipendenza inutile
cargo tree -p ov-app | grep pyo3                            vuoto
cargo build -p ov-app --release --locked --offline           5,8 MB, 1 min 11 s
```

Prova in home isolata con una chiave finta:

```text
/health                          {"service":"openvidia","status":"ok","keys":1,"port":1971}
/api/status senza token          401
/api/status con token            200
Ctrl-C                           porta chiusa
```

## Cosa non so

- Il throughput vero sotto carico. Serve un banco con upstream finto, non fatto
  in questa revisione.
- Se un client reale dipende dalle date Build o dall'ordine Recent. Lo dirà il
  replay della dashboard.
- Se i profili per modello cambiano il comportamento visibile di OpenCode,
  Codex o Claude Code. Oggi il prodotto usa un profilo unico.

# Esito ondata 5 — `ov-app` (parziale, solo pezzi)

Ramo `lavoro/rust-ondata-5`, creato da `lavoro/rust-ondata-4` (PR #27). **Niente compilato né provato.**
Questa ondata è **molto parziale**: non c'è ancora un proxy che gira.

## Fatto (in codice, da provare su soliso)

| Modulo | Da | Contenuto |
| --- | --- | --- |
| `server.rs` | `server_manager.py` | ascolto su `127.0.0.1` (obbligatorio) e `[::1]` (se manca, si salta), un solo arresto ordinato, attesa 12 s poi annullamento. Mai indirizzi non loopback |
| `guard.rs` | `LocalOnlyMiddleware` | `/api` e `/ops` chiedono token (confronto a tempo costante con `subtle`) più Origin e Host di loopback; `/v1/*` resta aperto. Middleware axum provato con `tower::oneshot` |
| `embeddings.rs` | `embedding_cache.py` | chiave `sha256(modello ␟ input)`, ordine conservato, TTL, potatura del 10 % |
| `routing.rs` | piano 9.2 punto 3 | lettura di `instradamento.json` e scelta: primo modello della rotta con prova valida, poi ripiego pari o più forte, poi 503 con `Retry-After`, mai uno più debole. Il riordino per misura non può ammettere un modello senza prova |

## Non fatto

- `proxy_app` (catch-all, `/health`, `/ready`, `/v1/models`, header), `webui` (28 rotte), `__main__` (CLI): non portati.
- `/v1/rerank` e visione sul chat: **nessuna rotta**. I percorsi ospitati non sono verificati (research 6.2-6.3) e non li invento; servono la prova viva e una chiamata documentata.
- Le due viste del cruscotto (TTFT p50, tasso d'errore): non fatte.
- Nessun ponte con `ov-rotation`/`ov-http`/`ov-probe`: i pezzi non sono ancora cablati.
- Nessuna prova viva.

## Da confermare

- **La forma di `instradamento.json`** (i nomi `tipo`, `livello`, `durata`, `modelli` sono una mia scelta): da confermare con er0s prima di qualsiasi uso.
- Il banco del 6/12 come fixture per `tipo=codice` → Inkling 2 small e `tipo=veloce` → Nemotron 3.5 Super VL: provato solo con nomi dati nel test; la colonna `rust` del banco, che il piano chiede di rileggere prima, non è stata riletta.
- Il token vuoto: come in Python, un token configurato vuoto accetta un token vuoto.

## Librerie

`axum 0.8` (senza feature di default: `json`, `tokio`, `http1`), `tower 0.5` (`util`, solo prove), `subtle`, `sha2`, `http-body-util` (prove). **`tower-http` e `clap`, `rust-embed`, `toml_edit`, `dirs`, `tracing` non sono ancora usate.** `tower-http` sarebbe la 0.6.11 (nella cache locale), non la 0.7 del piano.
`Cargo.lock` da rigenerare su soliso.

## Seguito: il proxy ora è un binario (non compilato)

`ov-app` contiene adesso un percorso completo, scritto ma mai compilato né provato:

| Modulo | Cosa fa |
| --- | --- |
| `config.rs` | cartelle, `keys.json`, token di controllo 0600, endpoint, modello attivo, HTTP/2 e proxy in uscita; stessi file del Python |
| `pool.rs` | pool di chiavi nativo (cooldown, finestra RPM, tetto adattivo, pausa d'account, circuito del modello). **Non è `ov-state`**: quello è un'estensione PyO3 e non si collega a un binario. Mancano Redis, buffer dei log del Python e storico per chiave |
| `upstream.rs` | un invio reqwest per chiave (`Sender`), flusso chat che conferma solo eventi completi |
| `forward.rs` | endpoint (`EndpointBreaker`) → rotazione (`rotation_phase`) → ripiego fornitori; messaggi d'errore come in Python |
| `proxy.rs`, `route.rs` | `/health`, `/ready`, `/v1/models`, `/v1/*`, `/ops/*`, cache embedding, rotte da `instradamento.json` |
| `shims.rs` | `/v1/messages` e `/v1/responses`, in flusso e no, con keepalive durante l'attesa |
| `webui.rs` | pannello (file statici incorporati) e le rotte `/api/*` che non servono opzioni modello né prober |
| `logbuf.rs`, `app.rs`, `main.rs` | log con mascheratura, assemblaggio, comando `openvidia-rs foreground|serve [--port N]` |

### Scelte e lacune dichiarate

- **Niente cambio di modello automatico.** `get_fallback_model` sta in `ov-failover` (PyO3): un circuito aperto risponde 503 con `Retry-After`, come `fallback=off` del Python. Il cambio verso un modello pari o più forte va portato in un crate puro.
- **Niente compattazione** nel percorso della richiesta, **niente** `model_options.json` (interruttore del pensiero): `/api/thinking`, `/api/reasoning-effort`, `/api/fallback` rispondono col valore di default, i POST dicono «not available in this build».
- **`/api/test-model`** e i controlli di strumenti non ci sono: serve il prober di rete.
- **Visione:** `AppState.vision` è un insieme vuoto; finché una prova non lo riempie, `messages` toglie le immagini come oggi.
- **Rotte per tipo:** `x-openvidia-route: tipo:difficoltà:durata` e `x-openvidia-agent` sono una **mia ipotesi** su come un client dichiara il lavoro, e `instradamento.json` è letto dalla cartella di configurazione. Da confermare.
- `setup` e `run` non esistono nel binario; il binario non apre il browser.
- `rerank` e visione sul chat restano senza rotta (percorsi ospitati non verificati).
- `tower-http` e `rust-embed` non servono: i file del pannello entrano con `include_bytes!`.

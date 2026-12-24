# OpenVidia: analisi ablativa e piano SOTA (revisione del 6 dicembre 2026, sera)

> Documento storico. La revisione finale del port Rust è in
> `docs/archive/reports/REVISIONE-ABLATIVA-FINALE-2026-12-09.md`.

Riassunto in italiano semplice:

1. Questa revisione risponde alla richiesta del titolare del 6/12 (20:15): sfruttare al massimo ogni modello NVIDIA. Per ogni parte di OpenVidia dice: cosa succede se la togli, cosa vale, cosa costa, e **tieni / togli / unisci / rifai**. Ogni giudizio ha una prova (file e riga, numeri del banco, log).
2. La parte che vale di più non è il motore di rotazione (già buono), ma la **conoscenza dei modelli**: oggi OpenVidia non sa quale modello del catalogo funziona davvero. Il banco di stasera lo mostra: 3 modelli su 14 del catalogo non rispondono, 3 vanno a tentoni.
3. Tre difetti trovati stasera che la versione del 5/12 non aveva: (a) `/v1/messages` butta via le immagini dicendo «NVIDIA non ha visione», ma nel banco c'è un modello VL; (b) il tetto di richieste appreso è per chiave, non per chiave e modello; (c) il circuito del modello conta come «guasto» anche gli errori 404 e 400, che sono errori di richiesta o di catalogo, non guasti.
4. La parte dopo questa (sezioni 1-7) è l'analisi del 5/12, tenuta com'è: i numeri di righe di quella parte vanno letti come «prima delle ondate 0 e 1».
5. Limite onesto: questa macchina non compila e non lancia Python (regola del mandato). I numeri sono **letti** dal codice e dal banco, non rimisurati.

---

## A. Metodo e limiti

- Codice letto sul ramo `lavoro/rust-sota-analisi` (da `origin/main` `e195d00`, con le ondate Rust 0 e 1 fuse). Numeri di riga dal tree in questo ramo.
- Banco: `docs/validation-results/banco-partenza-2026-12-06.md` e `.json` sul ramo `lavoro/banco-partenza` (commit `ae65d33`). Un solo giro, temperatura 0, 6 compiti per modello, 12,3 minuti. **È un punto di partenza, non una classifica** (lo dice il banco stesso).
- Ricerca: `docs/rust/research/` (vedi sotto). Dove la fonte primaria manca, il testo dice «non verificato».
- Non ho compilato, non ho lanciato Python né chiamate vive. Nessun numero qui è stato rimisurato stasera.

## B. Cosa ci dice il banco sull'architettura (le prove)

Dal JSON del banco (`results[].tasks[]`):

| Fatto | Prova | Cosa ne segue |
| --- | --- | --- |
| 3 modelli su 14 non rispondono mai: `google/gemma-3-12b-it` e `nvidia/cosmos-reason2-8b` danno 404, `mistralai/mistral-large-4-1t-a52b` dà 400 | Primo e secondo compito di ciascuno: 404 in 0,2-0,4 s; Mistral 400 in 29,7-39,8 s | Il catalogo (`catalog.py`) dice «esiste», il servizio dice «no». Serve una prova automatica per modello, non la presenza nel catalogo (lo dice già `AGENTS.md`: «catalog presence alone proves none of them») |
| Dopo i primi errori, gli stessi tre danno 503 in 0,0 s | Compiti `rust`...`strumenti` di gemma, cosmos, mistral: `s` = 0.0, errore 503 | Coerente con il circuito del modello **locale**: si apre dopo 3 guasti (`proxy_state.py:269`, `CIRCUIT_OPEN_AFTER = 3`) e `proxy_app.py:851` risponde 503 subito. Il JSON non salva il corpo della risposta, quindi è un'inferenza, **non una prova**. Va rifatto salvando il corpo |
| Il 503 di Kimi invece arriva dopo 15,2 s | `kimi-k3.1-pro`: sql, rust, italiano, strumenti, tutti `s` = 15.2-15.3 | Questo è un 503 vero dal lato NVIDIA (ci ha provato). Il banco li tratta come lo stesso errore: non lo sono |
| Tutti i Nemotron falliscono `rust` con 6-7 token | super-vl 6, nano-omni 7, ultra 6, lightning 6, bolt 6, laguna 6 | Cinque modelli di famiglie diverse sbagliano allo stesso modo con risposta cortissima: sospetto sul **compito** (risposta attesa `117-9`, forma del controllo), non sui modelli. Prima di usare questa colonna per instradare, va riletta la risposta grezza (non salvata nel JSON) |
| `step-5-preview` fallisce `python` con 2000 token | `tok` = 2000, `pass` = false | Il banco imposta `max_tokens=1500` o 2000 (`scripts/banco_partenza.py`, righe 106-115 sul ramo): un modello che ragiona finisce i token prima di rispondere. Serve conoscere l'**uscita massima vera** e se il ragionamento si può spegnere |
| Tempi: Nemotron 3.5 Super VL 7 s totali, Inkling 2 small 113 s, step-5 376 s, minimax 683 s | Somma dei `s` per modello | La velocità cambia di 100 volte tra modelli «buoni». Misurarla in continuo vale più di una classifica statica |
| 60 richieste insieme riescono tutte (2,3 s a metà) | `concurrency`: Ultra 60/60 p50 2,3 s, Inkling 60/60 p50 2,3 s | Il collo di bottiglia non è il proxy. Ma attenzione: 60 richieste «ok» da poche decine di token provano il parallelismo, non i **tetti per chiave** (30 chiavi × 28 = 840 richieste al minuto: `proxy_state.py:33`) |
| Il banco gira con 14 modelli in parallelo e chiama il proxy | `minutes: 12.3` | Il banco **già** ottiene gran parte di quello che serve per l'instradamento; manca solo scrivere il risultato dove il proxy lo legge |

## C. Parte per parte: tieni / togli / unisci / rifai

Legenda dei costi: **S** = una sessione o meno, **M** = 2-3, **L** = oltre 3 (sessioni d'agente).

### C.1 Motore di rotazione (`_rotation_phase`, `proxy_state.py`)

- **Se la togli:** niente chiavi: un'unica chiave da 28-40 richieste/min al posto di 840.
- **Cosa vale:** è la ragione d'essere del prodotto. Costanti documentate: tetto 28 su 40 (`proxy_state.py:33`), finestra 60 s (`:34`), 429 dimezza il tetto di quella chiave con minimo 14 (`:57-58`), recupero +10 al successo (`:59`), pausa globale se 3 chiavi diverse danno 429 in 10 s (`:73-75`).
- **Cosa costa:** `_rotation_phase` sta in `responses_shim.py:209`, un file di 1563 righe che è anche un traduttore di protocollo; `proxy_app` e `anthropic_shim` lo importano da lì.
- **Difetto nuovo:** il tetto appreso vive nel tracker di ogni chiave (`proxy_state.py:151-154`), non per chiave **e modello**. NVIDIA dichiara 40 richieste al minuto per account sul gratuito (fonte della comunità, vedi ricerca, non documentazione ufficiale), ma non dice se il tetto è per modello: **non verificato**. Se è per modello, 30 chiavi × più modelli valgono molto più di 840.
- **Verdetto: TIENI la logica, RIFAI la forma.** Estrarre in `ov-rotation` (già nel piano, ondata 3). Aggiungere la scala «chiave × modello» al tracker (ondata 3, vedi sezione nuova del piano). Costo: M.

### C.2 Circuito del modello e ripiego onesto (`failover.py`, `proxy_state.py:265-303`)

- **Se la togli:** o un modello debole risponde in silenzio al posto di uno forte, o l'errore arriva senza `Retry-After`.
- **Cosa vale:** regola di prodotto (PR #20), 241 righe, pura, 29 prove. Da non toccare.
- **Cosa costa:** il circuito è per modello e globale (3 guasti, reset 120 s: `proxy_state.py:269-271`). Il banco mostra che 404 e 400 contano come guasti: tre richieste sbagliate aprono il circuito per due minuti. Un 404 è un modello non servito (dato di catalogo), un 400 è una richiesta rifiutata: non dicono che il modello sia «giù».
- **Verdetto: TIENI la politica, RIFAI il conteggio.** Separare guasto (5xx, timeout, rete) da «non servito» (404) e da «richiesta rifiutata» (400/422): il primo apre il circuito, il secondo toglie il modello dal catalogo vivo (sezione nuova del piano, punto 2), il terzo non conta. Costo: S (ondata 3, dentro la tassonomia dei guasti).

### C.3 Compattazione (`compaction.py`, 905 righe)

- **Se la togli:** le conversazioni lunghe di OpenCode/Claude Code/Codex finiscono in errore di contesto; spariscono limiti appresi, riassunto a rotazione, scadenza in linea di 6 s (`compaction.py:83`) e potatura di ripiego.
- **Cosa vale:** protegge i client agente, che sono l'uso reale. 108 funzioni di prova nei file che la toccano.
- **Cosa costa:** il bilancio per modello è una tabella a mano più un file di limiti appresi (`compaction.py:104-216`). Il banco non ha misurato il contesto vero: oggi nessuno sa se il numero in tabella è quello del servizio.
- **Verdetto: TIENI, SPLIT in due.** Parte pura (accoppiamento chiamate, potatura, conti: `_orphan_free` `:516`, `_safe_cut` `:540`, `_trim` `:549`) in Rust presto; riassunto in rete dopo la rotazione. Il **contesto vero** passa dalla prova automatica (sezione nuova, punto 1), che sostituisce la tabella a mano. Costo: L (come da piano).

### C.4 Grafo (`graph_engine.py`, 466 righe)

- **Se lo togli:** sparisce la libreria Python `Hub`/`run_agent`/`generate_and_verify`. Il proxy non cambia.
- **Cosa vale per la richiesta di stasera:** nulla. Non serve a usare meglio i modelli NVIDIA e nessun client lo chiama attraverso il proxy.
- **Cosa costa:** `openvidia/__init__.py:10` lo importa subito, quindi ogni `import openvidia` lo carica; l'orchestrazione è un'altra superficie da mantenere. `psutil` è dichiarato (`pyproject.toml:11`) ma non importato.
- **Verdetto: TOGLI dal binario, TIENI come pacchetto separato.** Togliere l'import da `__init__` e `psutil`. Costo: S. Non va in Rust.

### C.5 Validazione (`model_validation.py` 141, `soak.py` 390, `validate_models.py` 202)

- **Se la togli:** non c'è più la prova «tested tools» (streaming, chiamata forzata, ritorno del risultato, valida 6 ore: `model_validation.py:14`, massimo 200 modelli `:15`), e il ripiego non sa più quali modelli hanno prova.
- **Cosa vale:** è l'unico pezzo che oggi produce **prove**, ed è esattamente ciò che la richiesta del titolare chiede di estendere.
- **Cosa costa:** la prova è manuale (bottone «Check tools»), copre solo gli strumenti, non misura contesto, uscita massima, visione, velocità; `ProbeError` è definito in un tool di resistenza (`soak.py`) ma usato come tipo comune; il banco di stasera è uno script a parte (`scripts/banco_partenza.py`) che non scrive in `model-validation.json`.
- **Verdetto: UNISCI e RIFAI.** Un solo «prober» (`ov-probe`) che fa: risposta, streaming, strumenti, contesto vero, uscita massima, visione, velocità; scrive in `model-validation.json` con scadenza. Il banco dei compiti veri diventa un secondo livello sopra, che scrive la qualità per tipo di lavoro. Costo: L (ondate 2 e 6 riviste: vedi piano).

### C.6 Catalogo (`catalog.py`, 310 righe)

- **Se lo togli:** `/v1/models` resta l'elenco dell'API, senza date ufficiali Build né «Recent».
- **Cosa vale:** il catalogo dice che un modello esiste, **non che funziona** (banco: 3 modelli su 14 inesistenti nel servizio).
- **Cosa costa:** scraping di una pagina Next.js (`catalog.py:22` fonte, `:157` filtro sull'URL del server): fragile, ma fuori dal percorso della richiesta (scadenza 6 s).
- **Verdetto: TIENI come fonte di *candidati*, UNISCI col prober.** Un modello entra nel catalogo vivo solo dopo la prova. Costo: S.

### C.7 Aggiornamento (`updater.py`, 381 righe)

- **Se lo togli:** niente controllo/installazione di wheel dal programma.
- **Cosa vale per il titolare:** basso; non migliora i modelli.
- **Cosa costa:** una logica di installazione a stadi che non si applica a un binario (`updater.py:45` cartella runtime, `:73` scarica release).
- **Verdetto: TOGLI al momento del taglio** (sostituito da `cargo-dist`, come da piano). Non investire in Rust qui. Costo: S.

### C.8 Cruscotto (`webui.py` 606 + `web/` 1479 righe)

- **Se lo togli:** niente interfaccia, niente «Tested tools», niente log; il proxy funziona.
- **Cosa vale:** mostra la prova e dà i bottoni di controllo; con il catalogo vivo diventa la vista di «quale modello è sano e quanto è veloce».
- **Cosa costa:** 28 rotte `/api/*`; legge stato privato (`state._key_states`).
- **Verdetto: TIENI i byte, RIFAI le rotte.** Ondata 5 com'è; aggiungere due viste (sanità per modello con TTFT/errori/429, stato per chiave×modello) che leggono la misura in continuo. Costo: M.

### C.9 I tre protocolli (`proxy_app` chat, `responses_shim`, `anthropic_shim`)

- **Se li togli:** OpenCode, Codex e Claude Code non si collegano.
- **Cosa vale:** sono i tre client veri.
- **Cosa costa:** tre relay SSE diversi (`proxy_app.py:89` a byte, `responses_shim.py:1234` a righe con keepalive, `anthropic_shim.py:312` a righe senza keepalive).
- **Difetto nuovo che limita lo «sfruttare ogni modello»:** `anthropic_shim.py:129-132` sostituisce le immagini con «[image omitted: the model does not support vision]» e `:607` lo scrive nel log. Ma `nvidia/nemotron-3.5-super-vl-120b-a12b` è nel catalogo del banco e il suo nome dice VL. Capacità visiva non provata dal banco (non c'era un compito di visione): **non verificato**, ma il codice la nega a priori.
- **Verdetto: UNISCI i relay in uno, RIFAI la visione.** Un solo relay (ondata 4); l'adattatore Messages passa le immagini ai modelli che la prova ha segnato come «visione: sì» e le toglie con avviso solo agli altri. Costo: L + S.

### C.10 Redis (`redis_sync.py`, 93 righe)

- **Se lo togli:** sparisce la sincronizzazione multi-nodo di raffreddamenti e circuiti; un solo nodo non cambia (`proxy_app.py:442`).
- **Cosa vale:** il prodotto è un proxy **locale** per un solo utente: il caso d'uso non c'è. Nessuna prova di uso reale nei log o nel banco.
- **Cosa costa:** dipendenza opzionale `redis`; nell'ondata 1 è stato portato solo la parte pura.
- **Verdetto: TOGLI dal percorso principale** (lasciare la parte pura già portata dietro la feature, non portare il client di rete finché nessuno lo chiede). Risparmia la libreria `redis` dalla tabella delle dipendenze. Costo: nessuno (anzi, risparmio).

### C.11 Cache degli embedding (`embedding_cache.py`, 69 righe)

- **Se la togli:** gli embedding identici consumano richieste (28/min/chiave); nessun errore.
- **Cosa vale:** chiave `sha256(modello ␟ input)` con TTL 300 s e 1000 voci (`embedding_cache.py:15-30`): ottima per er0s e Kepler che rifanno gli stessi embedding. Ogni colpo risparmia una richiesta.
- **Cosa costa:** in memoria, si perde al riavvio; nessuna misura di colpi in produzione che io possa citare (il contatore esiste: `proxy_app.py:1160`, ma non ho il suo valore, **non verificato**).
- **Verdetto: TIENI** (già portata nell'ondata 1). Con gli endpoint embedding/rerank per er0s (sezione nuova) varrà di più. Se i colpi risultano bassi, nessun costo perso. Costo: nessuno.

### C.12 Il resto, in breve

| Parte | Verdetto | Prova |
| --- | --- | --- |
| `config.py` + `safe_file.py` | TIENI (già in Rust, ondata 0) | contratto dei file; `lock_path()` `config.py:271`, zero chiamanti |
| `model_profiles.py` | TIENI, ma i valori vanno **misurati**, non indovinati | il banco mostra tempi da 0,2 s a 150 s di attesa scaduta (`timed out` 150,1 s per minimax e glm) |
| `upstream_router.py` / `provider_fallback.py` | TIENI, ondata 2 com'è | già nel piano |
| `_upstream_utils.py` | TIENI, come campo (14 invii insieme: `_upstream_utils.py:18`) | 60 richieste insieme passano, ma con 14 invii alla volta il tempo include la coda: da verificare |
| `server_manager.py`, `__main__.py` | TIENI | vita del servizio |
| `scripts/banco_partenza.py` | **UNISCI** al prober dopo il primo ciclo | oggi è fuori dal proxy |

## D. Classifica di valore e costo (per la richiesta del titolare)

| Posto | Parte | Valore per «ogni modello al massimo» | Costo |
| ---: | --- | --- | --- |
| 1 | Prober unico + catalogo vivo | altissimo: toglie i 3 modelli rotti, mette i nuovi | L |
| 2 | Misura continua (TTFT, errori, 429) per modello e chiave | alto: dà dati al punto 3 | M |
| 3 | Instradamento da banco (`instradamento.json`) | alto: manda ogni lavoro al modello che lo fa | M |
| 4 | Tetti per chiave × modello | medio-alto: può moltiplicare i 840/min (da verificare) | M |
| 5 | Endpoint embedding/rerank/visione | medio: serve er0s e Kepler | M |
| 6 | Un solo relay SSE | medio: affidabilità, non capacità | L |
| 7 | Togliere graph, redis, aggiornatore dal binario | basso valore, risparmio di costo | S |

## E. Cosa non so (non verificato)

- Se il tetto di 40 richieste al minuto è per account, per chiave o per modello. Le fonti sono post di forum, non documentazione ufficiale (`docs/rust/research/nvidia-free-tier-2026-12.md`).
- Se `GET /v1/models` del servizio ospitato dà contesto o uscita massima: la ricerca non ha trovato lo schema ospitato (solo quello dei contenitori locali, senza questi campi).
- Quali modelli NVIDIA siano «nuovi del mese»: nessuna fonte di dicembre 2026 trovata.
- Il vero testo di `instradamento.json` e della decisione 0065 di er0s: non sono in questo repo. Il piano usa solo la forma data dal mandato (rotte tipo × livello × durata) e lo marca da confermare.
- Perché i Nemotron falliscono tutti `rust` con 6 token (vedi B).

---

# Parte 1 (archivio): analisi ablativa del 5 dicembre 2026

*Quanto segue è l'analisi del 5/12 senza modifiche, prima delle ondate Rust 0 e 1. Le righe dei file Python citate possono essere cambiate.*

## OpenVidia — ablative analysis for a Rust port (December 2026)

Riassunto in italiano:

1. OpenVidia è 10.339 righe Python, 33 file di test e 447 test: un proxy locale multi-chiave per NVIDIA NIM con dashboard, non un semplice inoltro HTTP.
2. Togliendo il server resta poco; togliendo stato, rotazione, compaction o `failover.py` il prodotto perde una funzione vera. `failover.py` è nuovo, puro e già coperto da 29 test: è il primo pezzo da portare.
3. I difetti da non copiare sono tre relay SSE diversi, `responses_shim` che fa anche da motore di rotazione, due funzioni morte e una tabella del README che non descrive più il codice.
4. Le pratiche di dicembre 2026 indicano axum 0.8.9 su hyper 1.13, reqwest 0.13, SSE con cancellazione e backpressure, systemd hardening, `rust-embed`, `cargo-dist` con attestazioni.
5. Da OmniRoute si prendono classificazione degli errori, tre strati di breaker e `p2c`/LKGP; non si prendono le 22 strategie, la coda persistente, fusion/pipeline né il bandit.

---

## 1. Scope, evidence, method

- Repository: `autcir/openvidia`, branch `lavoro/rust-analisi`, merged with `origin/main` at
  `21c7d45` ("Make fallback honest...", PR #20), 5 December 2026.
- Static analysis: `rust-anything analyze .` (output in `docs/rust/ANALYZE.md`) and
  `rust-anything analyze . --whole-app --json` (output in
  `docs/rust/ANALYZE-WHOLE-APP.json`). No compilation and no live inference were run.
- Size, measured with `wc -l` on the merged tree: 23 Python modules in `openvidia/` =
  10,339 file lines, 3 scripts = 408 lines, 33 test files = 8,288 lines and 447 test
  functions, dashboard text assets = 1,479 lines plus 392 KB of images.
- `rust-anything` sees 27 source files and 9,409 code lines (it excludes blanks and
  comments), and marks `openvidia/` "blocked" only because FastAPI/Starlette have no
  Rust equivalent. That is a framework verdict, not a product verdict: the HTTP surface
  is small and reproducible, and the whole-app report recommends reimplementing only
  what the app uses.
- Ablation verdicts used below: **port now** (needed for parity), **port later**
  (product feature, not on the critical path), **replace** (the mechanism does not
  survive the language change), **keep Python** (separate tool/library), **delete**
  (dead or test-only code).

## 2. What the product is, in porting terms

One process exposes five surfaces:

1. `/v1/*` catch-all proxy to NVIDIA NIM (chat/completions, embeddings, and any other
   OpenAI-compatible path), unauthenticated by design.
2. `/v1/responses` (Codex) and `/v1/messages` (Claude Code) protocol translators.
3. The dashboard: static HTML/JS/CSS plus 28 `/api/*` routes for keys, presets, model
   options, logs, health and test-model.
4. Control-plane routes: `/health`, `/ready`, `/ops/keys`, `/ops/health`, protected by
   a token plus Origin/Host checks.
5. Optional surfaces: Redis sync, multi-endpoint routing, free-tier provider fallback,
   the Python graph library, and the desktop window.

The product's real contract is not only the routes; it is also the files and headers
that clients and the dashboard already use (section 5). A Rust rewrite that changes
them is not a port.

The 5 December change (PR #20) added `openvidia/failover.py` (241 lines, 29 tests):
honest model failover with quality classes, `fallback_to` lists, visible swap headers,
a JSONL audit log, and `503` + `Retry-After` when no equal-or-stronger target exists.
This is the newest product rule and must be preserved exactly.

## 3. Module-by-module ablation

Line counts are file lines. "Tests" means test functions in files that import the module
(overlapping: one test file can cover several modules); the dedicated suite is named
where one exists. The full inventory is in Appendix A.

| Module | Lines | Real importers | Tests (files/functions) | Verdict |
| --- | ---: | --- | ---: | --- |
| `proxy_app` | 1155 | `server_manager`, `webui`, shims, `compaction` | 12 / 162 | port now |
| `proxy_state` | 1040 | 6 modules, 19 test files | 19 / 301 | port now |
| `responses_shim` | 1574 | `proxy_app`, `anthropic_shim`, `compaction` | 5 / 83 | port now, split first |
| `anthropic_shim` | 714 | `proxy_app` | 1 / 13 | port later |
| `compaction` | 905 | `proxy_app`, `responses_shim`, `anthropic_shim` | 3 / 108 | port now, split |
| `failover` | 241 | `proxy_app`, `responses_shim` | 2 / 34 | port now |
| `catalog` | 323 | `proxy_app` | 1 / 11 | port now, optional |
| `config` | 509 | 12 modules | 10 / 181 | port now |
| `model_profiles` | 278 | `responses_shim`, `soak` | 2 / 22 | port now |
| `model_validation` | 141 | `failover`, `proxy_app` | 1 / 8 | port now |
| `__main__` | 759 | console script only | 4 / 53 | port now, split |
| `webui` | 606 | `proxy_app`, `__main__` | 2 / 13 | port now |
| `server_manager` | 118 | `__main__` | 1 / 11 | port now |
| `updater` | 381 | `__main__` | 1 / 10 | replace |
| `soak` | 390 | `model_validation`, `proxy_app`, `validate_models` | 2 / 23 | split, port later |
| `graph_engine` | 466 | `__init__` only | 1 / 10 | keep Python |
| `redis_sync` | 93 | `proxy_app` | 1 / 12 | port later |
| `provider_fallback` | 107 | `proxy_app` | 2 / 28 | port later |
| `upstream_router` | 50 | `proxy_app` | 3 / 43 | port now |
| `embedding_cache` | 69 | `proxy_app` | 1 / 12 | port now |
| `safe_file` | 100 | `__main__`, `config` | 1 / 8 | port now |
| `_upstream_utils` | 61 | `responses_shim`, `compaction` | 0 / 0 | port now, redesign |
| `validate_models` | 202 | none (CLI) | 1 / 7 | keep Python for now |
| `__init__` | 30 | none in repo | 0 / 0 | keep Python |
| `web/` assets | 1479 | `webui` | 3 / 12 | keep as assets |
| `scripts/` | 408 | CI and docs | 1 / 11 | keep Python for now |

### 3.1 Core request path

#### `proxy_app.py` — 1,155 lines

- **If removed:** there is no HTTP server, no catch-all proxy, no key rotation entry, no
  control middleware, no `/health`/`/ready`, no `/v1/models`, no provider fallback.
- **Real callers:** `server_manager.create_app`, `webui.attach_webui`; `responses_shim`,
  `anthropic_shim` and `compaction` import constants and helpers from it, which is a
  circular dependency kept alive by `_upstream_utils`.
- **Dead/duplicate:** the byte-level SSE commit in `_chat_stream_bytes` duplicates the
  line-level loops in `responses_shim` and `anthropic_shim`; header stripping and model
  alias resolution live only here and must become shared middleware/helpers.
- **Tests:** 12 files, 162 functions (overlapping). The important ones are
  `test_proxy.py` (62), `test_rotation.py` (27), `test_security.py` (37),
  `test_downstream_cancellation.py` (6), `test_lifecycle.py` (11).
- **Risk:** very high. This is the product. Port it as a thin axum front door that
  delegates to libraries, not as a 1,155-line handler.
- **Verdict:** port now; the routing/rotation core moves out first.

#### `proxy_state.py` — 1,040 lines

- **If removed:** no key pool, no cooldowns, no sliding-window RPM, no per-key/per-model
  health, no circuit breaker, no scores, no stats, no log fan-out. Rotation stops.
- **Real callers:** `proxy_app`, `responses_shim`, `anthropic_shim`, `webui`,
  `server_manager`, `__main__`; 19 test files.
- **Dead/duplicate:** `ProxyStats` and `KeyModelHealth` overlap on key usage; the
  per-key x per-model score and the global model score are separate by design. No dead
  public top-level function found (only methods exercised through tests).
- **Tests:** 19 files, 301 functions (overlapping). Dedicated: `test_proxy.py` (62),
  `test_rotation.py` (27), `test_state_hygiene.py` (15), `test_delivery.py` (12).
- **Risk:** very high, but the module is pure in-memory logic. It is the best first
  "hard" port because its tests can run without network or FastAPI.
- **Verdict:** port now; keep every constant and status mapping identical, then add
  new behavior only behind tests.

#### `responses_shim.py` — 1,574 lines

- **If removed:** `/v1/responses` (Codex) disappears, and so does `_rotation_phase`, the
  engine used by the chat catch-all and by the Anthropic shim. Removing it breaks all
  three inference paths unless rotation is extracted first.
- **Real callers:** `proxy_app` (8 names), `anthropic_shim` (`_rotation_phase`,
  `_live_pool_snapshot`, `_sanitize_chat_messages`, `_sse_event`, `_failure_message`,
  `_retry_headers`, constants), `compaction` (helpers); 5 test files.
- **Dead/duplicate:** three SSE strategies in one codebase: byte-oriented commit for
  chat, line-oriented with keepalive for responses, line-oriented without keepalive for
  messages. `_keepalive_until` and `_aiter_lines_keepalive` are two implementations of
  the same idea. Rotation and protocol translation are in the same module.
- **Tests:** 5 files, 83 functions; the rotation behavior is also covered by
  `test_failover.py` (29) and `test_model_adaptation.py` (5).
- **Risk:** very high. Split into `rotation` (attempts, status policy, pool snapshot,
  failover trigger) and `responses_protocol` (translation, SSE) before porting.
- **Verdict:** port now, after the split.

#### `anthropic_shim.py` — 714 lines

- **If removed:** Claude Code cannot point `ANTHROPIC_BASE_URL` at the proxy; the rest of
  the product is unaffected.
- **Real callers:** `proxy_app` only; 1 test file.
- **Dead/duplicate:** own line-based SSE loop, no keepalive (unlike responses), own
  tool-block translation. It duplicates the "stream chat chunks and translate" pattern.
- **Tests:** `test_anthropic_stream.py` (13 functions).
- **Risk:** medium-high: tool blocks, `content_block_stop`, usage-only chunks and
  message IDs are easy to get subtly wrong. The missing keepalive is a real gap for slow
  models and should be fixed during the port, not preserved.
- **Verdict:** port later (after responses), reusing the shared SSE relay.

#### `compaction.py` — 905 lines

- **If removed:** long histories hit context overflow; learned context windows, rolling
  summaries, the 6 s inline deadline and the trim fallback disappear.
- **Real callers:** all three inference paths (`proxy_app`, `responses_shim`,
  `anthropic_shim`); 3 test files.
- **Dead/duplicate:** two strategies (summary and trim) plus background jobs; learned
  limits in a module global plus JSON file. Some token estimation is duplicated with
  `model_profiles` and `config`.
- **Tests:** `test_compaction_cache.py` (31), `test_compaction_pairing.py` (15), plus
  `test_proxy.py`; 108 functions in touching files.
- **Risk:** high. Tool-call pairing, the "summary boundary moves only when needed"
  invariant, the inline deadline and detached summarize jobs are behavior, not
  implementation detail.
- **Verdict:** port now for the pure parts (pairing, trim, budget math, learned limits);
  port the network summarize step after rotation is stable.

#### `failover.py` — 241 lines (new, PR #20)

- **If removed:** a circuit-open or queued model is either silently replaced by a weaker
  model or fails without `Retry-After`; the honest-fallback product rule disappears.
- **Real callers:** `proxy_app`, `responses_shim`; 2 test files.
- **Dead/duplicate:** none. `get_fallback_model` moved here from the old shim; the
  module is cohesive and pure (config + validation + state lookups, no HTTP).
- **Tests:** 29 dedicated tests in `test_failover.py`, plus 5 in
  `test_model_adaptation.py`; 34 in touching files.
- **Risk:** low-medium: pure rules, but the quality-class table and the "unknown is never
  swapped" rule are product policy and must be pinned by recorded cases.
- **Verdict:** port now, in wave 0. It is the cleanest unit in the repo.

#### `_upstream_utils.py` — 61 lines

- **If removed:** no global upstream semaphore (14) and no `ResourceExhausted`/queue-timeout
  detection; a busy worker pool is misread as a bad key.
- **Real callers:** `responses_shim`, `compaction`.
- **Dead/duplicate:** a module-global singleton (`_upstream_sem`) exists only to break an
  import cycle. In Rust it becomes an `Arc<Semaphore>` field on the app state.
- **Tests:** none directly; covered through rotation/proxy tests.
- **Risk:** low-medium: a wrong semaphore changes throughput and 429 rates.
- **Verdict:** port now, as an explicit field, not a global.

#### `model_profiles.py` — 278 lines

- **If removed:** per-model read timeouts collapse to the global 180 s, keepalive
  intervals and the 529 retry policy disappear, and Mistral tool-choice normalization is
  lost. The proxy still runs; slow reasoning models and tool loops regress.
- **Real callers:** `responses_shim`, `soak`; 2 test files.
- **Dead/duplicate:** family rules overlap with `catalog` model IDs and `compaction`
  context windows; the profile table is the single source for timeouts and retries.
- **Tests:** `test_model_profiles.py` (17), `test_model_adaptation.py` (5).
- **Risk:** low-medium, pure. Real risk is turning measured behavior into guesses.
- **Verdict:** port now, wave 0.

#### `upstream_router.py` — 50 lines

- **If removed:** one upstream host only; a host outage is retried forever, and the 60 s
  blacklist disappears.
- **Real callers:** `proxy_app`; 3 test files.
- **Dead/duplicate:** trivial; the blacklist is a single dictionary.
- **Tests:** 43 functions in touching files (mostly `test_failover.py`, which exercises
  endpoint selection through the app).
- **Risk:** low, but endpoint health interacts with failover and queue deadlines.
- **Verdict:** port now; upgrade to a four-state breaker (section 6.3).

#### `embedding_cache.py` — 69 lines

- **If removed:** repeated identical embedding requests burn RPM; no correctness loss.
- **Real callers:** `proxy_app`; 1 test file.
- **Dead/duplicate:** small TTL cache; canonical key uses `sha256(model + separator +
  JSON(inputs))`.
- **Tests:** 12 functions in `test_delivery.py` (shared with three other modules).
- **Risk:** low.
- **Verdict:** port now, wave 1.

#### `provider_fallback.py` — 107 lines

- **If removed:** when every NVIDIA key is exhausted, requests return `503` instead of
  trying a configured OpenAI-compatible provider.
- **Real callers:** `proxy_app`; 2 test files.
- **Dead/duplicate:** config loader, payload rewrite, env-key resolution. The "never
  retry after output" rule lives in the caller.
- **Tests:** `test_provider_failover.py` (16), `test_soak.py` (15), plus
  `test_delivery.py` (12).
- **Risk:** medium: streaming and the no-output-before-retry rule.
- **Verdict:** port later, after the core chat path.

### 3.2 Context, metadata and evidence

#### `catalog.py` — 323 lines

- **If removed:** `/v1/models` still returns the upstream list, but without NVIDIA Build
  metadata, official update dates, cached last-known-good data and dashboard "Recent".
- **Real callers:** `proxy_app` only; 1 test file.
- **Dead/duplicate:** `enrich_models` and its `WeakKeyDictionary` cache are used only by
  `tests/test_catalog.py`; production calls `BuildCatalog.enrich` directly. Two paths
  for the same result.
- **Tests:** `test_catalog.py` (11); catalog routes are also covered by
  `test_catalog_route.py` (1) and the CI monitor (11).
- **Risk:** medium: HTML/Next-Flight scraping is brittle and must never break `/v1/models`
  (the 6 s deadline already enforces that).
- **Verdict:** port now, but keep it off the request critical path; fixture-test the
  parser and delete the test-only helper.

#### `model_validation.py` — 141 lines

- **If removed:** fallback can still use starred presets, but not "models with passing
  tool evidence"; the dashboard loses expiring evidence and `/api/model-health` loses
  data.
- **Real callers:** `failover`, `proxy_app`; 1 test file.
- **Dead/duplicate:** TTL 6 h, max 200 models; separate from the soak report, but reads
  the same probe outcomes.
- **Tests:** `test_model_validation.py` (8).
- **Risk:** low.
- **Verdict:** port now, wave 1.

#### `soak.py` — 390 lines

- **If removed:** no endurance probe, and — important — `ProbeError`, `probe` and
  `loopback_url` disappear, breaking `model_validation`, `validate_models` and the
  dashboard `/api/validate-model`.
- **Real callers:** `model_validation` (`ProbeError`), `proxy_app` (`probe`),
  `validate_models`; 2 test files.
- **Dead/duplicate:** protocol checks and report writing overlap with
  `validate_models`; `ProbeError` is defined in an endurance CLI but used as a shared
  error type. Bad layering.
- **Tests:** `test_soak.py` (15), `test_validation.py` (8), `test_validate_models.py`
  (7).
- **Risk:** medium: the probe contract (stream, tool call, tool result) is the evidence
  behind "tested tools".
- **Verdict:** split the probe core into a validation crate now; port the endurance CLI
  later.

#### `validate_models.py` — 202 lines

- **If removed:** no opt-in CLI to test selected model IDs; the dashboard test-model
  route still works through `soak.probe`.
- **Real callers:** none in the package (console/module CLI); 1 test file.
- **Dead/duplicate:** report writing duplicates parts of `soak`.
- **Tests:** `test_validate_models.py` (7).
- **Risk:** low.
- **Verdict:** keep Python during coexistence, port last if the single-language goal
  requires it.

### 3.3 Surface, lifecycle and tools

#### `config.py` — 509 lines

- **If removed:** no config directory, keys, presets, model options, timeouts, control
  token, endpoints, Redis URL or data directory. The product cannot start.
- **Real callers:** 12 modules. **No dedicated `test_config.py`**: it is covered through
  10 files and 181 functions.
- **Dead/duplicate:** `lock_path()` has zero references (dead); `mask_key` is duplicated
  by inline redaction in `/ops/keys` and the dashboard.
- **Tests:** 10 files, 181 functions (overlapping). The strongest are
  `test_security.py` (37), `test_proxy.py` (62), `test_failover.py` (29).
- **Risk:** high, because the JSON files are the compatibility contract. A wrong default
  changes behavior silently.
- **Verdict:** port now, wave 0, with golden-file tests for every config file and env var.

#### `safe_file.py` — 100 lines

- **If removed:** no timestamped backups before editing `opencode.json`/`jcode/config.toml`;
  `config.atomic_write` still protects writes, but a bad merge has no rollback.
- **Real callers:** `__main__`, `config`; 1 test file.
- **Dead/duplicate:** microsecond timestamps and 5-backup rotation; small and testable.
- **Tests:** 8 functions in `test_validation.py`.
- **Risk:** low.
- **Verdict:** port now, wave 0/1.

#### `server_manager.py` — 118 lines

- **If removed:** no dual-stack loopback listener, no start/stop/restart event, no way
  for the CLI to own the server.
- **Real callers:** `__main__`; 1 test file.
- **Dead/duplicate:** wraps two uvicorn servers (IPv4 + IPv6). In Rust: two
  `tokio::net::TcpListener`s or one per family, with one `axum::serve` each and a shared
  graceful-shutdown token.
- **Tests:** `test_lifecycle.py` (11).
- **Risk:** medium: IPv6 best-effort, port conflicts, graceful shutdown and in-flight
  requests.
- **Verdict:** port now, wave 1/2.

#### `webui.py` — 606 lines

- **If removed:** no dashboard, no 28 management routes, no log SSE, no test-model; the
  proxy still serves `/v1`, `/health`, `/ready`.
- **Real callers:** `proxy_app`, `__main__`; 2 test files.
- **Dead/duplicate:** static routes for five files duplicate a generic static handler;
  `/api/status` and `/api/stats` overlap; the module reads private `state._key_states`.
- **Tests:** `test_dashboard_probe.py` (8), `test_log_events.py` (5), plus
  `test_dashboard.py` (1) and `test_packaging.py` (8).
- **Risk:** medium: the JSON shape is consumed by `main.js` and the tests; a field rename
  breaks the dashboard silently.
- **Verdict:** port now: read routes in wave 1, mutators and test-model in wave 2.
  Serve the existing JS/CSS unchanged.

#### `__main__.py` — 759 lines

- **If removed:** no console entry point, no `setup`, no `run`, no desktop launcher, no
  service attach; the package can still be imported.
- **Real callers:** `pyproject.toml` console script; 4 test files.
- **Dead/duplicate:** three liveness helpers (`_proxy_is_serving`, `_proxy_is_up`,
  `_port_is_open`); setup logic for opencode, Jcode and Codex lives here.
- **Tests:** `test_cli.py` (31), `test_lifecycle.py` (11), `test_packaging.py` (8),
  `test_tray.py` (3); 53 in touching files.
- **Risk:** medium: setup edits user files and must not clobber them; backups and atomic
  writes are part of the contract.
- **Verdict:** port now, split into CLI commands; desktop shell is a separate decision.

#### `updater.py` — 381 lines

- **If removed:** no in-app wheel update check/install/rollback. For a Rust binary this
  mechanism is wrong: it downloads Python wheels into an isolated runtime.
- **Real callers:** `__main__`; 1 test file.
- **Dead/duplicate:** release manifest, 20 MiB wheel cap, 24 h check thread, staged
  install and rollback. None of it applies to a static binary.
- **Tests:** `test_updater.py` (10), `test_packaging.py` (8).
- **Risk:** high if ported line-by-line; low if replaced.
- **Verdict:** replace, do not port. Use `cargo-dist` artifacts, checksums and GitHub
  attestations; keep a documented rollback by installing the previous release.

#### `graph_engine.py` — 466 lines

- **If removed:** the public Python library API (`Hub`, `run_agent`,
  `generate_and_verify`, `graph_tools`) disappears; the proxy is unaffected.
- **Real callers:** `__init__.py` only; 1 test file.
- **Dead/duplicate:** independent of the proxy; documented in the README as a separate
  feature. `__init__` imports it eagerly, so every `import openvidia` loads it.
- **Tests:** `test_graph_engine.py` (10).
- **Risk:** low for the proxy, medium for external library users.
- **Verdict:** keep Python as a separate package, or port last as a separate crate.
  Remove the eager import from `__init__` during coexistence.

#### `redis_sync.py` — 93 lines

- **If removed:** multi-node cooldown/circuit sync disappears; single-node behavior is
  unchanged.
- **Real callers:** `proxy_app`; 1 test file.
- **Dead/duplicate:** opt-in; `redis.asyncio` is optional and imported behind `try`.
- **Tests:** 12 functions in `test_delivery.py` (shared).
- **Risk:** low.
- **Verdict:** port later, behind a feature flag, with `redis` 1.8.3 stable (2.0 is RC).

#### `__init__.py` — 30 lines

- **If removed:** no public re-exports; internal imports still work.
- **Real callers:** none in the repo; external users may `from openvidia import Hub`.
- **Dead/duplicate:** eager import of `graph_engine` is a side effect.
- **Tests:** none.
- **Risk:** low.
- **Verdict:** keep Python until the graph decision; Rust has no equivalent.

#### `web/` — 1,479 text lines + 392 KB assets

- **If removed:** no dashboard UI; the API still works, but the product loses its
  "native panel" identity.
- **Real callers:** `webui` static routes; `test_packaging` checks the bundle exists.
- **Dead/duplicate:** none; the JS is the contract for the 28 API routes.
- **Tests:** `test_dashboard.py` (1), `test_packaging.py` (8), `test_dashboard_probe.py`
  (8).
- **Risk:** low if untouched; high if "cleaned up" during the port.
- **Verdict:** keep as assets and embed them byte-for-byte; no rewrite in phase 2.

#### `scripts/` — 408 lines

- **If removed:** the daily live-catalog CI check, the external automation monitor and
  the MCP client stop working.
- **Real callers:** `.github/workflows/catalog.yml`, `docs/automation.md`,
  `test_automation_monitor.py`.
- **Dead/duplicate:** none; they are operational tools, not product runtime.
- **Tests:** 11 functions in `test_automation_monitor.py` (for `check_automation.py`);
  catalog scripts have no unit tests.
- **Risk:** low.
- **Verdict:** keep Python during coexistence; port only after the proxy, and only if
  the single-language goal includes CI tooling.

## 4. Cross-cutting findings

### 4.1 Dead, test-only and duplicated code

- **Dead:** `config.lock_path()` (zero references) and `catalog.enrich_models()` plus its
  `_caches` weak-reference map (only `tests/test_catalog.py` calls it; production uses
  `BuildCatalog.enrich`). `psutil` is declared in `pyproject.toml` but never imported.
- **Layering leak:** `ProbeError` lives in `soak.py` but is imported by
  `model_validation` and `validate_models`; the probe core should own it.
- **Rotation leak:** `responses_shim` is imported by `proxy_app` and `anthropic_shim` for
  `_rotation_phase`, `_live_pool_snapshot`, `_MIN_LIVE_FRACTION`, `_MAX_ROTATE_ATTEMPTS`,
  `_ROTATE_SEND_TIMEOUT` and header helpers. A protocol translator is acting as the
  traffic engine.
- **Three SSE relays:** byte-level commit for chat (`proxy_app._chat_stream_bytes`),
  line-level with keepalive for responses (`_aiter_lines_keepalive`), line-level without
  keepalive for messages (`anthropic_shim._stream_anthropic`). They disagree on keepalive,
  commit point and error framing. The Rust port must have one SSE relay with one commit
  rule, and the translators must be pure frame functions on top of it.
- **Eager package import:** `openvidia/__init__.py` imports `graph_engine`, so every
  `import openvidia` (including CLI and probe tools) loads the 466-line library. This is
  not a correctness bug, but it is wasted startup work and a circular-import risk.
- **Private-state access:** `webui` reads `state._key_states` and `state.rpm` directly,
  and `/ops/keys` duplicates key redaction instead of using `config.mask_key`. Rust
  modules cannot do this cleanly; expose read-only snapshots.
- **Documentation drift:** the README rate-limit table says `400/404` cool a key for 60 s,
  but `responses_shim` treats `{400,404,405,413,415,422}` as deterministic request errors
  and stops rotation without a cooldown. The tests are the source of truth; fix the README
  during the port.

### 4.2 Hidden coupling that shapes the crate layout

- `proxy_app` and `responses_shim` import each other's constants; `_upstream_utils` exists
  only to break that cycle. In Rust, app state owns the semaphore and the rotation engine
  takes it as a parameter.
- `anthropic_shim` borrows rotation and sanitization from `responses_shim`, not from a
  neutral module. Extract `rotation` and `sse` before translating either protocol.
- `compaction` is called from all three inference paths, and it imports helpers from
  `responses_shim`; its pure parts must move below the protocol layer.
- `failover` depends on `config` and lazily on `model_validation`, and reads
  `state.model_health`; that is a clean dependency direction (policy → state), keep it.
- `webui` depends on `proxy_app` only to be attached; in Rust the dashboard routes can be
  a router merged into the main app, with no import cycle.

### 4.3 Test concentration (the port contract)

- 447 tests in 33 files. The inference path accounts for most of them: `test_proxy.py`
  (62), `test_security.py` (37), `test_failover.py` (29), `test_rotation.py` (27),
  `test_compaction_cache.py` (31), `test_failover` and `test_state_hygiene.py` (15).
- Thin spots: `anthropic_shim` (13), `graph_engine` (10), `validate_models` (7),
  `server_manager` (11), `safe_file` (8), `catalog` (11). These need extra recorded cases
  before porting, not fewer tests.
- Several tests are end-to-end through FastAPI's ASGI transport with `httpx.MockTransport`;
  in Rust the same cases become `axum` handlers with a local mock upstream, or the
  recorded request/response pairs replayed at the rotation layer.
- `tests/conftest.py` isolates the config directory and resets compaction globals; the
  Rust tests must do the same with a per-test temp dir, or they will write into the real
  `~/.config/openvidia`.

## 5. Compatibility contract (what the port may not change)

**Files in `config_dir()`** (Linux `~/.config/openvidia/`, macOS
`~/Library/Application Support/openvidia/`, Windows `%APPDATA%\openvidia\`):

`keys.json`, `presets.json`, `model_options.json`, `timeouts.json`, `proxy_config.json`,
`endpoints.json`, `redis_config.json`, `model_limits.json`, `model-validation.json`,
`build-catalog.json`, `providers.json`, `control_token`, `active_model`.
`singleton.lock` is declared but unused; do not create it in the Rust port unless a real
single-instance lock is implemented.

**Files in `data_dir()`** (Linux `~/.local/share/openvidia/`, macOS Application Support,
Windows `%LOCALAPPDATA%`): `failover.jsonl`, rotated at 1 MB to `failover.jsonl.1`.

**Environment variables:** `OPENVIDIA_PORT`, `OPENVIDIA_HTTP2`,
`OPENVIDIA_OUTBOUND_PROXY`, `HTTPS_PROXY`/`HTTP_PROXY` (and lowercase),
`OPENVIDIA_UPSTREAM_ENDPOINTS`, `OPENVIDIA_REDIS_URL`, provider `api_key_env`,
`OPENVIDIA_BASE_URL` (MCP client), `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `APPDATA`,
`LOCALAPPDATA`.

**Headers:** `x-openvidia-token` (control plane, also `?token=`),
`X-OpenVidia-Strict-Model: 1`, `X-OpenVidia-Served-Model`,
`X-OpenVidia-Failover: <requested> -> <served>; motivo=<queue|circuit|rotation>`.

**Routes:** `/v1/{path}` catch-all, `/v1/responses`, `/v1/messages`, `/v1/models`,
`/health`, `/ready`, `/ops/keys`, `/ops/health`, `/api/validate-model`, and the 28
dashboard routes served by `webui`. `/` serves the dashboard; `/styles.css`, `/main.js`,
`/logo.png`, `/favicon.ico` serve static files.

**Security invariants:** bind loopback only (IPv4 and IPv6 best-effort); `/v1` stays
unauthenticated; `/api` and `/ops` require the token and reject foreign Origin/Host;
config dir 0700 and files 0600; keys masked in every response and log; no secret in the
terminal; constant-time token comparison; strip `content-encoding`, `transfer-encoding`,
`content-length`, `connection` from upstream responses; 64 MiB request-body cap; never
retry after the first output byte.

## 6. Regression risk ranking

| Rank | Risk | Why it hurts | Main tests |
| ---: | --- | --- | --- |
| 1 | SSE commit, keepalive and cancellation | A wrong commit exposes half an event or retries after output; a missing keepalive drops slow reasoning streams | `test_downstream_cancellation`, `test_proxy`, `test_rotation`, `test_anthropic_stream` |
| 2 | Honest failover policy | A weaker model answers silently, or a valid target is refused | `test_failover` (29), `test_model_adaptation` |
| 3 | Compaction boundary and pairing | Context overflow, orphan tool calls, duplicated summaries | `test_compaction_cache`, `test_compaction_pairing`, `test_proxy` |
| 4 | Config file compatibility | Users lose keys/presets or the dashboard reads defaults | `test_security`, `test_lifecycle`, `test_proxy` |
| 5 | Dashboard JSON shape | UI breaks silently while the proxy works | `test_dashboard_probe`, `test_log_events`, `test_packaging` |
| 6 | Setup edits to client files | `opencode.json` / `jcode/config.toml` clobbered | `test_cli`, `test_install_modes` |
| 7 | Dual-stack lifecycle and graceful shutdown | `localhost` works on one resolver and not the other; in-flight requests cut | `test_lifecycle`, `test_endpoint_isolation` |
| 8 | Catalog scraping | `/v1/models` breaks or lies about freshness | `test_catalog`, `test_catalog_route` |
| 9 | Provider fallback streaming | Output duplicated or retried after commit | `test_provider_failover`, `test_soak` |
| 10 | Desktop shell / updater | Packaging and self-update differ by OS; wheels do not apply | `test_tray`, `test_updater`, `test_packaging` |

## 7. Best practices, December 2026, and what to improve

Sources are official documentation or reference projects, with the version and date read
on 5 December 2026. Version dates come from the crates.io metadata of each release.

### 7.1 HTTP stack and async runtime

**Current OpenVidia:** FastAPI + Starlette + uvicorn on asyncio, `httpx` with HTTP/2 for
upstream, one event loop, a global semaphore of 14 upstream sends, and a 200-connection
pool.

**December 2026 practice:** axum 0.8.9 on hyper 1.13 and tower 0.5.3; tokio 1.54 as the
runtime; reqwest 0.13.5 as the client. axum is a routing/handler library over hyper, so
HTTP/1 and HTTP/2, connection lifecycle and body streaming are hyper's job; tower layers
give timeouts, CORS, tracing and load shedding without touching handlers. reqwest 0.13
defaults to rustls, has `read_timeout` (first-byte and inter-chunk wait) and
`Response::bytes_stream()`, which is what an SSE relay needs.

**Comparison:** the Rust stack removes the GIL, one process can use all cores, and the
binary starts without a Python environment. The cost is a smaller batteries-included
ecosystem: request validation, dependency injection, OpenAPI generation and the ASGI test
transport have no one-to-one replacement. For this product the HTTP surface is small
(37 routes), so that cost is acceptable.

**Improve during the port:**

- Use one `reqwest::Client` for the process, built once, with `pool_max_idle_per_host`
  and `tcp_nodelay`, instead of constructing clients in the app and in test-only paths.
- Use `tower_http::cors` with an explicit allow-list (the three loopback origins), not a
  wildcard; keep the token middleware in front of `/api` and `/ops`.
- Replace the `_upstream_utils` global singleton with an `Arc<Semaphore>` in `AppState`.
- Add `tower_http::trace` with request IDs and redaction; never log Authorization headers.

### 7.2 SSE: commit rule, cancellation, backpressure

**Current OpenVidia:** three different relays (section 4.1). The chat path commits only
on a complete `data:` event; the responses path uses `aiter_lines()` with a keepalive
wrapper; the messages path uses `aiter_lines()` without keepalive and polls
`request.is_disconnected()`. The chat path is the strictest and the one to keep.

**December 2026 practice:** axum's `Sse` response is a `Body::from_stream`; `Event` and
`KeepAlive` (with `interval`) produce the framing. hyper polls the body with backpressure:
the producer is not read faster than the client consumes. Dropping the response future
(when the client disconnects) drops the body stream; if the upstream read lives inside
that stream, the reqwest response is dropped and the upstream connection is closed. If
work is spawned into a task, it must be tied to a `CancellationToken` or it will keep
running after the client is gone. `tokio-util`'s `CancellationToken` is the standard
primitive for this.

**Comparison:** Python's ASGI server keeps a receive channel and the app must poll for
`http.disconnect`; Rust's drop semantics are stronger but easier to get wrong when a
`tokio::spawn` is involved. The port should not spawn per-request work that outlives the
response.

**Improve during the port:**

- One `sse` module: a byte-level frame splitter (`\r?\n\r?\n`), a commit predicate
  (any `data:` line commits; comments and role-only chunks do not), and a bounded buffer
  (64 MiB total, same as today) that errors instead of growing without limit.
- One keepalive policy for all three surfaces: `: keepalive\n\n` every profile interval,
  including `/v1/messages` (today it has none, which hurts slow reasoning models).
- Cancellation: keep the upstream read in the response stream; for a detached
  summarize job use a `CancellationToken` stored in app state and cancel it on shutdown.
- Backpressure: use a bounded `mpsc` between the translation task and the body stream
  (e.g. 16 frames), and `poll_ready`/`Sink` semantics; never buffer the whole answer.
- Test with `tokio::time::pause` for keepalive timing and a client that drops mid-stream;
  assert the upstream request is cancelled and no bytes after the drop reach the client.
- Preserve the "never retry after the first output byte" rule at the relay boundary, not
  in each protocol translator.

### 7.3 Rotation, RPM limits and circuit breakers

**Current OpenVidia:** 28 RPM sliding window per key with a learned ceiling; fixed
cooldowns by status (400/404 deterministic, 401/403 3600 s, 429 Retry-After or 45 s +
jitter, 504 30 s, 5xx 10/30 s, network no cooldown); pool-wide 429 detection (3 keys in
10 s → 15 s pause); model circuit (3 failures, 120 s); per-key × per-model score
(0.6 success + 0.4 latency); least-loaded ordering; 3 consecutive network errors stop
rotation; `ResourceExhausted` never cools a key.

**December 2026 practice:** separate the scopes or the signals contaminate each other:
a host/provider breaker, a connection/key cooldown and a model lockout are different
decisions. Classify the failure before deciding to retry. Use bounded attempts, jitter,
and `Retry-After` from upstream when present. `governor` 0.10 implements GCRA, not a
sliding window, and has no per-key learned ceiling or per-model health, so it is not a
drop-in replacement; the bespoke state machine should stay, with better tests.

**Comparison:** OpenVidia is already stronger than most gateways on per-key cooldown and
on distinguishing worker exhaustion from quota. It is weaker on scope: a 404 for one
model cools the whole key, and a host outage is a 60 s blacklist rather than a breaker
with a half-open probe. The model circuit is global, not per key × model.

**Improve during the port:**

- A `Failure` enum: `Transient`, `Quota`, `Auth`, `Concurrency`, `ModelNotFound`,
  `InvalidRequest`, `QueueTimeout`, `Gateway`, `Network`. Pure function from
  status + body + headers; one table of tests.
- Three states with explicit scopes: `EndpointBreaker` (host, CLOSED/DEGRADED/OPEN/
  HALF_OPEN, trip on 5xx/timeout, half-open one probe), `KeyCooldown` (per key, existing
  timings), `KeyModelLock` (per key × model, for 404 and model-specific 403/429, so the
  key keeps serving other models).
- `p2c` for key choice when the eligible pool is large: sample two keys, pick the lower
  `in_flight*4 + rpm + failures*8` with the model score as tie-break. Keep the full sort
  for small pools; both must be deterministic under a seeded RNG in tests.
- LKGP for endpoints: remember the last endpoint that answered, try it first, then the
  healthy list; never pin to a blacklisted host.
- Incident mode: if more than half of the eligible keys or endpoints are cooling/open,
  stop rotating and return `503` + `Retry-After` immediately. This generalizes the
  existing "3 network errors" rule.
- Keep the current "Retry-After is trusted exactly" rule. Do not add a ceiling that
  silently shortens it; that is an operator decision, not a default.
- Test time with `tokio::time::pause`; no `sleep`-based tests with wall-clock waits.

### 7.4 Configuration and the systemd service

**Current OpenVidia:** JSON files under the platform config directory, 0700 directory,
0600 files, atomic writes, a control token, and a generated systemd user unit with
`ExecStart=... foreground`, `Environment=OPENVIDIA_HTTP2=0`, `Restart=always`,
`RestartSec=5`.

**December 2026 practice:** keep configuration declarative and validated at startup;
prefer a small number of files with explicit defaults over a deep merge tree. For a
long-running local service, a systemd unit should set `NoNewPrivileges=true`,
`PrivateTmp=true`, `ProtectSystem=strict`, `ProtectHome=read-only` plus explicit
`ReadWritePaths` for the config and data directories, `RestrictAddressFamilies` to
`AF_UNIX AF_INET AF_INET6`, `MemoryMax` and `MemorySwapMax` (a cap without a swap cap
just moves the failure), `Restart=on-failure`, `StartLimitBurst` and `TimeoutStopSec` for
graceful shutdown. `StateDirectory` would move the files and break compatibility; do not
use it for this port.

**Comparison:** the current unit restarts forever with no memory bound and no sandbox.
That is fine for a desktop utility but weak for a service that holds API keys.

**Improve during the port:**

- Keep the JSON schema and file names; add a `schema_version` only if a migration is
  unavoidable, and write migrations that are idempotent.
- Validate at startup and fail with a message naming the file and field, not a stack
  trace. Never print key values; print the file path and the key index.
- Write atomically: temp file in the same directory, `fsync`, rename, then set mode.
  Back up before editing a user-owned client file, as `safe_file` does today.
- Add a startup warning if the config directory or a key file is group/world readable,
  and repair the mode (the current code already chmods the directory).
- Ship a hardened unit as an example in `packaging/`; test it with `systemd-analyze
  verify` in CI (no service start needed).
- Keep `OPENVIDIA_HTTP2` configurable; the Rust client should default to HTTP/2 but fall
  back cleanly when an upstream or proxy breaks it.

### 7.5 One binary with the dashboard inside

**Current OpenVidia:** `openvidia/web/*` is package data; `webui` serves it from disk;
`pyproject.toml` package-data rules are what made the dashboard survive a non-editable
install.

**December 2026 practice:** `rust-embed` 8.14 embeds a directory at compile time in
release builds and reads from disk in debug builds. A `build.rs` can copy the existing
`openvidia/web` tree into `OUT_DIR` and embed that copy, so the Python package and the
Rust binary share one source of truth during coexistence. `include_dir` is an
alternative; `rust-embed` has the better debug story.

**Comparison:** the current packaging bug (dashboard missing from non-editable installs)
is exactly what compile-time embedding prevents. A single binary also removes the
"Python environment with the right extras" failure mode.

**Improve during the port:**

- Do not rewrite `main.js`/`styles.css` in phase 2. Serve the same bytes and test a hash
  of the embedded tree against `openvidia/web`.
- Add `Cache-Control: no-store` for `/api/*` and immutable caching for hashed assets only
  if the asset names change; today they are fixed, so use a short max-age.
- Add `X-Content-Type-Options: nosniff` and `Referrer-Policy: no-referrer` globally.
- If a native window is required, prototype `wry` 0.58 + `tao` 0.38 + `tray-icon` 0.28 on
  Linux, macOS and Windows. Linux needs WebKitGTK; the current PyQt6-WebEngine choice was
  made to avoid GTK build problems, so this is a real packaging risk, not a detail.
  Tauri 2 is the heavier alternative; Tauri 3 is still alpha (3.0.0-alpha.6, 28 November
  2026) and is not a candidate. Keep the desktop shell out of the first six waves.

### 7.6 Distribution, license and release signing

**Current OpenVidia:** MIT, version 2.3.0, PyPI release plus GitHub releases, a wheel
updater with SHA-256 verification and rollback, GitHub Actions on a self-hosted runner.

**December 2026 practice:** `cargo-dist` builds archives and installers for Linux, macOS
and Windows in CI, generates checksums, and can emit GitHub artifact attestations
(`github-attestations = true`, public repositories only, verified with
`gh attestation verify`). For a project that people install from GitHub, provenance is
more valuable than a custom updater. `minisign` 0.10 can sign the checksum file for
users who verify offline. `cargo-deny` enforces the license allow-list and duplicate
dependency policy; `cargo-audit` checks advisories. MIT stays; do not relicense the Rust
port.

**Comparison:** the current updater verifies a wheel hash but the trust root is the same
GitHub release; a Rust binary can be attested at build time and verified with standard
tooling. The custom updater also carries platform-specific install/rollback code that the
Rust port does not need.

**Improve during the port:**

- Replace `updater.py` with `cargo-dist` artifacts, `sha256` checksums and GitHub
  attestations; document manual rollback by installing the previous release.
- Keep a `LICENSE` at the repo root and add `deny.toml` with an allow-list
  (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`); review
  every exception.
- Publish Linux x86_64 and aarch64, macOS x86_64 and aarch64, Windows x86_64. Do not
  promise platforms that are not built and tested in CI.
- Keep the Python package on PyPI during coexistence, with a deprecation notice that
  points at the binary releases; do not delete the PyPI history.

### 7.7 What OpenVidia should take from OmniRoute, and what it should not

**What OmniRoute is.** `cheaper-inference/OmniRoute` is a free, MIT, TypeScript AI
gateway: one OpenAI-compatible endpoint for 375 providers and 1,400+ models, with smart
routing, quota-aware fallback, caching and token compression. On 5 December 2026 GitHub
reports 92,313 stars, 14,518 forks, default branch `release/v3.8.55`, last push the same
day. It is a much larger product than OpenVidia: multi-provider, multi-tenant, database
backed, with 22 routing strategies and a three-layer resilience model. Its docs are the
useful part; its architecture is not a template for a local single-provider proxy.

**The 22 strategies** (from `docs/routing/AUTO-COMBO.md`, v3.8.55, 17 November 2026):
`priority`, `weighted`, `round-robin`, `context-relay`, `fill-first`, `p2c`, `random`,
`least-used`, `cost-optimized`, `reset-aware`, `reset-window`, `expiry-first`,
`headroom`, `quota-weighted`, `strict-random`, `auto`, `lkgp`, `context-optimized`,
`cache-optimized`, `fusion`, `pipeline`, `jev`.

**The resilience layers** (from `docs/architecture/RESILIENCE_GUIDE.md`, v3.8.52,
18 October 2026, and `docs/diagrams/resilience-3layers.mmd`, v3.8.0):

1. **Provider circuit breaker**, scope = whole provider, states `CLOSED`, `DEGRADED`,
   `OPEN`, `HALF_OPEN`; trips only on provider-level `408/500/502/503/504`, never on
   account errors (most `401/403/429`). Lazy recovery: a read after the reset timeout
   moves to `HALF_OPEN`, a successful probe closes it.
2. **Connection cooldown**, scope = one account/key: `rateLimitedUntil`, exponential
   backoff (`base * 2^failureIndex`), upstream `Retry-After` wins, concurrency-limit 429s
   do not climb the backoff ladder, stream stalls do not cool the account.
3. **Model lockout**, scope = provider × connection × model: a 429/403/402 locks the
   quota family, a 404 locks the exact model, other 5xx lock only that tuple, so one bad
   model does not disable the account.

Plus, one layer below: quota-share concurrency caps per connection/model, a bounded
request queue with `maxWaitMs` and `maxQueueDepth`, a slow-stream throughput watchdog,
and a "status restatement" engine for gateways that misstate quota errors.

**Borrow into OpenVidia Rust (in this order):**

- **Failure taxonomy before retry.** One `Failure` enum and one pure classifier. This is
  the highest-value idea and fits `responses_shim`'s existing status handling.
- **Scope separation.** Add a host-level `EndpointBreaker` with `DEGRADED`/`HALF_OPEN`
  (today a 60 s blacklist), keep the key cooldown, and add a `KeyModelLock` for 404 and
  model-specific errors (today a 404 cools the whole key). This is a concrete product
  improvement with clear tests.
- **Lazy half-open recovery.** No timer task: a read after the reset timeout returns
  `HALF_OPEN`, one probe decides. Fewer background tasks, easier tests with paused time.
- **`p2c` key selection** for large pools, and **LKGP for endpoints**. Both are cheap,
  deterministic under a seeded RNG, and reduce tail latency without new configuration.
- **Incident mode.** If more than half of the eligible keys/endpoints are cooling or
  open, answer `503` + `Retry-After` immediately instead of walking the pool. This is a
  generalization of the existing "3 network errors" rule.
- **First-output watchdog.** Abort a stream that produces no first byte before the
  profile deadline, before any output is committed; do not cool the key for a stream
  stall. OpenVidia has the timeout, not the explicit "stall is not a key fault" rule at
  the relay level.
- **Explainability.** A redacted `X-OpenVidia-Route-Decision` header (key index, reason,
  excluded reasons) for debugging; never expose key material or the full pool size.

**Do not borrow:**

- **The 22 strategies wholesale.** Most assume heterogeneous providers with declared
  cost, per-account quota and reset windows. OpenVidia has one provider, free-tier keys
  that are interchangeable, and no price data. `cost-optimized`, `reset-aware`,
  `reset-window`, `expiry-first`, `headroom`, `quota-weighted`, `fill-first`, `weighted`,
  `cache-optimized`, `random` and `strict-random` have no signal to act on.
- **`auto` 16-factor scoring, bandit exploration, Nadir/TypeSafe decision APIs.** They
  are non-deterministic, some are paid external calls, and OpenVidia's two-factor
  explainable score is a better fit for a local free-tier proxy.
- **`fusion`, `pipeline`, `context-relay`, `jev`.** These turn the gateway into a
  multi-model orchestrator. OpenVidia is a transparent proxy; `graph_engine` is the
  separate orchestration surface.
- **The quota-share engine** (DRR, fair-share, lending, SQLite/Redis pools, self-service
  API). It needs per-account quota accounting that OpenVidia does not have and does not
  need for RPM-limited free keys.
- **Bottleneck queue, persistent database, multi-tenant auth, i18n, provider catalog.**
  Wrong shape for a single-user local tool.
- **Reasoning holdback and stream checkpoint** (64 KiB buffering, cross-target resume).
  They add latency and memory to allow failover after reasoning; OpenVidia's rule is
  simpler and honest: commit on first data, never retry after output.
- **The status-restatement engine.** It exists because many gateways misstate quota
  errors; OpenVidia has one upstream and a small, known error vocabulary. Port the
  classifier, not the 900-line restatement layer.
- **TLS fingerprinting/stealth.** Not applicable to a documented NVIDIA API.

**Bottom line:** take OmniRoute's discipline about failure classification, scope and
observability; leave its breadth. OpenVidia's honest fallback (PR #20) is stricter than
OmniRoute's emergency model swap and should remain the product rule.

### 7.8 Sources

- axum 0.8.9, published 14 April 2026: <https://docs.rs/axum/0.8.9/axum/>; SSE module
  and `KeepAlive`: <https://docs.rs/axum/0.8.9/axum/response/sse/index.html>; graceful
  shutdown on `Serve`: <https://docs.rs/axum/0.8.9/axum/serve/struct.Serve.html>.
- hyper 1.13.0, published 23 November 2026: <https://docs.rs/hyper/1.13.0/hyper/>.
- tower 0.5.3 (12 January 2026) and tower-http 0.7.1 (31 August 2026):
  <https://docs.rs/tower/0.5.3/tower/>,
  <https://docs.rs/tower-http/0.7.1/tower_http/>.
- reqwest 0.13.5, published 8 September 2026; `ClientBuilder::read_timeout` and
  `Response::bytes_stream`: <https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html>,
  <https://docs.rs/reqwest/0.13.5/reqwest/struct.Response.html>.
- tokio 1.54.1 (21 October 2026): <https://docs.rs/tokio/1.54.1/tokio/>; tokio-util
  0.7.20 `CancellationToken` (9 October 2026):
  <https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html>.
- governor 0.10.4 (16 December 2025), GCRA rate limiter, not a circuit breaker:
  <https://docs.rs/governor/0.10.4/governor/>.
- rust-embed 8.14.0 (11 November 2026): <https://docs.rs/rust-embed/8.14.0/rust_embed/>.
- cargo-dist book and GitHub attestations:
  <https://axodotdev.github.io/cargo-dist/book/>,
  <https://axodotdev.github.io/cargo-dist/book/supplychain-security/attestations/github.html>;
  GitHub artifact attestations:
  <https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations>.
- systemd.exec hardening options:
  <https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html>;
  systemd.service restart policy:
  <https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html>.
- minisign 0.10.0 (25 September 2026): <https://docs.rs/minisign/0.10.0/minisign/>.
- redis 1.8.3 stable (23 November 2026); 2.0.0-rc.4 is a pre-release:
  <https://docs.rs/redis/1.8.3/redis/>.
- toml_edit 0.25.21 (25 November 2026), for comment-preserving TOML edits:
  <https://docs.rs/toml_edit/0.25.21/toml_edit/>.
- wry 0.58.2 (26 November 2026), tao 0.38.0 (24 November 2026), tray-icon 0.28.0
  (3 December 2026): <https://docs.rs/wry/0.58.2/wry/>,
  <https://docs.rs/tao/0.38.0/tao/>, <https://docs.rs/tray-icon/0.28.0/tray_icon/>.
- OmniRoute repository metadata and docs, read on 5 December 2026:
  <https://github.com/cheaper-inference/OmniRoute> (MIT, TypeScript, 92,313 stars,
  default branch `release/v3.8.55`);
  `docs/routing/AUTO-COMBO.md` v3.8.55 (17 November 2026);
  `docs/architecture/RESILIENCE_GUIDE.md` v3.8.52 (18 October 2026);
  `docs/routing/DETERMINISTIC_ROUTING.md`; `docs/OMNIROUTE_PROVIDER_FAILOVER.md`;
  `docs/diagrams/resilience-3layers.mmd` v3.8.0;
  `docs/routing/QUOTA_SHARE.md` v3.8.40 (20 November 2026).

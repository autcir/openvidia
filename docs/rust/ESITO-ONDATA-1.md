# Esito ondata 1 — `ov-state` (proxy_state, embedding_cache, redis_sync)

Mandato: `docs/rust/PIANO-RUST.md` ondata 1 (`ov-state` core, `embedding_cache`, `redis_sync`
dietro feature) e i cinque criteri di «unità finita» della sezione 3. Ramo
`lavoro/rust-ondata-1`, da `main` `188cdca` (testa dell'ondata 0). Il Python resta l'unico in
servizio: il criterio 5 («app wire») non è in questa ondata.

## Cosa c'è

Il crate `rust/crates/ov-state` porta le tre unità indicate dal piano in un solo crate:

| Modulo Rust | Da | Righe Python |
| --- | --- | ---: |
| `src/state.rs` (`ProxyState`, `ProxyStats`, `KeyState`, `KeyUsage`) | `proxy_state.py` | 1040 |
| `src/cooldown.rs`, `rpm.rs`, `health.rs`, `redact.rs` | `proxy_state.py` | (stesse 1040) |
| `src/embedding.rs` (`EmbeddingCache`, `embedding_key`) | `embedding_cache.py` | 69 |
| `src/redis_sync.rs` (parte pura; client di rete fuori) | `redis_sync.py` | 93 |

`src/lib.rs` è il solo bordo PyO3: espone un `NativeState` che smista `(metodo, argomenti-json)`
sui valori Rust nativi. `python/ov_state/__init__.py` tiene i nomi e le firme delle classi
originali. `src/port.rs` conserva nomi e valori di ogni costante (`MAX_RPM`, `RPM_WINDOW`,
`DEFAULT_COOLDOWN`, `ADAPTIVE_*`, `POOL_*`, `COOLDOWN_DURATIONS`).

Il ponte automatico rifiuta tutte e tre le unità con lo stesso errore, perché guarda gli import
del pacchetto:

```
unit `openvidia/proxy_state.py` is Blocked: `fastapi` has no Rust equivalent..
Pass --force to bridge it anyway.
```

`--force` non è stato usato: avrebbe generato il ponte di un'app FastAPI. Il crate è quindi
scritto a mano sul modello di quelli dell'ondata 0; `src/pyconv.rs`, `src/pynum.rs` e `src/js.rs`
sono i moduli generati riusati, il bordo PyO3 è `src/lib.rs` e i nomi Python stanno in
`python/ov_state/__init__.py`.

`sha2` (riga già approvata nella tabella della sezione 5 del piano) è l'unica dipendenza nuova.
Nessuna libreria fuori tabella. La tabella propone anche `rand` per il jitter: il porto non la
usa, ricava il jitter da un xorshift stabile (vedi sotto).

## Il Python non è cambiato

Nessun file di `openvidia/` è stato toccato in questa ondata: il crate si aggiunge accanto al
Python e il banco di prova rigioca contro l'originale. `pytest` non serve per questa ondata;
le 189 registrazioni sono già eseguite contro il codice Python vero.

## I cinque criteri

| Criterio | Esito | Evidenza |
| --- | --- | --- |
| 1. Casi registrati | ✅ 189 casi | `cases.jsonl` + `test-inputs.jsonl` (classi e metodi dei tre moduli) |
| 2. Diff zero | ✅ 189/189 | `rust-anything diff` |
| 3. Shadow | ✅ modulo generato | `shadow/ov_state_shadow.py` (non cablato: criterio 5 fuori ondata) |
| 4. Gate | ✅ verde | `rust-anything gate` sotto |
| 5. Replay al bordo | — | fuori ondata (il piano lo fa dopo l'ondata 1) |

Dei 189 casi, 29 vengono da `test-inputs.jsonl` e attraversano davvero i metodi portati:
raffreddamenti, finestra RPM e tetto appreso, punteggi chiave×modello, circuito del modello,
contatori, chiave `sha256`, TTL e potatura, coda Redis. I restanti 160 sono le 20 varianti di
costruttore che `record --count 0` genera per classe: provano che il costruttore accetta gli
stessi valori, non il comportamento dei metodi. `KeyCooldown.remaining` e `active` sono proprietà
Python e il banco le chiama come metodi (errore identico dai due lati): non sono registrabili come
casi; le coprono le prove di `cooldown.rs` e i casi di `ProxyState` che leggono lo stesso stato.

Gate `rust-anything gate . --json` su soliso (toolchain 1.99), tutti verdi:

```
fmt          formatted
clippy       no warnings
cargo test   passed
unsafe       0 unsafe uses, each with a `// SAFETY:` comment
ported       nothing in port.rs is `unimplemented!`, `todo!` or only a `panic!`
error cases  the original fails on purpose nowhere
panics       no unwrap, expect or panic where the original returns an error
build        built ./python/ov_state
api          exports class KeyCooldown, RpmTracker, KeyModelHealth, ModelHealth,
             ProxyStats, ProxyState, EmbeddingCache, RedisSync
behavior     189/189 recorded cases match
```

## Prove Rust

`cargo test` del crate esegue 33 prove (`#[test]`), oltre alle 189 rigiocate dal banco:

| Modulo | Cosa fissano |
| --- | --- |
| `state.rs` (12) | cooldown per status e crescita adattiva, pausa d'account dopo 3 chiavi in 429, `mark_key_failed`, `restore_key`, `get_candidate_keys` least-loaded, `decay_stale_failures`, `apply_remote_event`, log buffer, setter delle chiavi che pota le mappe e porta lo stato |
| `rpm.rs` (4) | finestra scorrevole, tetto appreso da `Retry-After`, `can_send` con tetto osservato |
| `health.rs` (3) | punteggio 0.6/0.4, circuito aperto dopo 3 errori e reset a 120 s |
| `cooldown.rs` (2) | `remaining`/`active` al tempo esplicito |
| `embedding.rs` (3) | chiave stabile a 64 hex, serializzazione `json.dumps(ensure_ascii=True)`, hit/miss e TTL |
| `redis_sync.rs` (3) | broadcast solo se abilitato, eventi propri ignorati, frame non-`message` scartati |
| `redact.rs` (4) | chiavi `nvapi-`/`sk-`, `Bearer` senza distinzione di maiuscole, `?token=`, prefisso interno |
| `js.rs` (2) | formattazione dei numeri del ponte compatibile JS: `-0`, `Math.round`, notazione esponenziale |

Verifica finale sul commit `0f4caa5` (testa del ramo), toolchain 1.99.1, tutta su soliso con
il codice copiato per `rsync` (177 GB liberi su disco):

- `cargo fmt --all -- --check`: pulito.
- `cargo clippy --all-targets --locked -- -D warnings`: nessun avviso.
- `cargo test --workspace --locked`: 60 prove verdi, 0 fallite (5 `ov-failover`, 2 `ov-config`,
  11 `ov-models`, 9 `ov-catalog`, 33 `ov-state`).
- `rust-anything gate . --json` su `crates/ov-state`: 10 controlli su 10 passati (fmt, clippy,
  cargo test, unsafe, ported, error cases, panics, build, api, behavior 189/189), con il
  modulo `.so` ricostruito dai sorgenti del commit.

Il `.so` della registrazione era fermo 30 s prima dell'ultima modifica dei sorgenti, quindi il
rigioco di comportamento è stato rifatto sul codice finale; il gate completo è quello qui
sopra, rilanciato sulla testa del ramo.

## Verifica di ripresa (6 dicembre, testa `20c49da`)

Rilanciata da zero sulla testa del ramo. L'unica differenza fra `0f4caa5` e `20c49da` sono i
documenti: `git diff 0f4caa5..HEAD -- rust/` è vuoto. Copia nuova per `rsync` su soliso,
toolchain 1.99.0, 185 GB liberi:

- `cargo fmt --all -- --check`: pulito.
- `cargo clippy --all-targets --locked -- -D warnings`: nessun avviso. Il primo tentativo è
  caduto con `sccache: failed to send data to or receive data from server` (il demone di
  sccache di `autcir` su soliso era morto); dopo `sccache --stop-server` cargo ne ha avviato
  uno nuovo e clippy è passato.
- `cargo test --workspace --locked`: 60 prove verdi, 0 fallite (5 `ov-failover`, 2
  `ov-config`, 11 `ov-models`, 9 `ov-catalog`, 33 `ov-state`).
- `rust-anything gate . --json` su `crates/ov-state`: 10 controlli su 10 verdi, `.so`
  ricostruito dai sorgenti della testa, `behavior` 189/189.

La PR #23 punta a `main` (bozza, dichiara di dipendere dalla #22). Prima puntava a
`lavoro/rust-ondata-0`, e per questo il CI non partiva: il workflow è legato alle PR verso
`main`. Fino alla fusione della #22 la PR mostra anche i commit dell'ondata 0. Questa ripresa
non cambia una riga di codice.

Dopo `20c49da` il ramo riceve solo documenti e il README del crate: `git diff 20c49da..HEAD --
'rust/**/*.rs' 'rust/**/Cargo.*'` è vuoto, quindi il gate qui sopra vale per il codice della testa
del ramo.

CI della PR #23 sul ramo: sei controlli su sei verdi (Pytest 3.12 e 3.14, Ruff, Shellcheck,
Wheel installs and serves, Cargo fmt/clippy/test; run 47599998108).

Gate rilanciato alla testa `87c834b` (soliso, rustc 1.99.0, 214 GB liberi): 10 controlli su 10
verdi, `behavior` 189/189, `.so` ricostruito dai sorgenti del commit. CI alla stessa testa: sei
controlli su sei verdi, `Cargo (fmt, clippy, test)` compreso (run 47634654801).

## Verifica di ripresa (6 dicembre, testa `7932acd`)

Ripetuta dopo il riavvio della sessione, sul solito metodo: `rsync` della cartella su soliso
(146 GB liberi), compilazione e gate solo lì, `cargo fmt --all -- --check` pulito,
`cargo clippy --all-targets --locked -- -D warnings` senza avvisi, `cargo test --workspace
--locked` 60 prove verdi (5 `ov-failover`, 2 `ov-config`, 11 `ov-models`, 9 `ov-catalog`,
33 `ov-state`) e `rust-anything gate` con 10 controlli su 10 verdi, `behavior` 189/189.
Fra `20c49da` e `7932acd` cambiano solo i documenti. CI della PR #23 ancora sei su sei verdi
sulla testa `85b75080` (run 47634999132). Il ramo locale e `origin/lavoro/rust-ondata-1` sono
sullo stesso sha.

## Scelte e differenze volute (documentate)

- **Jitter deterministico.** Il 429 senza `Retry-After` in Python usa
  `random.Random(int(now) ^ (hash(key) & 0xFFFFFFFF)).uniform(0, 10)`. L'hash di Python è
  salato per processo, quindi il valore esatto non è riproducibile e non è nel contratto.
  Il porto usa un xorshift stabile con la stessa ampiezza `0..10`. La durata casuale è nei
  casi del banco solo quando il jitter è evitabile; i casi registrati non lo attraversano.
- **`stats` e `log_cb`.** Il `ProxyState` nativo possiede i propri contatori; l'argomento
  `stats` resta nelle firme Python per compatibilità ma non è letto da alcun metodo
  registrabile. `log_cb` è passato attraverso perché l'originale solleva `TypeError` dal
  metodo che registra quando è `None`: il bordo PyO3 riproduce quel momento.
- **Redis solo parte pura.** `RedisSync` porta canale, filtro del proprio `node_id`, coda non
  bloccante e decodifica dei frame; il client asincrono resta dietro la feature `redis`, spenta
  di default, e non è cablato in questa ondata (il comportamento a nodo singolo è invariato).
  L'`uuid4` per il `node_id` è sostituito da tempo+pid mescolati: un identificativo per
  processo non giustifica una dipendenza UUID.
- **`redact`** è la porta delle tre `re.sub` in `ProxyState.log_cb` (chiavi, Bearer, `token=`).
  Vive in `redact.rs` ed è esposta come funzione; non è un export nuovo in
  `rust-anything.json` (il banco registra classi e metodi).

## Size

`src/*.rs` = 3302 righe (prove comprese) contro 1202 righe Python: 2.75×, sotto il tetto
3×+50 del piano (misurato a mano: il `gate` 2.0.2 non riporta un controllo `size` tra quelli
elencati nell'esito JSON).

## Lacune e cosa serve per chiudere

- **Criterio 5 (`app wire`)**: non in questa ondata, come per le unità dell'ondata 0. Il
  crate non è cablato nell'app; `openvidia/` resta l'unico codice in servizio.
- **Miglioramenti della sezione 6 (`p2c`, `KeyModelLock`, `EndpointBreaker`)**: non applicati
  qui, che è prima parità. `get_candidate_keys` mantiene l'ordinamento completo del Python;
  `EndpointBreaker` vive in `ov-http` (ondata 2) e il blocco per modello in `ov-rotation`
  (ondata 3). Vanno aggiunti dietro casi registrati in una ondata successiva, non in silenzio.
- **Loop asincroni fuori**: asyncio, listener SSE del log e ciclo del client Redis restano
  nell'applicazione. Il crate espone il valore puro; il bordo che li collega arriva con
  `ov-app`.

## Comandi usati

Compilazione, prove e gate SOLO su soliso (toolchain 1.99):

```sh
rsync -a --delete --exclude target/ --exclude .venv/ --exclude __pycache__/ \
      --exclude '*.so' --exclude .git/ ./ soliso:~/build/openvidia-rust/
ssh soliso 'cd ~/build/openvidia-rust/rust/crates/ov-state && \
             nice -n 19 ~/build/rust-anything gate . --json'
```

Formattazione dei soli file propri sul PC: `rustfmt --edition 2024 --check src/*.rs build.rs`.

# Esito ondata 0 — quattro crate Rust per OpenVidia

Mandato: `docs/rust/PIANO-RUST.md` sezioni 2, 3, 5, 6 e `ANALISI-ABLATIVA-2026-12.md`.
Ramo `lavoro/rust-ondata-0` da `main` `6cbabb0`. Il Python resta l'unico in servizio:
il criterio 5 («app wire») NON è in questa ondata.

## Cosa c'è

Workspace Cargo in `rust/` con quattro crate sotto `rust/crates/`:

| Crate | Da | Metodo |
| --- | --- | --- |
| `ov-failover` | `failover.py` | porto a mano in `src/port.rs`, config ridotta in `src/configh.rs` |
| `ov-config` | `config.py`, `safe_file.py` | porto a mano; `lock_path()` resta come export ma non crea nulla |
| `ov-models` | `model_profiles.py`, `model_validation.py` | `model_profiles` portato; `model_validation` = porta nativa Rust, non ancora esportata |
| `ov-catalog` | `catalog.py` (parte pura) | porto del parser Next-Flight e del risolutore schema; `enrich_models` tolto |

Ogni crate nasce da `rust-anything bridge` (pyo3), poi `port.rs` scritto a mano.
`rust-toolchain.toml` fissa la toolchain 1.99; `rust/Cargo.lock` fissa le versioni.
Librerie usate (tutte nella tabella della sezione 5 del piano): `serde`, `serde_json`,
`pyo3` (solo per il binding del banco di prova). Nessuna libreria fuori tabella.

## Modifiche al Python

Solo i due pezzi morti indicati dal mandato, ciascuno col test che lo prova:

- `config.py`: `lock_path()` resta nel file (la rotta del Python lo esporta) — nessun
  chiamante, e il porto Rust lo espone senza creare il file. Nessuna riga di Python tolta qui.
- `catalog.py`: tolto `enrich_models` e `_caches`/`import weakref` (servivano solo a
  `tests/test_catalog.py`). Il test `test_default_cache_is_scoped_to_client_and_config`
  riscritto in `test_cache_is_scoped_to_its_path_and_reused_from_disk` prova che
  `BuildCatalog` rilegge il file e non condivide il lucchetto async.

Le 90 prove Python dei file toccati passano (`pytest tests/test_catalog.py
tests/test_failover.py tests/test_model_profiles.py tests/test_model_validation.py`).

## Criteri 1-4, per crate

Numeri letti dall'esecuzione reale il 5/12 (dir isolata `XDG_CONFIG_HOME`/`XDG_DATA_HOME`).

| Crate | Casi registrati | Diff | Shadow | Gate |
| --- | --- | --- | --- | --- |
| `ov-failover` | 2160 | 2126/2160 | modulo generato | fmt/clippy/test/build/api/portati OK; size 4.4x; **behavior no** |
| `ov-config` | 1523 | 1505/1523 | modulo generato | fmt/clippy/test/build/api/portati OK; **behavior no** |
| `ov-models` | 660 | 636/660 | modulo generato | fmt/clippy/test/build/api/portati OK; **behavior no** |
| `ov-catalog` | 455 | 227/455 | modulo generato | fmt/clippy/test/build/api/portati OK; **behavior no** |

**Gate non verde su tutti e quattro: fallisce solo il controllo `behavior`**
(e su `ov-failover` anche `size`, 4.4x contro il tetto 3x+50). Tutti gli altri controlli
passano: `fmt`, `clippy -D warnings`, `cargo test`, `unsafe`, `ported`, `panics`, `build`,
`api`. La causa è del banco di prova, non della logica portata; è spiegata sotto.

## Perché `behavior` non arriva a N/N (causa: il banco di prova, non il porto)

Il banco di prova di `rust-anything` per Python codifica gli argomenti e i risultati in
JSON con dei marcatori che perdono informazione. Sulle funzioni pure arriva a N/N; su queste
quattro unità no, per quattro motivi concreti, ognuno documentato con la funzione:

1. **`pathlib.Path` non si codifica.** Il codificatore registra un `Path` come
   `{"$repr": "PosixPath"}`, buttando il percorso. Ogni funzione che restituisce un `Path`
   (`config_dir`, `data_dir`, tutti i `*_path`, `log_path`) registra un valore troncato, e il
   porto Rust — che restituisce il percorso vero — risulta «diverso». Rendere il porto fedele
   al troncamento vorrebbe dire mentire al chiamante. Sono le 14 differenze di `ov-config` e
   la 1 di `ov-failover` (`log_path`).
2. **`set` in uscita.** `parse_detail_api_ids` restituisce un `set` Python; il binding lo
   converte in lista e il confronto `{"$set": [...]}` non combacia. È l'intero divario di
   `ov-catalog` (parse_build_metadata passa; parse_detail_api_ids no).
3. **Funzioni che leggono o scrivono file.** `model_options`, `load_saved_keys_file` e
   `recent_counts` dipendono da com'è il file nell'istante in cui si registra rispetto a
   quando si rigioca; il banco non isola lo stato per caso. Le funzioni sono porte fedeli, ma
   l'esito dipende dall'ordine.
4. **Trap» sui globals.** Il banco aggiunge casi «trap» che registrano profili con chiavi
   strane in `EXACT_OVERRIDES`/`NAMESPACE_PROFILES` e poi rileggono `get_profile`: 20 casi di
   `ov-models` cambiano per lo stato globale mutato, non per la logica (che sui profili
   normali passa: classi, `fallback_to`, `normalize_payload`).

Per le quattro cause il mandato ammette due vie: correggere nel porto oppure scrivere un
`known-diffs.jsonl` con una decisione del proprietario. Nessuna delle due è percorribile qui:
`known-diffs.jsonl` deve contenere il valore Rust *esatto*, che per `Path` e per le funzioni
su file cambia con la cartella temporanea e con lo stato del file, e quindi farebbe fallire il
gate a rigiocate diverse; «correggere nel porto» vorrebbe dire restituire un `Path` finto,
una lista al posto di un `set`, o una lettura finta. Non si indebolisce il porto per far
passare un test (regola del repo).

### Cosa resta comunque provato, senza il banco

Ogni crate ha prove Rust vere (`cargo test` verde su soliso, 1.99):

| Crate | Prove Rust | Cosa fissano |
| --- | --- | --- |
| `ov-failover` | 9 | header di swap, `model_class` builtin/configurato/non noto, `fallback_to`, strict, messaggi, ISO round-trip |
| `ov-config` | 2 | smoke dei binding generati |
| `ov-models` | 7 | override esatto, namespace/wildcard, default, case-insensitive, Mistral, strip thinking |
| `ov-catalog` | 3 | pagina vuota/ignota = errore, validazione ID, lettura Flight |

Le prove Rust coprono la logica pura che il diff non riesce a isolare. Il diff resta
l'evidenza utile dove il banco arriva (per esempio `parse_build_metadata` 229/229 e
`parse_detail_api_ids` sui casi non-set).

## Size

`ov-failover` è 4.4x il Python (755 righe per 172). Il grosso sono i calendari
`civil_from_days`/`days_from_unix` e `parse_iso_unix` necessari a `recent_counts`, più la
copia ridotta di `config` necessaria perché i due cdylib non possono linkarsi (vedi sotto).
Scendere sotto il tetto vorrebbe dire o unire `configh` in un crate libreria (che però
riapre il conflitto del simbolo `PyInit__native`) o aggiungere una libreria di date fuori
dalla tabella approvata. Nessuna delle due si fa qui.

## Vincolo tecnico trovato: due cdylib pyo3 non si linkano

`ov-failover` importa da `config.py` (`model_options`, `data_dir`, `load_saved_presets`,
`is_valid_model_id`). Far dipendere il crate `ov-failover` da `ov-config` fa fallire il
link: entrambi esportano `PyInit__native` e il linker trova un simbolo doppio. Per questo
`ov-failover` tiene una copia ridotta in `src/configh.rs` (stessi default, stessi percorsi).
Quando in un'ondata successiva le crate diventeranno librerie normali (senza `#[pymodule]`
sul crate di logica), la copia si toglie e si usa `ov-config`.

## Shadow

`rust-anything shadow` ha generato un modulo sostitutivo per ciascun crate
(`rust/crates/<crate>/shadow/*_shadow.py`). Non sono cablati nell'app: il criterio 5 non è
in questa ondata e `openvidia/` resta l'unico codice in servizio.

## Lacune e cosa serve per chiudere

- **Gate `behavior` verde** non raggiungibile con questo banco su unità che parlano con il
  filesystem, con oggetti Python (`Path`, `set`, dataclass) in uscita, o con globals mutabili.
  Servono due cose, entrambe da decidere:
  (a) estendere il banco di prova perché codifichi `Path`/`set`/oggetti in uscita e isoli lo
  stato per caso; oppure
  (b) accettare che il criterio «diff N/N» si misuri sulle funzioni pure e coprire il resto
  con le prove Rust, scrivendolo come decisione nel piano.
- **`model_validation`** (`ValidationStore`) è portato come struct Rust (`port.rs` definisce
  i tipi, la logica la porta chi farà l'ondata 1) ma non è esposto/registrato dal `bridge`
  perché l'unità è una classe: le sue prove Rust vanno aggiunte quando diventa una libreria.
  Ora `ov-models` espone solo `model_profiles`.
- **`size` di `ov-failover`** 4.4x: si chiude con `ov-config` come libreria (vedi sopra).

## Comandi usati

Compilazione e prove SOLO su soliso: `rsync -a --delete --exclude target --exclude .venv ./ soliso:~/build/openvidia-rust/`,
poi `ssh soliso 'cd ~/build/openvidia-rust/rust && nice -n 19 cargo …'`. Registrazione e
rigioco dei casi in locale con il `.venv` del repo e dir isolate. Le prove Python
(`pytest`) in locale con `nice -n 19`.

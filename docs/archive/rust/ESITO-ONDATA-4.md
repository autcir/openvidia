# Esito ondata 4 — `ov-protocol` (parziale)

Ramo `lavoro/rust-ondata-4`, creato da `lavoro/rust-ondata-3` (PR #26). **Niente compilato né provato**
(mandato). Questa ondata è **parziale**: sotto è scritto cosa c'è e cosa no.

## Fatto (in codice, da provare su soliso)

| Modulo | Contenuto |
| --- | --- |
| `sse.rs` | un solo divisore di frame sui byte (`\n`, `\r\n`, `\r`, tagli ovunque), predicato di commit (solo un frame con `data` conta come uscita; commenti e keepalive no), un solo keepalive (`: keepalive\n\n`, 10 s di base), buffer limitato a 1 MiB per frame. Prove: tagli a ogni posizione con byte identici, CRLF, keepalive a tempo simulato, client sparito |
| `compaction.rs` | parte pura: stima (`json.dumps(ensure_ascii=False)` ÷ 4, contata a caratteri con i separatori di Python), `split`, `orphan_free`, `safe_cut`, `trim`, `split_point`, `assemble`, lettura del contesto dal rifiuto, ordine dei budget (override, appreso ×0,8, default) |
| `messages.rs` | richiesta `/v1/messages` → chat: sistema, `tool_use`, `tool_result`, utensili. **Visione:** le immagini passano come `image_url` solo se il chiamante dice «visione: sì» (prova); altrimenti resta il segnaposto di oggi |

## Non fatto

- **`responses`** (~1170 righe: `_build_chat_payload`, `_sanitize_chat_messages`, `_input_to_messages`, conversione risposta e flusso): non portato.
- **`messages` lato risposta** e il flusso SSE chat → eventi Anthropic: non portati; il keepalive che oggi manca in `anthropic_shim` è pronto in `sse.rs` ma non è cablato.
- **Compattazione di rete** (riassunto, cache a rotazione, `_conv_key`, `_fingerprint`, file dei limiti appresi): non portata.
- Il relay non è ancora collegato a `ov-http`/`ov-rotation`: manca il pezzo che unisce `Sender` e `FrameSplitter`.
- Nessun caso registrato né `diff`: stessa situazione dell'ondata 2.

## Punti da controllare

- I numeri attesi in `dumps_length_matches_python` li ho calcolati a mano: vanno confrontati con `json.dumps` vero.
- Float nei messaggi: `py_dumps_len` usa la formattazione di `serde_json`, che può differire da `repr` di Python (`1e-05`, `1e+16`).
- Il contesto per la compattazione si legge ancora dalla funzione `resolve_budget`, non dalla prova: quel collegamento è dell'ondata 5.

Librerie: nessuna nuova. `Cargo.lock` da rigenerare su soliso.

## Seguito (stesso giorno, sul ramo dell'ondata 5)

Aggiunti in `ov-protocol`, sempre non compilati:

- `anthropic.rs`: richiesta → chat (compreso `tool_choice`, `stop_sequences`, visione), risposta chat → Messages, traduttore del flusso (blocchi da 0, terminatore unico, uso reale).
- `responses.rs`: `input` → messaggi, strumenti piatti e annidati, `tool_choice`, `max_output_tokens`, `text.format`, sforzo di ragionamento, risposta non in flusso, traduttore del flusso (`response.created`, `in_progress`, elementi, `completed` con uso finale, `failed`).
- `sanitize.rs`: `_sanitize_chat_messages`, con le immagini conservate solo se serve la visione.

Ancora non portata: la compattazione di rete e il suo uso nel percorso della richiesta.

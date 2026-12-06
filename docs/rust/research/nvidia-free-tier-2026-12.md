# Cosa offre NVIDIA agli sviluppatori, gratis (ricerca del 6 dicembre 2026)

Come leggere: ogni voce dice la fonte, la data in cui l'ho letta (6/12/2026) e se è **primaria** (documentazione o sito NVIDIA) o **secondaria** (forum, blog di terzi). Ho usato solo la ricerca web (estratti dei risultati); **non ho aperto le pagine intere né fatto chiamate vive** all'API. Dove manca la fonte scrivo «non verificato».

## 1. Limiti per chiave

| Dato | Esito | Fonte |
| --- | --- | --- |
| Limite del livello gratuito di build.nvidia.com: 40 richieste al minuto | Riportato da utenti; **secondaria** (forum NVIDIA, utenti, non staff) | <https://forums.developer.nvidia.com/t/is-nim-free/369368>, <https://forums.developer.nvidia.com/t/api-rate-limit/377629.md> |
| Molti utenti chiedono di passare da 40 a 200 al minuto | secondaria; mostra che 40 è il valore comune e che 429 compaiono con catene di chiamate strumento | <https://forums.developer.nvidia.com/t/request-for-nvidia-build-api-rate-limit-increase-40-200-rpm/382866> |
| Aumenti non concessi su account gratuiti personali | un post lo afferma, un altro dice che dipende da modello, uso e traffico: **le due fonti non concordano** | <https://forums.developer.nvidia.com/t/api-rate-limit-increase-is-not-granted-by-requesting-it-here/368420> |
| Il tetto è per account, per chiave o per modello | **non verificato** | nessuna fonte trovata |
| Uso gratuito solo per sviluppo/studio, non produzione | un commentatore lo attribuisce ai termini di servizio; **non verificato** (non ho letto i termini) | <https://forums.developer.nvidia.com/t/is-nim-free/369368> |

Conseguenza per OpenVidia: `MAX_RPM = 28` (`openvidia/proxy_state.py:33`, commento «margin under NVIDIA's 40 RPM») è coerente con le fonti secondarie. Il tetto vero per modello va **misurato** dal prober, non assunto.

## 2. Famiglie di API del catalogo ospitato

| Famiglia | Cosa ho trovato | Fonte | Stato |
| --- | --- | --- | --- |
| Chat/LLM | base `https://integrate.api.nvidia.com`, `POST /v1/chat/completions`, elenco modelli per fornitore | <https://docs.api.nvidia.com/nim/reference/llm-apis.md> | **primaria** |
| Embedding | `POST /v1/embeddings`; tipo `query`/`passage`; modelli visivi con `dimensions` 128-2048 e `modality` text/image/text_image | <https://docs.nvidia.com/nim/nemo-retriever/text-embedding/2.2.0/reference.html>, <https://docs.nvidia.com/nim/cosmos-embed1/1.1.0/api-reference> | **primaria**, ma è la documentazione dei **contenitori** locali: che l'endpoint ospitato la ripeta è **non verificato** |
| Rerank | modelli di riclassificazione (es. `nvidia/llama-nemotron-rerank-vl-1b-v2` nel catalogo); riferimento OpenAPI scaricabile | <https://docs.nvidia.com/nim/nemo-retriever/reranking/2.3/reference.html>, <https://docs.api.nvidia.com/nim/re/reference/retrieval-apis> | **primaria**; percorso ospitato esatto **non verificato** |
| Visione (chat con immagini) | riferimento per contenitori VLM, formato OpenAI con `image_url`; il campo `/v1/models` mostra solo `id`, `object`, `created`, `owned_by` | <https://docs.nvidia.com/nim/vision-language-models/1.7.0/api-reference.html> | **primaria** (contenitori) |
| Voce (ASR/TTS) | **non verificato**: nessun risultato |  | — |
| Codice | nessuna API a parte: sono modelli di chat | — | — |

## 3. Contesto e uscita massima

- Documentazione dei contenitori: il contesto si regola con `NIM_MAX_MODEL_LEN` entro un massimo del modello (note di rilascio: <https://docs.nvidia.com/nim/large-language-models/1.13.0/release-notes.html>). Nel servizio ospitato la modifica non è possibile e **non ho trovato un campo di contesto o di uscita massima in `GET /v1/models`**. Quindi: *il contesto e l'uscita massima veri vanno scoperti per prova*, non letti. Questo è il motivo del prober (sezione nuova del piano, punto 1).
- Uscita massima: nel banco `step-5-preview` ha fermato la risposta a 2000 token (`tok: 2000`, compito `python`): un limite del banco, non del modello.

## 4. Modelli nuovi del mese

- Nessuna fonte datata dicembre 2026 trovata: **non verificato**. Le pagine NVIDIA trovate parlano di Nemotron 3 (Super, Nano) e di un Nemotron 3.5 Lightning ospitato su build.nvidia.com (<https://developer.nvidia.com/topics/ai/nemotron.md>, ultima notizia circa agosto 2026).
- Il solo elenco «di dicembre» che ho è quello del banco: 14 modelli di chat del catalogo vivo del proxy (`banco-partenza-2026-12-06.md`). Per questo il catalogo si scopre da solo ogni giorno: la ricerca web non basta e non è ripetibile.

## 5. Cosa fa il banco di stasera (prova locale, non fonte NVIDIA)

3 modelli su 14 del catalogo vivo rispondono 404 o 400; Kimi 503 dal servizio; Nemotron 3.5 Super VL fa 5 compiti su 6 in 7 s; Inkling 2 small 6 su 6 in 113 s. Dati: ramo `lavoro/banco-partenza`, commit `ae65d33`.

## 6. Lacune da chiudere con prove vive (sessione futura, con limiti)

1. `GET /v1/models` ospitato: quali campi dà davvero (una chiamata).
2. Percorsi ospitati di `embeddings` e rerank: una chiamata ciascuno con una chiave.
3. Visione: una immagine piccola verso `nemotron-3.5-super-vl-120b-a12b` e `cosmos-reason2-8b` (quest'ultimo ha dato 404 nel banco).
4. Tetto per modello: raffica controllata su due modelli con una chiave, registrando i 429.

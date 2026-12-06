# Banco di partenza di OpenVidia, 6/12/2026 sera

Script: `scripts/banco_partenza.py`, solo libreria standard. Dati grezzi: `banco-partenza-2026-12-06.json`.

Ogni modello di chat del catalogo riceve 6 lavori, tutti controllati da una macchina:

| Lavoro | Come si controlla |
|---|---|
| python | funzione per la partita IVA, eseguita con 5 asserzioni |
| sql | query eseguita su SQLite con dati noti |
| rust | dire cosa stampa un programma (risposta attesa `117-9`) |
| revisione | trovare l'iniezione SQL alla riga 3 |
| italiano | riscrittura senza inglese, senza trattino lungo, al massimo 3 frasi |
| strumenti | chiamata a uno strumento con gli argomenti giusti |

Temperatura 0 e un solo giro: è un punto di partenza, non una classifica definitiva. Durata 12,3 minuti, 14 modelli in parallelo.

| Modello | Superati | python sql rust rev ita strum | Tempo totale |
|---|---|---|---|
| thinkingmachines/inkling-2-small | 6/6 | X X X X X X | 113 s |
| nvidia/nemotron-3.5-super-vl-120b-a12b | 5/6 | X X . X X X | 7 s |
| nvidia/nemotron-3-nano-omni-30b-a3b-reasoning | 5/6 | X X . X X X | 7 s |
| nvidia/nemotron-3-ultra-550b-a55b | 5/6 | X X . X X X | 30 s |
| nvidia/nemotron-3.5-lightning-30b-a3b | 4/6 | X X . X . X | 9 s |
| stepfun-ai/step-5-preview | 4/6 | . X X X E X | 376 s (un'attesa scaduta) |
| nvidia/nemotron-3.5-bolt-e4b | 3/6 | . X . X . X | 18 s |
| poolside/laguna-xs-2.1 | 2/6 | . X . X . . | 8 s |
| moonshotai/kimi-k3.1-pro | 2/6 | X E E X E E | 125 s (503 dal lato NVIDIA) |
| minimaxai/minimax-m3.1-flash | 2/6 | E E . X X E | 683 s (attese scadute) |
| google/gemma-3-12b-it | 0/6 | tutti 404 | nel catalogo ma non servito |
| nvidia/cosmos-reason2-8b | 0/6 | tutti 404 | nel catalogo ma non servito |
| mistralai/mistral-large-4-1t-a52b | 0/6 | tutti 400 | richiesta rifiutata |
| z-ai/glm-5.3-flash | 0/6 | attese scadute | |

Legenda: X superato, . risposta sbagliata, E errore o attesa scaduta.

Prova di carico con «Rispondi solo: ok»:

| Modello | 10 insieme | 30 insieme | 60 insieme |
|---|---|---|---|
| Nemotron 3 Ultra | 10/10, 0,8 s | 30/30, 1,6 s | 60/60, 2,3 s |
| Inkling 2 small | 10/10, 0,6 s | 30/30, 1,9 s | 60/60, 2,3 s |

Cosa ne segue:
- **Codice:** l'agente `er0s-codice-nv` passa a Inkling 2 small.
- **Lavori rapidi:** il nuovo agente `er0s-veloce-nv` va su Nemotron 3.5 Super VL, che fa 5 su 6 in 7 secondi.
- **Kimi, MiniMax e GLM:** fuori dagli agenti finché un banco non li rimette in alto.
- **Catalogo:** espone modelli che NVIDIA non serve (404) o rifiuta (400). Da togliere da soli dopo un controllo.
- **Carico:** 60 richieste insieme passano tutte. Il collo di bottiglia non è OpenVidia: si possono tenere molte più sessioni su OpenVidia che su un fornitore gratuito.

# Prova viva dei tre client, 2026-12-13

Binario: `openvidia-rs 3.0.2` installato in `~/.local/bin/openvidia-rs`, PID 2558967
(avviato alle 17:01 con `install.sh --service`, quindi con le correzioni dei log del
13 dicembre). Rami `lavoro/log-fix` e `lavoro/plugin-manifest`.

Chiude il buco P0 del piano in `docs/archive/reports/REVISIONE-ABLATIVA-FINALE-2026-12-09.md`:
«Prova viva dei tre programmi client».

## Metodo

Ogni client gira con `openvidia-rs run <cli>`, che punta il figlio al proxy per ambiente
e **non scrive nessun file di configurazione**. Le prove stanno in
`/tmp/opencode/prova-clienti`. Il proxy è quello di produzione sulla 1919, con le 30
chiavi vere: nessuna chiave finta, perché una chiave finta non prova la rotta vera.

Codice del compito: minuscolo e verificabile a occhio. Ogni client legge un file di
istruzioni e scrive un numero in un file.

## Esito

| Client | Rotta | Comando | Risultato | File scritto | Verdetto |
|---|---|---|---|---|---|
| OpenCode 2.5.1 | `chat/completions` | `run opencode --standalone run --model openvidia/stepfun-ai/step-5-preview` | risposta completa | `esito.txt` = `4` (2+2) | PASS |
| Codex CLI 0.177.3 | `responses` | `run codex exec --sandbox workspace-write` | risposta completa, 22.195 token | `somma.txt` = `42` (7*6) | PASS |
| Claude Code 2.1.346 | `messages` | `run claude -p --permission-mode acceptEdits` | risposta completa | `finale.txt` = `81` (9*9) | PASS |

Le tre rotte dell'architettura sono quindi attraversate da un client vero, non da curl:
`chat/completions` da OpenCode, `responses` da Codex, `messages` da Claude Code.

## Traffico registrato

132 campioni in `/ops/traffic` nella finestra delle prove:

```text
esiti:            complete 129, client_disconnected 3
errori HTTP:      nessuno
```

I `client_disconnected` sono i client che chiudono la connessione alla fine del turno,
non guasti: è la stessa voce che la correzione di oggi toglie dal calcolo
dell'affidabilità.

## Due difetti trovati e non ancora corretti

1. **Codex e Claude Code non scrivono senza un permesso esplicito.** Con i valori di
   base `openvidia-rs run codex` e `run claude` rispondono, ma il file non compare: il
   sandbox di Codex è in sola lettura e Claude Code in `-p` non ha `acceptEdits`. Serve
   `--sandbox workspace-write` e `--permission-mode acceptEdits`. La tabella `defaults`
   in `run.rs` non lo dice: la nota di Codex parla solo del blocco provider.
2. **Codex non parte senza provider in `~/.codex/config.toml`**, anche con
   `OPENAI_BASE_URL` impostata: risponde `Error: Not logged in`. La nota lo dice, ma è
   un avviso stampato dopo l'avvio, non un blocco all'avvio. Con il blocco provider
   nella sua home isolata parte.

Nessuno dei due è un difetto del proxy: sono difetti di `run.rs` e della sua
documentazione. Vanno in un ticket a parte.

## Cosa non è stato provato

- Antigravity (Cloud Code), che è il quarto target di `run.rs`: richiede un accesso
  Google e un secondo account, quindi è una prova che spetta a Ciro.
- Il throughput sotto carico e il comportamento SSE con molti client in parallelo.
- La dashboard con un client vero, che ha già il suo collaudo del 9 dicembre.

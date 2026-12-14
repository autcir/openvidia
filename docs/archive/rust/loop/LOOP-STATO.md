# OpenVidia miglioramenti: stato del ciclo

Il ciclo e' descritto in `docs/rust/LOOP-MIGLIORAMENTI-35.md`. Questo file
riporta il punto raggiunto e cosa serve per continuare, cosi' un altro agente
puo' riprendere senza chiedere.

## Fatto

- Punto 1, metriche vere: commit `40a45d4`, checklist `5db475d`.
  `/api/status` espone lo stato del breaker, `/api/stats` rotazioni vere e
  chiave attiva, `/api/keys/stats` l'ultimo modello servito per chiave.
- Punto 2, vision: immagini nei shim solo con una prova `vision=true` fresca da
  `model-proof.json`; Responses ora traduce `input_image`, non lo scarta.
  Test: `messages_forwards_images_only_with_fresh_vision_proof`,
  `responses_forwards_images_only_with_fresh_vision_proof`,
  `input_images_follow_the_vision_proof`.

## Vincoli

- Un punto per commit, test mirato, workspace, Clippy, fmt, gitleaks e push.
- Se un punto richiede una dipendenza nuova, una decisione di prodotto o una
  modifica alla produzione fuori dal repo, va segnato `blocked` con il motivo.
- Non toccare `~/.config/openvidia` nei test: usare directory temporanee.

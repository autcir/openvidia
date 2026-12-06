# Casi che mancano

- Nessun caso è registrato: questa macchina non esegue Python. I casi sono letti dal codice.
- `is_resource_exhausted` con JSON non standard accettato da Python (`NaN`, `Infinity`) e
  corpi con codifica UTF-16/32: non coperti (serde_json li rifiuta, il ripiego a sottostringa
  può differire solo sul testo `request limit reached`).
- `try_fallback` (rete) e il semaforo non hanno caso registrabile: sono coperti da prove Rust.
- `EndpointBreaker` è nuovo (nessun originale): i suoi casi sono solo prove Rust.

# Esito ondata 6 — banco in continuo e pacchetto (molto parziale)

Ramo `lavoro/rust-ondata-6`, creato da `lavoro/rust-ondata-5` (PR #28). **Niente compilato né provato.**

## Fatto

- `ov-probe/src/proposal.rs`: dalle righe del banco (modello, tipo, compiti, tasso di successo, tempo mediano) a un file di **proposta** `instradamento.proposto.json`: ordine per successo poi per velocità, esclusi i modelli con meno di 3 compiti o sotto la soglia, e il file dichiara di essere da applicare a mano. OpenVidia non lo applica.

## Non fatto

- Il **banco** vero (eseguire i compiti sui modelli, in continuo): non portato. Oggi è `scripts/banco_partenza.py` sul ramo `lavoro/banco-partenza`, che qui non c'è.
- **`cargo-dist`**, attestazioni e checksum: non configurati. Il file di configurazione di `cargo-dist` si genera con lo strumento stesso (non installato qui, e non posso lanciarlo): va creato su soliso con `cargo dist init`.
- Documenti di rilascio e la regola di ritorno alla versione precedente: da scrivere insieme ai pacchetti.

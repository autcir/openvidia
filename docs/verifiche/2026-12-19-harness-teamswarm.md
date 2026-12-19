# Native TeamSwarm harness verification (2026-12-19)

Branch `lavoro/harness-nativo`, crate `ov-harness` in `openvidia`.

## Automated checks

- `cargo fmt --all`
- `cargo clippy -p ov-harness --all-targets --offline -- -D warnings`: green.
- `cargo test -p ov-harness --offline`: green, including the full round with
  gate correction, file perimeter, vague-order refusal, votes, guard and
  noticeboard tests.
- `cargo build -p ov-harness --bins --offline`: `openvidia-harness` and
  `teamswarm` built.

## Live run with real free OpenCode workers

Test repository `~/.cache/harness-prova/real-two`, two orders `alpha` and
`beta` (`modello: opencode/deepseek-v4.1-flash-free`), two workers in parallel:

```text
teamswarm docs/squadra/giro-1 --parallelo 2 --minuti 5
alpha: opencode/deepseek-v4.1-flash-free: alpha.txt [senza voce di roadmap]
beta: opencode/deepseek-v4.1-flash-free: beta.txt [senza voce di roadmap]
avvio alpha
avvio beta
fine alpha: applicato, 0 min
fine beta: applicato, 0 min
```

- Files produced and applied: `alpha.txt` with `alpha`, `beta.txt` with `beta`.
- `RAPPORTO.md` written with both sections, LEARNED and code blocks.
- `--stato`: 2 workers `done`.
- `--voto`: two rows with vote 7.2 (quality 9.0, productivity 1.5, discipline
  10.0, honesty 7.0), computed with the TeamSwarm formula.
- No Node process in the round; the CLI and engine are the Rust `teamswarm`
  binary and the worker is the `opencode run` process.

Single-order run with real OpenCode (`real-repo`, 1 min 33 s): `hello.txt`
applied, gate green, exit 0. The first attempt showed that
`opencode run --session` requires an id starting with `ses`; fixed in
`ses_giro_<giro>_<role>_<ts>` and re-verified.

## Parallel round with fake OpenCode workers

Fixture `live-repo`: `--controlla` ok, `--parallelo 2` applied both files,
report and state written, `--guardia --una-volta` closed both workers once,
`--scrivi-a` and `--posta` worked.

## Rune

`openvidia-harness --snap` on the live round state: Board and Workers scenes
show both workers `done`, with report, readable log tail and Stop; Board has
`Avvia giro` which starts `swarm::run_round` from the native runtime.
Snapshots: `~/.cache/harness-prova/native-board.png` and `native-workers.png`.

## Additional native commands

`--bozza`, `--lezione`, `--sincronizza`/`--verifica`, `--installa-timer`,
`--roadmap`, `--grafo`, `--sonda`, `--limiti`, `--benchmark-pubblici`,
`--ottimizza`, `--prova-guardia` and noticeboard task commands are wired into
the `teamswarm` CLI. Guard adds weak-proof rule g and still keeps the same log
format. Final `cargo fmt`, Clippy `-D warnings` and the full `ov-harness` test
suite are green.

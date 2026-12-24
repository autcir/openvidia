# Write an order

An order is a small Markdown file that tells one worker what to change and how the result is checked.
Orders that can run together sit in one folder, called a round. This page takes a tiny Python project
from a failing check to a fixed file.

You need Git, [OpenCode](https://opencode.ai), and OpenVidia running, with a key added and a model
picked in the dashboard. `openvidia-rs setup` connects OpenCode to it. Then build the `teamswarm` command from this repository:

```bash
cargo build --release -p ov-harness --bins
```

## 1. Say how the project is checked

`.teamswarm/config.json` holds the gate: the commands that must pass before a change is taken. `when`
is a regular expression on the changed files.

```json
{
  "description": "a price list",
  "rounds": "rounds",
  "gate": [
    {
      "name": "prices",
      "when": "^prices\\.py$",
      "command": ["python3", "test_prices.py"],
      "seconds": 20
    }
  ]
}
```

## 2. Write the order

Save this as `rounds/giro-1/prices.md`. The file name is the name of the worker: lower case letters,
digits and dashes, at most 20 characters. Round folders are named `giro-` and a number.

```markdown
---
model: auto
kind: file
files:
  - prices.py
read:
  - test_prices.py
---
GOAL: make `total` in `prices.py` do what its docstring says.

1. Read `prices.py` and `test_prices.py`.
2. Fix the body of `total` in `prices.py`. Keep its name, its argument and its docstring.

CHECK:
- `python3 test_prices.py` prints a line that starts with `ok`.
```

- `files` is the whole perimeter: a change to any other file is left out.
- `read` is what the worker should look at without changing it.
- `model: auto` picks a free model that answers. Write a model name to choose it yourself.
- Steps are numbered, and every line under `CHECK:` starts with `- `.

## 3. Check it, then run it

Commit first: a round starts from a clean working tree.

```bash
teamswarm --check rounds/giro-1                # says what is wrong, starts nothing
teamswarm rounds/giro-1 --parallel 2 --minutes 10
```

Each worker edits its own copy. When the gate passes, its files are copied into your working tree and
nothing is committed: read `git diff`, then keep it or drop it. `RAPPORTO.md` in the round folder says
what each worker did, and `openvidia-harness` shows the same round in a window.

Some messages are still in Italian. The Italian names of the options and of the keys (`modello`,
`tipo`, `file`, `leggi`, and `giri`, `cancello`, `nome`, `quando`, `comando`, `secondi` in the
configuration) keep working.

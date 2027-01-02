# Run a team of workers

`openvidia-rs team` runs several [OpenCode](https://opencode.ai) workers on one Git project. You write
what each one must do. Each worker edits its own copy of the project, your checks run on the copy, and
only a change that passes reaches your files. Nothing is committed.

You need Git, OpenCode 2 or later, and OpenVidia running with a key and a model selected.
`openvidia-rs setup` connects OpenCode to it.

This page takes a tiny Python project from a failing check to a fixed file.

## 1. Say how the project is checked

`openvidia-rs team init` writes `.openvidia/team.json` with a first guess. For this project it holds:

```json
{
  "check": [
    {
      "name": "prices",
      "when": ["prices.py"],
      "command": ["python3", "test_prices.py"],
      "seconds": 20
    }
  ]
}
```

| Key | Meaning |
|---|---|
| `check[].when` | Patterns on the changed files. Leave it out to run the check every time |
| `check[].command` | The program and its arguments. There is no shell |
| `check[].seconds` | Time limit, 300 when left out |
| `link` | Ignored folders the checks need, such as `["node_modules"]`. They are linked into the copy only while the checks run |

In patterns `*` stays inside one folder and `**` crosses folders.

The checks run code that a model has just written, with your user's permissions. Give a team only
projects where you would run `npm test` or `cargo test` on a stranger's patch, or run it in a container.

## 2. Write the orders

A round is a folder of orders that can run together. Save this as `rounds/1/prices.md`. The file name is
the name of the worker: lower case letters, digits and dashes, at most 20.

```markdown
---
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

- `files` is everything the worker may change. Any other change is thrown away and reported.
- `read` is what it should look at first.
- `model` is optional. Without it the worker uses the model selected in the dashboard, with its
  rotation and fallback. Write `provider/model`, as OpenCode names it, to pick another one.
- Say exactly what to do. A small model takes "consider" or "if you want" badly, and `check` warns
  about such words.

Two orders of one round cannot change the same file.

## 3. Check, run, read

Commit first. Workers start from the last commit, and a round refuses to touch files with changes that
are not committed.

```bash
openvidia-rs team check rounds/1                          # says what is wrong, starts nothing
openvidia-rs team run rounds/1 --parallel 2 --minutes 10
git diff                                                  # keep it or drop it
```

A worker whose change fails a check gets the output back and tries again, three attempts in all. A
change that never passes stays out, and its patch is kept next to the log.

`REPORT.md` in the round folder says what each worker did. A change that no check covers is applied and
marked `NO CHECK`. The checks see one change at a time, so run the whole test suite at the end.

Run the same round again after an interruption: applied orders are skipped until you edit them, or until
you pass `--again`. `openvidia-rs team status rounds/1` shows the saved results.

## Limits of a worker

A worker can read and search its copy and edit the files of its order. It cannot run commands, read
`.env` files or leave the copy. The copy has no Git remote. An order cannot name `.git`, `.env*`,
`.openvidia`, `.opencode` or `opencode.json`. Stopping the command stops the workers and the checks.

Logs, patches and results are in `~/.cache/openvidia/team`. Set `OPENVIDIA_TEAM_DIR` to move them, and
`OPENVIDIA_OPENCODE` when OpenCode is not in the `PATH`.

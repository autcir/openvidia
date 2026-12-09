# Rollback to the Python front end

The Rust binary is the current implementation. The last Python tree is kept as
the branch `python` and the annotated tag `python-final`, both at `e36ec6d`.
The Python package reads and writes the same `~/.config/openvidia` files, so
rollback does not require moving or converting the key store.

`main` intentionally no longer contains the Python package. The archive is a
separate tree, not a runtime dependency of the Rust binary.

## Order

The one-command path:

```bash
scripts/torna-a-python.sh --prova   # print the commands, change nothing
scripts/torna-a-python.sh           # stop Rust, start the archive, verify /health
scripts/torna-a-python.sh --rust    # stop the archive process, restore Rust
```

The script records the Python PID in
`~/.local/state/openvidia/python-rollback.pid`, writes its output to
`python-rollback.log`, and restores Rust on its own if the archive does not
answer `/health`.

Manual path:

1. Stop the Rust service and confirm the port is free:

   ```bash
   systemctl --user disable --now openvidia-rs.service
   ss -ltnp 'sport = :1919'
   ```

2. Install the archived tree in an isolated worktree and start it:

   ```bash
   git worktree add ~/.local/share/openvidia-python python-final
   cd ~/.local/share/openvidia-python
   uv sync --frozen
   uv run openvidia foreground
   ```

   If the previous Python virtual environment is still present, start its
   `openvidia` executable directly. Do not replace the Rust configuration
   directory.

3. Open the dashboard, check `/health`, then send one real request through the
   client you use.

Never run both services together. The Rust unit declares
`Conflicts=openvidia.service`, but stopping one before starting the other is the
actual safety step.

## What the Rust binary wrote

- `keys.json`, `keys.json.bak`, `control_token`: same JSON and plain-text
  formats as Python.
- `model_options.json`, `active_model`, `presets.json`, `compaction.json`,
  `timeouts.json`, `model_limits.json`, `model-validation.json`,
  `build-catalog.json`: same schemas; catalog cache is schema 2.
- OpenCode JSON and Jcode TOML outside the configuration directory: edited with
  a backup next to the file (`.bak-<timestamp>`), and the Jcode edit preserves
  comments through `toml_edit`.

If a file is unreadable after a downgrade, restore the newest adjacent backup
and retry. Do not delete `keys.json` or `control_token`: both front ends use the
same ones.

## Back to Rust

Stop the recorded Python process, then enable and restart the Rust unit:

```bash
scripts/torna-a-python.sh --rust
curl -fsS http://localhost:1919/health
```

The Rust and Python front ends must never listen on port 1919 at the same time.

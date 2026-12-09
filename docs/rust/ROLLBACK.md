# Rollback to the Python package

The Rust binary and the Python package are two front ends over the same state.
Both read and write `~/.config/openvidia`, both use port 1919, and both expect
the same `keys.json` and `control_token`. Keeping the Python package installed
is the rollback path for the first release (ADR-006).

## Order

1. Stop the Rust service and confirm the port is free:

   ```bash
   systemctl --user disable --now openvidia-rs.service
   ss -ltnp 'sport = :1919'
   ```

2. Start the Python service, or run it in a terminal:

   ```bash
   systemctl --user enable --now openvidia.service
   # or: ./install.sh --headless --service
   ```

3. Open the dashboard and check `/health`, then send one real request through
   the client you use.

Never run both services together. The Rust unit declares
`Conflicts=openvidia.service`, and the launcher refuses a port owned by another
service, but the check is not a substitute for stopping one before starting the
other.

## What the Rust binary wrote

- `keys.json`, `keys.json.bak`, `control_token`: same JSON and plain-text
  formats as Python.
- `model_options.json`, `active_model`, `presets.json`, `compaction.json`,
  `timeouts.json`, `model_limits.json`, `model-validation.json`,
  `build-catalog.json`: same schemas; catalog cache is schema 2.
- OpenCode JSON and Jcode TOML outside the config directory: edited with a
  backup next to the file (`.bak-<timestamp>`), and the Jcode edit preserves
  comments through `toml_edit`.

If a file is unreadable after a downgrade, restore the newest adjacent backup
and retry. Do not delete `keys.json` or `control_token`: the Python package
uses the same ones.

## Checksums

Every release publishes a `.sha256` next to the tarball. Verify before install:

```bash
sha256sum -c openvidia-rs-<version>-x86_64-unknown-linux-gnu.tar.gz.sha256
```

The release has no self-update in the first version (ADR-004). Install the new
tarball over the old binary, then restart the user service.

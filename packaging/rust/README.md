# OpenVidia, pure Rust binary

Linux x86_64 tarball for the Rust implementation of OpenVidia. It speaks the
same OpenAI, Anthropic and Responses endpoints as the archived Python front end
and reads the same `~/.config/openvidia` directory: `keys.json`,
`control_token`, `model_options.json`, `build-catalog.json`, `cli_targets.json`
and the rest.

The binary serves the dashboard in the system browser. There is no embedded
native window and no tray in this release (ADR-003).

## Install

```bash
tar -xzf openvidia-rs-<version>-x86_64-unknown-linux-gnu.tar.gz
cd openvidia-rs-<version>-x86_64-unknown-linux-gnu
sha256sum -c ../openvidia-rs-<version>-x86_64-unknown-linux-gnu.tar.gz.sha256
./install.sh             # binary and unit only
./install.sh --service   # also enable and start the user service
```

`install.sh` writes `~/.local/bin/openvidia-rs` and
`~/.config/systemd/user/openvidia-rs.service`. It never uses root.

## First run

```bash
openvidia-rs setup      # OpenCode and Jcode config, with backups
openvidia-rs            # open the dashboard with a one-time token in the URL
openvidia-rs foreground # own the proxy in this terminal
openvidia-rs run codex  # process-local variables for one CLI
```

`openvidia-rs setup` backs up every file it changes and is idempotent: a second
run with no user changes writes nothing and creates no new backup.

## Verify

```bash
openvidia-rs --version
curl -s http://localhost:1919/health
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:1919/api/status  # 401
```

The launcher opens `http://localhost:1919/?token=…`; the token is read from
`~/.config/openvidia/control_token` and is never printed.

## Roll back to Python

See `ROLLBACK.md`. The Python tree is archived on branch `python` and tag
`python-final`, and shares the same configuration directory. Stop the Rust unit
before starting the Python service; never run both on port 1919.

## Build from source

```bash
packaging/rust/package.sh <version>
```

The script runs `cargo build --release --locked`, stages the binary, installer,
unit, README, rollback note and license, then writes the tarball and its SHA-256
under `rust/target/package/`.

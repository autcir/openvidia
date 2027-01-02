# TeamSwarm

![Rust](https://img.shields.io/badge/Rust-1.99%2B-orange?logo=rust&logoColor=white)
![License: MIT](https://img.shields.io/badge/License-MIT-yellow)
![Stars](https://img.shields.io/github/stars/autcir/teamswarm?style=social)
![Last Commit](https://img.shields.io/github/last-commit/autcir/teamswarm)
[![Release](https://img.shields.io/github/v/release/autcir/teamswarm)](https://github.com/autcir/teamswarm/releases)

**One local address for all your AI models. Point your coding tool at it once, change provider whenever you want.**

<p align="center">
  <img src="rust/crates/ov-app/web/assets/dashboard.webp" alt="The TeamSwarm dashboard: the proxy running, the active model and the list of recent chat models" width="800">
</p>

TeamSwarm is a small program that runs on your computer and gives OpenCode,
Codex CLI, Claude Code, the Antigravity desktop app and any OpenAI-compatible
client a single endpoint, `http://127.0.0.1:1919/v1`. Behind it you connect the
providers you have a key for: NVIDIA NIM, OpenRouter, TokenRouter and
Experiential.

- **One setup.** `teamswarm setup` configures OpenCode and Jcode and backs up
  every file it changes.
- **Several keys per provider.** It rotates them and tracks cooldowns and requests
  per minute, so one failing key does not stop you.
- **It tells you who answered.** Failover to another provider is off until you
  write it down, and the response headers name the provider and the model that
  served the request.
- **It gives up in time.** Slow or broken models are skipped, with timeouts per
  model instead of a client that hangs.
- **You can see it.** A local dashboard shows keys, models, health and the live
  log. There is no telemetry.

It is one Rust binary, without Python, Docker or a database.

You use your own keys, and the terms of your provider account apply, for NVIDIA the
[API Trial Terms](https://assets.ngc.nvidia.com/products/api-catalog/legal/NVIDIA%20API%20Trial%20Terms%20of%20Service.pdf).

**This project is built by directing AI coding agents**, with tests and checks
on every change. That makes outside eyes valuable: try to break it and
[open an issue](https://github.com/autcir/teamswarm/issues/new/choose), or tell us
how you use it in the [discussions](https://github.com/autcir/teamswarm/discussions).

`main` is the Rust implementation. There is no Python runtime and no PyO3 in
the workspace. The last Python tree is archived on the `python` branch and the
`python-final` tag.

Up to 4.2.0 this project was called OpenVidia. The command `openvidia-rs` still works, and the names your
settings depend on did not change: `~/.config/openvidia`, the `OPENVIDIA_*` variables, the `X-OpenVidia-*`
headers and the model name `openvidia`. Coming from 4.x, run the installer with `--service` to move to
`teamswarm.service`.

The public page of the project is [teamswarm.studiocentos.com](https://teamswarm.studiocentos.com);
its source lives in `site/`, and GitHub Pages serves it from the `pages` branch.

---

## Quick Start

### One command (Linux x86_64)

```bash
curl -fsSL https://raw.githubusercontent.com/autcir/teamswarm/main/scripts/get.sh | sh
teamswarm setup    # configures OpenCode and Jcode if you have them
teamswarm          # opens the dashboard: add your first provider key, then pick a model
```

[`scripts/get.sh`](scripts/get.sh) downloads the tarball of the latest release (or `OPENVIDIA_VERSION`), checks it
against the release's `.sha256` file, unpacks it in a temporary folder and runs the `install.sh` inside it. Nothing
is installed when the checksum differs. It never uses root. Add `| sh -s -- --service` to also enable and restart
the systemd user service. `sh scripts/get.test.sh` tests it against a fake release.

### Release tarball

```bash
# latest published release
V=$(curl -sL https://api.github.com/repos/autcir/teamswarm/releases/latest \
  | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p')
BASE=https://github.com/autcir/teamswarm/releases/download/v$V
curl -LO $BASE/teamswarm-$V-x86_64-unknown-linux-gnu.tar.gz
curl -LO $BASE/teamswarm-$V-x86_64-unknown-linux-gnu.tar.gz.sha256
sha256sum -c teamswarm-$V-x86_64-unknown-linux-gnu.tar.gz.sha256
tar xzf teamswarm-$V-x86_64-unknown-linux-gnu.tar.gz
cd teamswarm-$V-x86_64-unknown-linux-gnu
./install.sh --service
teamswarm setup
```

The installer writes `~/.local/bin/teamswarm`, the old name `openvidia-rs` as a link to it, and the systemd user unit. It
never uses root. The tarball also carries `logo.png`.

### Windows

Windows gets the same proxy in a zip.

```bash
V=$(curl -sL https://api.github.com/repos/autcir/teamswarm/releases/latest \
  | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p')
curl -LO https://github.com/autcir/teamswarm/releases/download/v$V/teamswarm-$V-x86_64-pc-windows-gnu.zip
```

Extract the zip and run
`powershell -ExecutionPolicy Bypass -File .\install.ps1` inside the extracted
folder. The script copies the binary under your user profile and adds it to your
PATH; it needs no administrator rights. Then `teamswarm setup` and
`teamswarm`, as on Linux, with no service manager. Keys and configuration
live in `%APPDATA%\openvidia`. The full guide ships inside the zip as
`README-WINDOWS.md`.

The Windows package is produced from Linux with MinGW-w64 by
`packaging/windows/package.sh`, which takes the exe built with
`cargo build --release --target x86_64-pc-windows-gnu`. Every
release carries the zip next to the Linux tarball.

### From source

```bash
git clone https://github.com/autcir/teamswarm.git
cd teamswarm
./install.sh              # build the release binary and install it for this user
./install.sh --service    # also enable and restart the user service
```

`./install.sh` builds from source. With [rustup](https://rustup.rs) the pinned
toolchain (`rust/rust-toolchain.toml`) is installed for you; without it, Rust
1.99 or newer is required.
Python and Node are not required to run the proxy. Node is used only by the
dashboard behavior tests.

---

## Plugins

[`plugins/`](plugins/) holds plugins for tools that use TeamSwarm. The first one is **TeamSwarm Board** for Antigravity: swarm workers on the models that are alive, plus a side panel with Bench, Providers and Brain tabs. The Bench tab reads TeamSwarm's live traffic, so it lists the models the proxy actually serves with reliability, p95 TTFT and tokens per second, next to a daily quality score measured on real coding tasks. The dashboard shows the same quality in its Daily bench cell, and a nightly systemd timer keeps it fresh. See [plugins/README.md](plugins/README.md).

## Commands

| Command | Description |
|---------|-------------|
| `teamswarm [--port N]` | Start the proxy if needed and open the dashboard in the browser |
| `teamswarm foreground [--port N]` | Run the server in the foreground |
| `teamswarm serve [--port N]` | Alias of `foreground` |
| `teamswarm setup` | Configure OpenCode and Jcode, with backups |
| `teamswarm run <cli> [args]` | Run a client against the proxy for one process: `opencode`, `codex`, `claude`, `antigravity` or `jcode` |
| `teamswarm team <command>` | Run several OpenCode workers on one project, each change checked before it is applied. See [docs/TEAM.md](docs/TEAM.md) |
| `teamswarm --version` | Print the installed version |

The dashboard URL carries a one-time token in the query string. The page moves
it into `sessionStorage` and removes it from the visible URL. The token is never
printed.

`update` is not part of the Rust binary. Replace the tarball and restart the
user service. See [rollback](docs/rust/ROLLBACK.md).

---

## Client setup

`teamswarm setup` configures OpenCode and Jcode, backing up each file it
changes. A second run with no user changes writes nothing.

OpenCode manual configuration:

```json
{
  "provider": {
    "openvidia": {
      "npm": "@ai-sdk/openai-compatible",
      "options": { "apiKey": "ignored", "baseURL": "http://localhost:1919/v1" },
      "models": { "openvidia": { "name": "TeamSwarm", "tools": true } }
    }
  },
  "model": "openvidia/openvidia"
}
```

Codex CLI:

```bash
teamswarm run codex
teamswarm run codex exec --sandbox workspace-write "fix the failing test"
```

TeamSwarm is passed to Codex as its provider on the command line, for that run
only: `~/.codex/config.toml` is not edited. Codex starts in a read-only sandbox,
so an answer that has to write a file needs `--sandbox workspace-write`.

Claude Code:

```bash
export ANTHROPIC_BASE_URL=http://localhost:1919
export ANTHROPIC_API_KEY=ignored
claude --model openvidia
```

In `-p` (print) mode Claude Code cannot write files unless the call allows it:
pass `--permission-mode acceptEdits`. Measured on 13 December, same shape as Codex.

Antigravity desktop:

```bash
teamswarm run antigravity
```

The app starts with `CLOUD_CODE_URL` pointing at the proxy. Sign-in, plan and
plugins still come from Google; every generation is answered by your models:
NVIDIA models through the key rotation, and Claude (`claude-*`) through an
Anthropic API key kept in the file `anthropic_key` of the config directory.
Sub-agents that ask for a Google model are answered by `openvidia` or by the
model named in `OPENVIDIA_CLOUDCODE_FALLBACK`. Options, limits and the
diagnostic dump are in [docs/antigravity/USO.md](docs/antigravity/USO.md).

OpenCode can also use the live catalog directly. Select a model in the
dashboard or use `openvidia/openvidia` to follow the active selection.

---

## How it works

```text
Client -> localhost:1919/v1 -> TeamSwarm -> NVIDIA NIM      (legacy ids, on-nim/)
                              |           |-> OpenRouter    (on-opr/)
                              |           |-> TokenRouter   (on-tkr/)
                              |           `-> Experiential  (on-exp/)
                              |-- chat/completions: OpenCode, OpenAI clients
                              |-- responses: Codex adapter
                              |-- messages: Claude Code adapter
                              `-- models: merged live catalogs plus Build metadata
```

Requests pass through provider selection, endpoint selection, key rotation, model
profiles and, for chat, the optional provider fallback. A request is never
replayed after output has reached the client.

- **Providers.** The prefix of the model id chooses the provider, and each one has its
  own keys, health and catalog. Only free models are listed by default.
- **Routing.** A request that names a `provider/model` is never rewritten. The alias
  `openvidia` picks a model from the kind of work in the request.
- **Rotation.** A failing key is set aside and the next one is tried, within a bounded
  number of attempts and a timeout per model.
- **Fallback.** Off by default. When you turn it on, the response headers name the model
  that really answered.
- **Compaction.** A history that is too long is summarized or trimmed before it is sent
  to NVIDIA NIM.

The details of each step are in [docs/HOW-IT-WORKS.md](docs/HOW-IT-WORKS.md).

---

## Dashboard

`teamswarm` opens the dashboard in your browser. There is no native window or
tray.

| Section | Contents |
|---------|----------|
| Status | Proxy state, port, active model, thinking and effort for the active model, fallback, start/stop/restart |
| Stats | Requests, success, rotations, cooldowns, RPM |
| Models | Tested tools, Recent, Favorites, All, provider filter, search and checks, model logos, Antigravity list scope, p95 TTFT and tokens/s from live traffic |
| Keys | NVIDIA NIM per-key health, cooldown, RPM, add and remove |
| Providers | Per-provider pools, endpoint health, catalog counts, add and remove provider keys |
| Model health | Per-model reliability, p95 TTFT and tokens/s from live traffic |
| Activity | Live SSE log stream |
| Daily bench | Quality score from the daily coding bench, marked stale after 24 hours |
| CLI Setup | Copy-paste snippets for the supported clients |

The default **Tested tools** view requires fresh local evidence of streaming,
a forced tool call and a tool-result round trip. It is evidence, not a quality
ranking. A model can be listed by NVIDIA and still return 404 or time out.

---

## Documentation

| Page | Contents |
|------|----------|
| [How it works](docs/HOW-IT-WORKS.md) | Routing, providers, rotation and timeouts, thinking, fallback, compaction |
| [Team](docs/TEAM.md) | Several OpenCode workers on one project: orders, checks, limits |
| [Configuration](docs/CONFIGURATION.md) | Files in `~/.config/openvidia/`, environment variables, timeouts |
| [API](docs/API.md) | Every HTTP route and which ones need the control token |
| [Smart routing](docs/rust/SMART-ROUTING.md) | How the `openvidia` alias chooses a model, and the route file |
| [Antigravity](docs/antigravity/USO.md) | Options and limits of the Antigravity desktop adapter |
| [Rollback](docs/rust/ROLLBACK.md) | Going back to the archived Python version |
| [Contributing](.github/CONTRIBUTING.md) | Building, tests, workspace layout and pull requests |
| [Changelog](CHANGELOG.md) | What changed in each version |

## Security

The proxy binds loopback only. See [SECURITY.md](SECURITY.md) before exposing
it through a proxy, tunnel or shared host. Report vulnerabilities privately,
not in a public issue.

## License

MIT.

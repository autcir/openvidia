# Plugins

Plugins for tools that use OpenVidia. Each folder is a self-contained plugin with its own installer notes.

| Plugin | For | What it does |
|---|---|---|
| [`team`](team/) | Antigravity, Claude Code, Codex | Runs swarm workers on the OpenVidia models that are alive, picked by job and spread over providers. Adds a Team side panel with Bench, Providers and Brain tabs next to the native swarm panel. |
| [`openvidia-usage`](openvidia-usage/) | any coding agent | Teaches the agent the endpoint, the live model list, how to pick a model per job, how to spread parallel workers over providers, and what to do on a 429 or a quota end. |

The repo root holds the marketplace index, [`.claude-plugin/marketplace.json`](../.claude-plugin/marketplace.json), with both plugins. NVIDIA's own catalog of official skills is described in [NVIDIA-SKILLS.md](NVIDIA-SKILLS.md).

### Why `team` carries two `plugin.json` files

The three hosts do not read the same file:

| Host | Reads |
|---|---|
| Antigravity | `plugins/team/plugin.json` (root only; it has no fallback) |
| Claude Code | `plugins/team/.claude-plugin/plugin.json` |
| Codex | `plugin.json` at the root only with the Agent Plugins v1 `$schema`, otherwise `.claude-plugin/plugin.json` |

So `team` keeps both, byte for byte identical, and Antigravity's `suggestedPrompts` lives in the one every host ends up reading. `scripts/check-skills.mjs` fails when a plugin has a root manifest and the two disagree, naming the fields, so a field added to one host cannot be lost on another without a red check. `openvidia-usage` ships only the Claude Code manifest: the two hosts that use it find that one, and Antigravity never installs it.

`suggestedPrompts` is not in the Claude Code manifest reference, so `claude plugin validate` prints one warning for it. Claude Code ignores it at load time and Antigravity uses it.


## Marketplace

Claude Code:

```text
/plugin marketplace add autcir/openvidia-harness
/plugin install openvidia-usage@openvidia
```

Codex:

```bash
codex plugin marketplace add autcir/openvidia-harness
codex plugin add openvidia-team@openvidia
```

Antigravity keeps its own installer for `team`, described below. The scripts check the skills' frontmatter:

```bash
node scripts/check-skills.mjs
node --test scripts/check-skills.test.mjs
```

## Team for Antigravity

Install (copies `plugins/team` to `~/.gemini/config/plugins/openvidia-team`, no tests, nothing else touched):

```bash
plugins/install-antigravity.sh
plugins/install-antigravity.sh --uninstall
```

Needs Node.js (the side panel is a Node process, like Antigravity's own swarm panel) and a running OpenVidia on `127.0.0.1:1919`.

What is inside:

- `rules/AGENTS.md`: always-on rules for the swarm coordinator. Different models on different workers, never a Google model for a sub-agent unless you name it, briefs that name the files and the check command, the author never reviews itself, a quota end moves the work to the next model instead of retrying.
- `skills/team-swarm`: how to read the live model list (`swarm models` and `/v1/models`), match job to model, spread over providers and write a brief a free model cannot misread.
- `agents/`: `team-coder`, `team-reviewer` (read only), `team-thinker`, `team-drafter`.
- `sidecars/team_board`: the right-hand panel. It does **not** contain any file of Antigravity. At start it loads Antigravity's own swarm panel from your installation and adds three tabs to it, so the panel looks and behaves like the native one. If the native panel is not found, or its page changed shape, the panel falls back to the native behaviour without our tabs, never to an error.

The tabs read local files and the loopback proxy, and never write:

| Tab | Source |
|---|---|
| Bench | OpenVidia `/ops/traffic` (live samples, reliability, p95 TTFT, tokens/s, last 20 requests once measured) merged over the daily bench `~/.cache/teamswarm/banco.json` (or `~/.cache/squadra/banco.json`, whichever exists) and `~/.cache/modelli-migliori-oggi.json`; only the models OpenVidia serves are listed |
| Providers | `~/.cache/squadra/provider-stato.json`, `sonda.json` (or the same files under `~/.cache/teamswarm`) and `GET /v1/models` of the local OpenVidia |
| Brain | the markdown files listed in `~/.config/openvidia/team.json` as `{"brainPaths": ["/abs/file.md", "/abs/dir"]}` |

The cache files are written by the Team plugin for Herdr or by the teamswarm bench. Bench and Providers work without them: the live traffic and `/v1/models` fill the tabs, and a missing cache file is not reported as an error.

### Daily bench

The Bench tab shows a **Quality** column, measured on real coding tasks, next to
the live reliability, seconds and tokens/s. The dashboard shows the same quality
in its **Daily bench** cell through `GET /ops/bench`.

To refresh the quality every morning:

```bash
mkdir -p ~/.config/systemd/user
cp plugins/team/systemd/openvidia-bench.service plugins/team/systemd/openvidia-bench.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now openvidia-bench.timer
```

The service runs `plugins/team/bin/bench-daily.mjs`. It takes the models with
live traffic from `/ops/traffic` (up to `BENCH_MAX_MODELS`, default 8) and calls
the teamswarm bench, which writes `~/.cache/teamswarm/banco.json`. Environment
knobs: `TEAMSWARM_DIR` (default `~/Projects/teamswarm`), `OPENVIDIA_URL`,
`BENCH_MAX_MODELS`, `BENCH_DRY_RUN=1` to print the model list and stop. The unit
assumes this repo at `~/Projects/openvidia`; edit `ExecStart` if yours is
elsewhere.

## Tests

```bash
cd plugins/team/sidecars/team_board
node --test test/main.test.mjs test/data.test.mjs
node test/real-native.mjs     # starts the sidecar against the real Antigravity files, checks the pages, stops it
```

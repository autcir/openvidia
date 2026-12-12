# Plugins

Plugins for tools that use OpenVidia. Each folder is a self-contained plugin with its own installer notes.

| Plugin | For | What it does |
|---|---|---|
| [`team`](team/) | Antigravity, Claude Code, Codex | Runs swarm workers on the OpenVidia models that are alive, picked by job and spread over providers. Adds a Team side panel with Bench, Providers and Brain tabs next to the native swarm panel. |
| [`openvidia-usage`](openvidia-usage/) | any coding agent | Teaches the agent the endpoint, the live model list, how to pick a model per job, how to spread parallel workers over providers, and what to do on a 429 or a quota end. |

The repo root holds the marketplace index, [`.claude-plugin/marketplace.json`](../.claude-plugin/marketplace.json), with both plugins. NVIDIA's own catalog of official skills is described in [NVIDIA-SKILLS.md](NVIDIA-SKILLS.md).

## Marketplace

Claude Code:

```text
/plugin marketplace add autcir/openvidia
/plugin install openvidia-usage@openvidia
```

Codex:

```bash
codex plugin marketplace add autcir/openvidia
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
| Bench | OpenVidia `/ops/traffic` (live samples, reliability, p95 TTFT, tokens/s, last 20 requests once measured) merged over `~/.cache/squadra/banco.json` and `~/.cache/modelli-migliori-oggi.json` |
| Providers | `~/.cache/squadra/provider-stato.json`, `sonda.json` and `GET /v1/models` of the local OpenVidia |
| Brain | the markdown files listed in `~/.config/openvidia/team.json` as `{"brainPaths": ["/abs/file.md", "/abs/dir"]}` |

The cache files are written by the Team plugin for Herdr. Bench and Providers work without them: the live traffic and `/v1/models` fill the tabs, and a missing cache file is not reported as an error.

## Tests

```bash
cd plugins/team/sidecars/team_board
node --test test/
node test/real-native.mjs     # starts the sidecar against the real Antigravity files, checks the pages, stops it
```

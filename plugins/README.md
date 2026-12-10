# Plugins

Plugins for tools that use OpenVidia. Each folder is a self-contained plugin with its own installer notes.

| Plugin | For | What it does |
|---|---|---|
| [`squadra`](squadra/) | Antigravity | Runs swarm workers on the OpenVidia models that are alive, picked by job and spread over providers. Adds a Squadra side panel with Bench, Providers and Brain tabs next to the native swarm panel. |

## Squadra for Antigravity

Install (copies `plugins/squadra` to `~/.gemini/config/plugins/openvidia-squadra`, no tests, nothing else touched):

```bash
plugins/install-antigravity.sh
plugins/install-antigravity.sh --uninstall
```

Needs Node.js (the side panel is a Node process, like Antigravity's own swarm panel) and a running OpenVidia on `127.0.0.1:1919`.

What is inside:

- `rules/AGENTS.md`: always-on rules for the swarm coordinator. Different models on different workers, never a Google model for a sub-agent unless you name it, briefs that name the files and the check command, the author never reviews itself, a quota end moves the work to the next model instead of retrying.
- `skills/squadra-swarm`: how to read the live model list (`swarm models` and `/v1/models`), match job to model, spread over providers and write a brief a free model cannot misread.
- `agents/`: `squadra-coder`, `squadra-reviewer` (read only), `squadra-thinker`, `squadra-drafter`.
- `sidecars/squadra_board`: the right-hand panel. It does **not** contain any file of Antigravity. At start it loads Antigravity's own swarm panel from your installation and adds three tabs to it, so the panel looks and behaves like the native one. If the native panel is not found, or its page changed shape, the panel falls back to the native behaviour without our tabs, never to an error.

The tabs read local files only, and never write:

| Tab | Source |
|---|---|
| Bench | `~/.cache/squadra/banco.json` and `~/.cache/modelli-migliori-oggi.json` |
| Providers | `~/.cache/squadra/provider-stato.json`, `sonda.json` and `GET /v1/models` of the local OpenVidia |
| Brain | the markdown files listed in `~/.config/openvidia/squadra.json` as `{"brainPaths": ["/abs/file.md", "/abs/dir"]}` |

The Bench and Providers files are written by the Squadra plugin for Herdr. Without them the tabs say so in a sentence instead of staying blank.

## Tests

```bash
cd plugins/squadra/sidecars/squadra_board
node --test test/
node test/real-native.mjs     # starts the sidecar against the real Antigravity files, checks the pages, stops it
```

# NVIDIA official skills next to OpenVidia

NVIDIA publishes a catalog of official Agent Skills and plugins for coding agents:
[`NVIDIA/skills`](https://github.com/NVIDIA/skills). At the time of writing the
catalog holds 537 skills, mirrored daily from the product repos, covering CUDA and
the CUDA-X libraries, BioNeMo, robotics and Physical AI, Dynamo, Jetson, edge LLM
serving, Omniverse, TAO and more.

They teach a model how to drive NVIDIA software. They do not configure OpenVidia,
and they do not replace the `openvidia-usage` skill here: OpenVidia serves the
models, the NVIDIA skills describe the libraries and runtimes those models can be
served on.

## Install

Claude Code, the finder plugin (recommended first step):

```text
/plugin marketplace add NVIDIA/skills
/plugin install nvidia-skills@nvidia-official
```

The finder plugin holds one skill (`nvidia-skill-finder`) that searches the catalog
and installs the right skill for the task, so the agent carries one instruction set
instead of 537.

Codex:

```bash
codex plugin marketplace add NVIDIA/skills
codex plugin add nvidia-skills@nvidia-official
```

One named skill, any supported agent:

```bash
npx skills add nvidia/skills --skill dynamo-router-starter
```

`npx skills add nvidia/skills --agent <agent>` installs without naming a skill and
prompts for the choice. The [README](https://github.com/NVIDIA/skills) states that
the `skills` CLI must be v1.5.16 or newer; on older CLIs a skill can install and
still not appear.

## Do not install all 537

Every skill is a set of instructions loaded into the agent's context. The whole
catalog is a product catalog, not a kit: loading it costs context on every turn and
buries the one skill the task needs. Install the finder plugin, or install the two
or three skills a job really uses. We have not measured the token cost of the full
catalog; the recommendation stands on how skills are loaded, not on a benchmark.

## Shortlist for serving and running LLMs

Eight skills from the catalog, each checked to exist under `skills/<name>` in
`NVIDIA/skills`:

| Skill | What it does | When |
|---|---|---|
| `nim-select` | Pick a NIM that fits the available GPUs | before deploying a served model |
| `nim-deploy` | Deploy NIM LLMs with Docker, Helm or the NIM Operator | standing up an OpenAI-compatible NIM |
| `trtllm-serve-config-guide` | Configure TensorRT-LLM serving | tuning a TensorRT-LLM backend |
| `dynamo-router-starter` | Dynamo frontend router modes and a read-only `/v1/models` + `/v1/chat/completions` smoke check | routing across workers, checking an endpoint |
| `dynamo-agent-harness` | Drive Claude Code, Codex or OpenCode sessions against a Dynamo OpenAI-compatible endpoint over ACP | delegating a bounded task to an agent harness |
| `edge-llm-serve` | Launch TensorRT Edge-LLM's OpenAI-compatible server for one checkpoint | serving on Jetson, DRIVE or a small GPU |
| `nemo-gym-run-and-babysit-eval` | Take a NeMo Gym evaluation from config to trusted result, including recovery | measuring a model on a benchmark |
| `cuda-python` | `cuda.core`, `cuda.bindings`, `cuda.pathfinder` | kernels from Python, not serving |

The two Dynamo skills and `edge-llm-serve` are the closest neighbours of OpenVidia:
they also put an OpenAI-compatible endpoint in front of NVIDIA models. The
difference is scope. They deploy and configure a serving stack; OpenVidia pools
free API keys behind `127.0.0.1:1919/v1` and rotates them.

## Licence and trust

The catalog is dual-licensed: source code under Apache-2.0, documentation and
skills under CC BY 4.0 (`LICENSE-APACHE` and `LICENSE-CC-BY-4.0` in the NVIDIA
repo). Each skill ships a `skill-card.md`, an evaluation dataset and a detached
`skill.oms.sig`, signed by NVIDIA and verifiable against `nv-agent-root-cert.pem`
with `model_signing verify certificate`; the catalog sync drops any skill whose
contents no longer match its signature.

That is their licence and their signature. This repository stays MIT, and the
OpenVidia skills here are ours.

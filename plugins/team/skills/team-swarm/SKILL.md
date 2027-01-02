---
name: team-swarm
description: >-
  Choose the model of each swarm worker from the OpenVidia models that are alive, by job type
  (code, review, reasoning, draft) and by provider, and write briefs a free model cannot misread.
  Use when you are about to run `swarm{action:"add"}` and OpenVidia models are listed.
---

# Pick the model, then brief the worker

## 1. See what is alive

```
swarm{action:"models"}
```

Then read what OpenVidia itself knows, with the control token it keeps next to its config:

```bash
TOKEN=$(cat ~/.config/openvidia/control_token)
curl -s -H "x-openvidia-token: $TOKEN" http://127.0.0.1:1919/ops/health
curl -s http://127.0.0.1:1919/v1/models
```

A model that is listed by `swarm models` but missing from `/v1/models` is not served right now. Skip it.

## 2. Match job to model

| Job | What matters | Ask for |
|---|---|---|
| Code with a check command | passes the test, follows the file perimeter | a coder model, large context |
| Cold review | does not agree by default, cites file and line | a different provider than the author |
| Reasoning, plans, sums | step quality | the strongest reasoning model alive |
| Drafts, translations, docs | cost and speed | a small fast model |

Prefer the models the Team panel ranks highest (its Bench tab shows the measured score per role).
If the panel is not open, use `/v1/models` and keep the ones whose ids you recognise as current.

## 3. Spread over providers

Parallel workers go on different providers. Two workers on the same provider share its rate limit.
If four workers are needed and only three providers are alive, the fourth waits for the first to end.

## 4. Brief

Every `add` brief contains, in this order:
1. **Owns**: exact files. **Must not touch**: everything else.
2. **Do**: numbered steps, each one checkable.
3. **Check**: the command that proves it, and the output that means pass.
4. **Post**: `[done]` with the diff stat and the check output, or `[blocked]` with the exact error.

A worker that is told "improve" or "clean up" is not briefed. Rewrite it.

## 5. After the worker

Run `git diff --stat` and `git diff --name-only` against the perimeter, read the diff, run the check.
A diff outside the perimeter is reverted before anything else.

## Outside Antigravity

`openvidia-rs team run <folder>` does steps 4 and 5 by itself with OpenCode workers: one copy for each
worker, the perimeter enforced, the project's checks run before a change is applied. Use it when the
work fits written orders. See `docs/TEAM.md` in the OpenVidia repository.

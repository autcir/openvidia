# Contributing to OpenVidia

The canonical repository is [autcir/openvidia-harness](https://github.com/autcir/openvidia-harness).
Fork it, create a branch and submit a pull request against `harness`, the
working branch. `main` only receives releases.

## Development setup

Rust 1.99 or newer and Node.js are required for the local checks. Python is not
required to build or run the proxy. The last Python tree is archived on the
`python` branch and is not part of `main`.

```bash
cd rust
cargo fetch --locked   # once: the checks below run offline
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
node --test crates/ov-app/web/dashboard.test.cjs
```

From the repository root: the plugin, version and skills checks.

```bash
node --test plugins/team/sidecars/team_board/test/
node scripts/check-versions.mjs
node scripts/check-skills.mjs
```

Build the release tarball and checksum:

```bash
packaging/rust/package.sh <version>
packaging/windows/package.sh <version>
```

Only `rust/crates/ov-app` needs the web bundle at build time. The bundle lives
in `rust/crates/ov-app/web/`, and catalog fixtures live in
`rust/crates/ov-app/testdata/`. Keep both paths inside the Rust tree.

## Workspace

| Crate | Responsibility |
|-------|----------------|
| `ov-app` | HTTP server, dashboard, CLI, adapters and app state |
| `ov-config-core` | Config paths, keys, token, atomic writes |
| `ov-http` | Upstream client, endpoint breaker, relay and provider fallback |
| `ov-rotation` | Key rotation, failure taxonomy and RPM ladders |
| `ov-protocol` | SSE, compaction, Responses and Messages translation |
| `ov-probe` | Validation probes and live catalog cycle |
| `ov-team` | `team` command: orders, one clone per worker, checks, patches |

## Changes and tests

Use English throughout the repository and Conventional Commit subjects such as
`fix: preserve model selection when the server rejects a change`. Prefer focused
functions, useful types and explanations of non-obvious behavior.

Place Rust regressions in the relevant crate's `tests/` directory. Dashboard
behavior tests live in `rust/crates/ov-app/web/dashboard.test.cjs`. Exercise
outcomes and failure paths rather than checking implementation text. Mock
provider traffic and keep user configuration isolated. Never include real
credentials in fixtures or logs.

Live catalog checks are separate from the offline test suite. They contact
NVIDIA, spend provider quota and need a real key. Use explicit duration and
request limits and record actual results. Passing a short test is not evidence
of H24 uptime.

## Model discovery and tuning

`GET /v1/models` supplies selectable API IDs. The Rust catalog code annotates
only their exact intersection with official NVIDIA Build metadata; preview cards
without API access must not become selectable. The dashboard's Recent view
follows official update dates; All keeps the complete API catalog and Tested
tools reflects local protocol evidence. There is no frozen Popular list.

Per-model options belong in `model_options.json` handling in
`rust/crates/ov-app/src/model_options.rs`; timeouts and thinking support belong
in `rust/crates/ov-app/src/model_profiles.rs`. Include measurements or an
official model-card source for tuning changes. Do not infer tool compatibility
or relative model quality from an ID, model size, update date or successful
catalog listing.

## CI and review

Checks run on GitHub Actions (`.github/workflows/ci.yml`), on GitHub-hosted machines: Rust formatting, Clippy, tests and
unused dependencies, the dashboard and plugin tests, the Linux and Windows packages, the site
build with its browser checks, and Shellcheck. Those machines are
discarded after each job and hold no secrets. A maintainer still reviews every change.

Include the problem, resulting behavior, relevant checks and remaining limits
in the PR. Update behavior documentation and the changelog when appropriate.
Keep release publication, main-branch deployment and changes to user machines
explicitly separate. See [rollback](../docs/rust/ROLLBACK.md) for operational
details.

## Issues and security

For ordinary bugs, include the version/commit, OS, reproduction steps and
redacted error output. Use the available issue templates. Report security
issues privately using [SECURITY.md](../SECURITY.md), not public issues.

Further references: [README](../README.md), [AGENTS.md](../AGENTS.md) and the
Rust crates under [`rust/crates`](../rust/crates).

# Inventory: `setup` and `run` file contract

Read on 2026-12-09 from `main` (`00da9d7`). This is the input for ADR-009 and
U9. The Rust code must reproduce this behavior before it is written.

## Commands

`openvidia setup` calls, in order:

1. `_setup_proxy_config()`: creates `~/.config/openvidia/proxy_config.json`
   when missing.
2. `_setup_opencode()`: edits the opencode config.
3. `_setup_jcode()`: edits the Jcode config.
4. Prints the proxy and dashboard URLs and the `run` hints.

`openvidia run <cli> [args...]` reads `~/.config/openvidia/cli_targets.json`,
builds a child environment, prints the variables and execs the client. It writes
nothing.

Source: `openvidia/__main__.py:402-424` (`_setup_cmd`), `:329-390`
(`_cli_targets`, `_run_cmd`).

## Files written

| File | Writer | Format | Backup before write | Mode |
| --- | --- | --- | --- | --- |
| `$XDG_CONFIG_HOME/opencode/opencode.json` or `~/.config/opencode/opencode.json` | `_setup_opencode` | JSON, `indent=2` | `create_backup` when changed | `0644` |
| `~/.jcode/config.toml` | `_setup_jcode` | TOML via `tomlkit` | `create_backup` when changed | `0644` |
| `~/.config/openvidia/proxy_config.json` | `_setup_proxy_config` | JSON, `indent=2` | no (new file only) | default atomic mode |

Source: `openvidia/config.py:474-486` for the paths,
`openvidia/__main__.py:62-147`, `:149-251`, `:253-266`.

`XDG_CONFIG_HOME` affects opencode and OpenVidia's own directory. Jcode is fixed
at `~/.jcode/config.toml`, not XDG.

## Files not written

The code does not write Codex, Claude Code or Grok configuration.

- Codex: `run codex` sets `OPENAI_BASE_URL`, `OPENAI_API_KEY` and
  `OPENVIDIA_API_KEY`; it prints a note with the provider block the user may add
  to `~/.codex/config.toml`. It does not write that file.
- Claude Code: `run claude` sets `ANTHROPIC_BASE_URL` and
  `ANTHROPIC_API_KEY`; no file is written and no shell rc is edited.
- Grok: `run grok` sets the OpenAI-compatible variables; no file is written.
- Unknown CLI: the same OpenAI-compatible variables, with the command executed
  as given.

Source: `openvidia/__main__.py:288-327`, `:345-390`; tests
`tests/test_cli.py:34-48`, `:237-243`.

The README contradicts the code:

- `README.md:206` says `openvidia setup` writes `~/.codex/config.toml`
  automatically. It does not.
- `README.md:254` implies setup writes `~/.grok/config.toml`. It does not.
- `README.md:170-174` correctly says Codex uses `run codex` and Claude Code uses
  manual environment variables.

The README correction ships with U9.

## opencode behavior

Starting from the parsed JSON object:

1. `provider` is created if missing.
2. A `provider.nvidia` whose `options.baseURL` starts with `http://localhost`
   is deleted as stale.
3. `provider.openvidia` is added when missing with:
   - `models.openvidia = {"name": "OpenVidia", "tools": true}`
   - `npm = "@ai-sdk/openai-compatible"`
   - `options.apiKey = "ignored"`
   - `options.baseURL = "http://localhost:<port>/v1"`
4. If the provider exists but the model is missing, the model is added.
5. `compaction` is added only when the key is absent:
   `{"auto": true, "prune": true, "reserved": 8000}`.
6. `model` is set to `openvidia/openvidia` only when empty.
7. `small_model` is set to `openvidia/openvidia` only when empty.
8. The file is rewritten only when something changed. The rewrite backs up the
   old file first and uses an atomic write.
9. Invalid JSON is reported and left untouched.

Idempotence: a second run with no user changes produces the same bytes and does
not create a second backup.

Source: `openvidia/__main__.py:62-147`; tests `tests/test_cli.py:50-143`.

## Jcode behavior

Starting from the parsed TOML document (comments and formatting preserved):

1. `[providers.openvidia]` is added when missing with `type`, `base_url`,
   `auth = "none"`, `default_model`, `requires_api_key = false`,
   `model_catalog = true`, `stream_idle_timeout_secs = 300`, and one model entry
   `{id = "openvidia", context_window = 202752}`.
2. If the provider exists, `base_url` is updated to the current port.
3. `[provider].default_provider` is set to `openvidia` only when empty.
4. `[provider].default_model` is set to `openvidia` only when empty.
5. The file is rewritten only when something changed, after a backup and an
   atomic write.
6. If `~/.jcode/` does not exist, the step is skipped. If the TOML is invalid,
   it is reported and left untouched.
7. `tomlkit` is required; if it is missing, the step is skipped.

Idempotence: a second run produces the same bytes. The Python code backs up
before parsing, so it creates a backup on every run even when nothing changes.
The Rust port backs up only when it writes, as ADR-009 requires; this is the one
deliberate difference, recorded in `rust/known-diffs.jsonl`. Existing comments
survive.

Source: `openvidia/__main__.py:149-251`; tests `tests/test_cli.py:244-308`.

## Backup contract

`create_backup(file_path)`:

- Skipped when the file does not exist.
- Copies next to the original with
  `<stem>_backup_<YYYYMMDD_HHMMSS_ffffff><suffix>`.
- Microsecond timestamps, so two backups in the same second do not collide.
- Mode `0600` on Unix, even when the source was `0644`.
- Keeps the five newest backups for the same stem and suffix.
- A backup failure is reported; the caller refuses to write when the backup
  fails.

Source: `openvidia/safe_file.py:11-95`; tests in `tests/test_cli.py` check the
backup name and the refusal to write.

## `run` environment

Defaults, overridable per name in `cli_targets.json`:

| Name | argv | Environment |
| --- | --- | --- |
| `opencode` | `opencode` | `OPENAI_BASE_URL=http://localhost:<port>/v1`, `OPENAI_API_KEY=ignored`, `OPENVIDIA_API_KEY=ignored` |
| `claude` | `claude` | `ANTHROPIC_BASE_URL=http://localhost:<port>`, `ANTHROPIC_API_KEY=ignored` |
| `codex` | `codex` | OpenAI variables, plus a printed provider-block note |
| `grok` | `grok` | OpenAI variables |
| `jcode` | `jcode` | OpenAI variables |
| any other | the name as given | OpenAI variables |

`run` checks `PATH`, warns when nothing serves the port, prints the variables,
and `execvpe`s the child. It does not write configuration. `cli_targets.json`
merges over the defaults per name; invalid JSON is ignored.

Source: `openvidia/__main__.py:282-390`; tests `tests/test_cli.py:145-243`.

## Rust port plan

1. Add `ov-config-core` from `feat/full-rust`; use it for paths, atomic writes,
   backups and key files.
2. Add a `setup` module in `ov-app` with a JSON editor for opencode and a
   comment-preserving TOML editor for Jcode.
3. Reuse the backup contract exactly. Decide the backup timestamp source:
   `std::time` plus a small formatter, or the `time` crate (dependency approval
   needed).
4. Reuse the `cli_targets` table and the `run` exec path. No file writes.
5. Port the tests from `tests/test_cli.py` as Rust tests with fixture files:
   empty config, existing user model, disabled compaction, stale localhost
   nvidia provider, real nvidia provider, invalid JSON, missing directory,
   existing comments, first and second run, backup name and mode, refusal on
   unparseable input.
6. Correct the README statements about Codex and Grok in the same change.

`toml_edit` is the candidate for the Jcode editor. It is not used until the owner
approves it. The alternative, writing a minimal TOML editor by hand, risks
clobbering comments and is not recommended.

#!/usr/bin/env node
// Hourly health check for the OpenVidia automation: the GitHub repository and
// its self-hosted runner, the freshness of the local Build catalog (the Rust
// proxy refreshes it by itself, there is no scheduled workflow any more), and
// the user service.
//
// Usage: node scripts/check_automation.mjs --output <path>
//        [--repository autcir/openvidia-harness] [--runner soliso-autcir-openvidia]
//        [--max-age-hours 48] [--help]
//
// Exit codes: 0 healthy, 1 unhealthy, 2 the report was not written.

import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const COMMAND_TIMEOUT_MS = 30_000;
const SERVICE_NAME = 'openvidia-rs.service';

const USAGE = `usage: node scripts/check_automation.mjs --output <path>
  --output <path>        where to write the JSON report (required)
  --repository <name>    GitHub repository, default autcir/openvidia-harness
  --runner <name>        self-hosted runner, default soliso-autcir-openvidia
  --max-age-hours <n>    catalog freshness limit in hours, default 48
  --help                 print this help`;

/** Reads the arguments, throwing a readable error on a malformed one. */
export function parseArgs(argv) {
  const options = {
    output: null,
    repository: 'autcir/openvidia-harness',
    runner: 'soliso-autcir-openvidia',
    maxAgeHours: 48,
    help: false,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const valueOf = () => {
      const value = argv[index + 1];
      if (value === undefined || value.startsWith('--')) {
        throw new Error(`${arg} needs a value`);
      }
      index += 1;
      return value;
    };
    switch (arg) {
      case '--output':
        options.output = valueOf();
        break;
      case '--repository':
        options.repository = valueOf();
        break;
      case '--runner':
        options.runner = valueOf();
        break;
      case '--max-age-hours': {
        const value = Number(valueOf());
        if (!Number.isFinite(value) || value <= 0) {
          throw new Error('--max-age-hours needs a positive number');
        }
        options.maxAgeHours = value;
        break;
      }
      case '--help':
      case '-h':
        options.help = true;
        break;
      default:
        throw new Error(`unknown argument: ${arg}`);
    }
  }
  return options;
}

/** Age of the catalog in hours, rounded to two decimals; null if unknown. */
export function catalogAgeHours(refreshedAt, nowS) {
  if (typeof refreshedAt !== 'number' || !Number.isFinite(refreshedAt)) return null;
  return Math.round(((nowS - refreshedAt) / 3_600) * 100) / 100;
}

/**
 * Runs the checks with injected dependencies so tests need no network:
 * `api(path)` returns the parsed `gh api` payload, `readCatalog()` returns
 * `{path, refreshed_at}`, `isActive()` returns whether the service is active,
 * `now()` returns epoch seconds.
 */
export function inspect({
  api,
  readCatalog,
  isActive,
  now = () => Math.floor(Date.now() / 1_000),
  repository = 'autcir/openvidia-harness',
  runner = 'soliso-autcir-openvidia',
  maxAgeHours = 48,
}) {
  const checkedS = now();
  const errors = [];

  let defaultBranch = null;
  try {
    const payload = api(`repos/${repository}`);
    if (typeof payload.default_branch === 'string' && payload.default_branch !== '') {
      defaultBranch = payload.default_branch;
    } else {
      errors.push(`repos/${repository} has no default_branch`);
    }
  } catch (error) {
    errors.push(`repository lookup failed: ${error.message}`);
  }

  let runnerOnline = false;
  try {
    const payload = api(`repos/${repository}/actions/runners?per_page=100`);
    const runners = Array.isArray(payload.runners) ? payload.runners : [];
    const match = runners.find((entry) => entry && entry.name === runner);
    if (!match) {
      errors.push(`runner ${runner} is not registered`);
    } else {
      runnerOnline = match.status === 'online';
      if (!runnerOnline) {
        errors.push(`runner ${runner} is ${match.status ?? 'unknown'}, not online`);
      }
    }
  } catch (error) {
    errors.push(`runner lookup failed: ${error.message}`);
  }

  const catalog = {
    path: null,
    refreshed_at: null,
    age_hours: null,
    max_age_hours: maxAgeHours,
  };
  try {
    const result = readCatalog();
    catalog.path = typeof result.path === 'string' ? result.path : null;
    const refreshedAt = typeof result.refreshed_at === 'number' ? result.refreshed_at : null;
    catalog.refreshed_at = refreshedAt;
    if (refreshedAt === null) {
      errors.push('build catalog has no numeric refreshed_at');
    } else {
      const age = catalogAgeHours(refreshedAt, checkedS);
      catalog.age_hours = age;
      if (age === null) {
        errors.push('build catalog refreshed_at is not a finite epoch');
      } else if (age < 0) {
        errors.push(`build catalog refreshed_at is in the future by ${-age} hours`);
      } else if (age > maxAgeHours) {
        errors.push(`build catalog is ${age} hours old, the limit is ${maxAgeHours}`);
      }
    }
  } catch (error) {
    errors.push(`build catalog is unusable: ${error.message}`);
  }

  const service = { name: SERVICE_NAME, active: false };
  try {
    service.active = isActive() === true;
    if (!service.active) errors.push(`${SERVICE_NAME} is not active`);
  } catch (error) {
    errors.push(`service check failed: ${error.message}`);
  }

  return {
    checked_at: new Date(checkedS * 1_000).toISOString(),
    repository,
    default_branch: defaultBranch,
    healthy: errors.length === 0,
    errors,
    runner: { name: runner, online: runnerOnline },
    catalog,
    service,
  };
}

/** Reads the catalog the Rust proxy writes; throws a readable error. */
export function readCatalog(file = join(homedir(), '.config', 'openvidia', 'build-catalog.json')) {
  const path = resolve(file);
  let raw;
  try {
    raw = readFileSync(path, 'utf8');
  } catch (error) {
    if (error.code === 'ENOENT') throw new Error(`${path} does not exist`);
    throw new Error(`${path} cannot be read`);
  }
  let data;
  try {
    data = JSON.parse(raw);
  } catch {
    throw new Error(`${path} is not valid JSON`);
  }
  return { path, refreshed_at: typeof data.refreshed_at === 'number' ? data.refreshed_at : null };
}

/** Writes the report atomically: 0700 folder, 0600 temporary file, rename. */
export function writeReport(path, report) {
  const target = resolve(path);
  const folder = dirname(target);
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const temporary = join(folder, `.${basename(target)}.${process.pid}.${Date.now()}.tmp`);
  try {
    writeFileSync(temporary, `${JSON.stringify(report, null, 2)}\n`, { mode: 0o600, flag: 'wx' });
    renameSync(temporary, target);
  } catch (error) {
    try {
      rmSync(temporary, { force: true });
    } catch {
      // The temporary file is already gone.
    }
    throw error;
  }
}

// `gh` may print a hint or a token on stderr: the report only gets the reason.
function reasonOf(error) {
  if (error?.code === 'ENOENT') return 'gh is not installed';
  if (error?.killed || error?.signal === 'SIGTERM' || error?.code === 'ETIMEDOUT') {
    return `gh timed out after ${COMMAND_TIMEOUT_MS / 1_000} s`;
  }
  if (typeof error?.status === 'number') return `gh exited with status ${error.status}`;
  return 'gh could not be run';
}

function ghApi(path) {
  let raw;
  try {
    raw = execFileSync('gh', ['api', path], {
      encoding: 'utf8',
      timeout: COMMAND_TIMEOUT_MS,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch (error) {
    throw new Error(reasonOf(error));
  }
  try {
    return JSON.parse(raw);
  } catch {
    throw new Error('gh returned invalid JSON');
  }
}

function isServiceActive() {
  try {
    const stdout = execFileSync('systemctl', ['--user', 'is-active', SERVICE_NAME], {
      encoding: 'utf8',
      timeout: COMMAND_TIMEOUT_MS,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    return stdout.trim() === 'active';
  } catch {
    return false;
  }
}

function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    console.error(USAGE);
    process.exitCode = 2;
    return;
  }
  if (options.help) {
    console.log(USAGE);
    return;
  }
  if (!options.output) {
    console.error('--output is required');
    console.error(USAGE);
    process.exitCode = 2;
    return;
  }

  let report;
  try {
    report = inspect({
      api: ghApi,
      readCatalog: () => readCatalog(),
      isActive: isServiceActive,
      repository: options.repository,
      runner: options.runner,
      maxAgeHours: options.maxAgeHours,
    });
  } catch (error) {
    console.error(`check failed before the report existed: ${error.message}`);
    process.exitCode = 2;
    return;
  }

  try {
    writeReport(options.output, report);
  } catch (error) {
    console.error(`cannot write the report: ${error.message}`);
    process.exitCode = 2;
    return;
  }

  console.log(`${report.healthy ? 'healthy' : 'unhealthy'}: ${resolve(options.output)}`);
  process.exitCode = report.healthy ? 0 : 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}

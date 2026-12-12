// Tests for scripts/check_automation.mjs. No network: every external command
// and file is injected, so the checks run against fixed payloads.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, statSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { catalogAgeHours, inspect, parseArgs, readCatalog, writeReport } from './check_automation.mjs';

const NOW = 1_766_000_000; // fixed epoch seconds for every test

function repositoryApi(branch = 'main', runnerStatus = 'online') {
  return (path) => {
    if (path.endsWith('/actions/runners?per_page=100')) {
      return { runners: [{ name: 'soliso-autcir-openvidia', status: runnerStatus }] };
    }
    return { default_branch: branch };
  };
}

function deps(overrides = {}) {
  return {
    api: repositoryApi(),
    readCatalog: () => ({
      path: '/home/test/.config/openvidia/build-catalog.json',
      refreshed_at: NOW - 3_600,
    }),
    isActive: () => true,
    now: () => NOW,
    ...overrides,
  };
}

test('a fresh catalog with an online runner is healthy', () => {
  const report = inspect(deps());
  assert.equal(report.healthy, true);
  assert.deepEqual(report.errors, []);
  assert.equal(report.default_branch, 'main');
  assert.equal(report.runner.online, true);
  assert.equal(report.service.active, true);
  assert.equal(report.catalog.age_hours, 1);
  assert.equal(report.catalog.max_age_hours, 48);
});

test('a stale catalog is an error and makes the report unhealthy', () => {
  const report = inspect(
    deps({
      readCatalog: () => ({
        path: '/home/test/.config/openvidia/build-catalog.json',
        refreshed_at: NOW - 60 * 3_600,
      }),
    }),
  );
  assert.equal(report.healthy, false);
  assert.equal(report.catalog.age_hours, 60);
  assert.equal(report.errors.length, 1);
  assert.match(report.errors[0], /60 hours old/);
});

test('an offline runner is an error', () => {
  const report = inspect(deps({ api: repositoryApi('main', 'offline') }));
  assert.equal(report.healthy, false);
  assert.equal(report.runner.online, false);
  assert.match(report.errors.join(' '), /not online/);
});

test('a healthy report has the expected shape', () => {
  const report = inspect(deps());
  assert.deepEqual(Object.keys(report).sort(), [
    'catalog',
    'checked_at',
    'default_branch',
    'errors',
    'healthy',
    'repository',
    'runner',
    'service',
  ]);
  assert.equal(report.checked_at, new Date(NOW * 1_000).toISOString());
  assert.deepEqual(report.runner, { name: 'soliso-autcir-openvidia', online: true });
  assert.deepEqual(report.catalog, {
    path: '/home/test/.config/openvidia/build-catalog.json',
    refreshed_at: NOW - 3_600,
    age_hours: 1,
    max_age_hours: 48,
  });
  assert.deepEqual(report.service, { name: 'openvidia-rs.service', active: true });
});

test('a missing catalog is reported without a crash', () => {
  const report = inspect(
    deps({
      readCatalog: () => {
        throw new Error('/nope/build-catalog.json does not exist');
      },
    }),
  );
  assert.equal(report.healthy, false);
  assert.equal(report.catalog.refreshed_at, null);
  assert.match(report.errors.join(' '), /does not exist/);
});

test('catalogAgeHours rounds to two decimals and rejects non-numbers', () => {
  assert.equal(catalogAgeHours(NOW - 4_500, NOW), 1.25);
  assert.equal(catalogAgeHours(null, NOW), null);
});

test('parseArgs reads the options and rejects a bad age', () => {
  const options = parseArgs(['--output', '/tmp/r.json', '--max-age-hours', '12']);
  assert.equal(options.output, '/tmp/r.json');
  assert.equal(options.maxAgeHours, 12);
  assert.throws(() => parseArgs(['--max-age-hours', 'soon']), /positive number/);
  assert.throws(() => parseArgs(['--output']), /needs a value/);
});

test('writeReport writes valid JSON with 0600 mode', () => {
  const dir = mkdtempSync(join(tmpdir(), 'ov-check-'));
  try {
    const target = join(dir, 'nested', 'report.json');
    const report = { healthy: true };
    writeReport(target, report);
    assert.deepEqual(JSON.parse(readFileSync(target, 'utf8')), report);
    assert.equal(statSync(target).mode & 0o777, 0o600);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('readCatalog returns the refreshed_at epoch', () => {
  const dir = mkdtempSync(join(tmpdir(), 'ov-check-'));
  try {
    const target = join(dir, 'build-catalog.json');
    writeReport(target, { refreshed_at: NOW - 30.5 });
    assert.deepEqual(readCatalog(target), { path: target, refreshed_at: NOW - 30.5 });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a catalog timestamp in the future is an error', () => {
  const report = inspect(
    deps({
      readCatalog: () => ({
        path: '/home/test/.config/openvidia/build-catalog.json',
        refreshed_at: NOW + 7_200,
      }),
    }),
  );
  assert.equal(report.healthy, false);
  assert.equal(report.catalog.age_hours, -2);
  assert.equal(report.errors.length, 1);
  assert.match(report.errors[0], /in the future/);
});

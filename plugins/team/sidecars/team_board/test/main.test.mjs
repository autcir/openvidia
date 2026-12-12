import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync, mkdirSync, cpSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const __dirname = dirname(fileURLToPath(import.meta.url));
const boardDir = join(__dirname, '..');

function runMain(env) {
  const out = join(mkdtempSync(join(tmpdir(), 'team-out-')), 'out.json');
  const res = spawnSync(process.execPath, ['--import', join(boardDir, 'test', 'test-register.mjs'), join(boardDir, 'main.mjs')], {
    cwd: boardDir,
    env: { ...process.env, ...env, TEAM_TEST_OUT: out },
    encoding: 'utf-8',
    timeout: 10000,
  });
  return { res, out };
}

test('main patches native index and registers team routes', () => {
  const fakeNative = join(__dirname, 'fake-native');
  const { res, out } = runMain({
    TEAM_NATIVE_BOARD_DIR: fakeNative,
  });
  assert.equal(res.status, 0, res.stderr || res.stdout);
  const data = JSON.parse(readFileSync(out, 'utf-8'));
  assert.equal(data.runCount, 1);

  const page = data.pages.find((p) => p.path === '/');
  assert.ok(page, 'index page registered');
  assert.match(page.body, /tabbtn-feed/);
  assert.match(page.body, /tabbtn-bench/);
  assert.match(page.body, /tabbtn-providers/);
  assert.match(page.body, /tabbtn-brain/);
  assert.match(page.body, /id="tab-bench"/);
  assert.match(page.body, /\/team\/team\.js/);
  assert.match(page.body, /\/team\/team\.css/);

  const paths = new Map(data.apis.map((a) => [a.path, a.methods]));
  assert.deepEqual(paths.get('/team/api/bench'), ['GET']);
  assert.deepEqual(paths.get('/team/api/providers'), ['GET']);
  assert.deepEqual(paths.get('/team/api/brain'), ['GET']);
  assert.deepEqual(paths.get('/team/team.js'), ['GET']);
  assert.deepEqual(paths.get('/team/team.css'), ['GET']);
});

test('main serves native html unchanged when nav tabs are missing', () => {
  const dir = mkdtempSync(join(tmpdir(), 'team-native-'));
  try {
    writeFileSync(join(dir, 'index.html'), '<!doctype html><html><head></head><body><main><p>No tabs</p></main></body></html>');
    writeFileSync(join(dir, 'main.mjs'), `
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { SidecarApp } from 'sidecar_sdk';
const __dirname = dirname(fileURLToPath(import.meta.url));
const app = new SidecarApp();
app.page('/', () => readFileSync(join(__dirname, 'index.html'), 'utf-8'));
await app.run();
`);

    const { res, out } = runMain({ TEAM_NATIVE_BOARD_DIR: dir });
    assert.equal(res.status, 0, res.stderr || res.stdout);
    const data = JSON.parse(readFileSync(out, 'utf-8'));
    const page = data.pages.find((p) => p.path === '/');
    assert.ok(page.body.includes('<p>No tabs</p>'));
    assert.ok(!page.body.includes('tabbtn-bench'));
    assert.match(res.stderr, /no <nav class="tabs"/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('main fallback mode registers api routes and message when native is missing', () => {
  const { res, out } = runMain({
    TEAM_NATIVE_BOARD_DIR: join(__dirname, 'does-not-exist'),
    HOME: '/tmp/no-home-for-team-test',
  });
  assert.equal(res.status, 0, res.stderr || res.stdout);
  const data = JSON.parse(readFileSync(out, 'utf-8'));
  const page = data.pages.find((p) => p.path === '/');
  assert.match(page.body, /Antigravity native swarm panel not found/);
  const paths = new Map(data.apis.map((a) => [a.path, a.methods]));
  assert.deepEqual(paths.get('/team/api/bench'), ['GET']);
});

test('team.js references the standalone container for empty view', () => {
  const js = readFileSync(join(boardDir, 'team.js'), 'utf-8');
  assert.match(js, /team-standalone/);
  assert.match(js, /MutationObserver/);
  assert.match(js, /classList/);
  assert.match(js, /team-standalone-mode/);
});

test('team.js reads the logo catalog from the proxy before drawing rows', () => {
  const js = readFileSync(join(boardDir, 'team.js'), 'utf-8');
  // Bench and Providers both wait for the catalog: a family logo must never be
  // guessed per row against a proxy that may be down.
  assert.match(js, /await loadLogoCatalog\(\);/);
  assert.match(js, /'\/logos\/catalog\.json'/);
  assert.match(js, /logoMark\(familyOf\(row\.id, row\.provider\)\)/);
  assert.match(js, /\.catch\(\(\) =>/);
  const css = readFileSync(join(boardDir, 'team.css'), 'utf-8');
  assert.match(css, /\.sq-logo/);
  assert.match(css, /\.sq-model-mark/);
});

test('team.js supplies a data icon so the favicon request never fails', () => {
  const js = readFileSync(join(boardDir, 'team.js'), 'utf-8');
  assert.match(js, /link\[rel="icon"\]/);
  assert.match(js, /href = 'data:,'/);
});

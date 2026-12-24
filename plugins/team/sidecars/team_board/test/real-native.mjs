import { spawn } from 'node:child_process';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

const PORT = 47811;
const BASE = `http://127.0.0.1:${PORT}`;
const cwd = new URL('..', import.meta.url).pathname;

const child = spawn(process.execPath, [
  '--import',
  join(homedir(), '.gemini/antigravity/lib/node_modules/sidecar_sdk/register_loader.js'),
  'main.mjs',
], {
  cwd,
  env: {
    ...process.env,
    ANTIGRAVITY_LS_ADDRESS: '127.0.0.1:1',
    ANTIGRAVITY_CSRF_TOKEN: 'x',
    ANTIGRAVITY_SIDECAR_WEB_PORT: String(PORT),
  },
  stdio: ['ignore', 'pipe', 'pipe'],
});

let stdout = '';
let stderr = '';
child.stdout.on('data', (d) => { stdout += String(d); });
child.stderr.on('data', (d) => { stderr += String(d); });

async function waitForServer(timeoutMs = 8000) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    try {
      const res = await fetch(`${BASE}/team/team.js`);
      if (res) return;
    } catch {
      // not ready
    }
    await delay(200);
  }
  throw new Error('server did not start in time');
}

async function check(path) {
  const res = await fetch(`${BASE}${path}`);
  const body = await res.text();
  return { path, status: res.status, body, preview: body.slice(0, 200) };
}

try {
  await waitForServer();
  const results = [];
  for (const path of ['/', '/team/api/bench', '/team/api/providers', '/team/api/brain?q=lezioni', '/team/team.js']) {
    try {
      results.push(await check(path));
    } catch (err) {
      results.push({ path, status: 0, body: `ERROR: ${err && err.message ? err.message : err}` });
    }
  }
  for (const r of results) {
    console.log(`STATUS ${r.status} ${r.path}`);
    console.log(r.preview.replace(/\n/g, '\\n').slice(0, 200));
    console.log('---');
  }
  const root = results.find((r) => r.path === '/');
  console.log(`HAS_TAB_BENCH=${root ? root.body.includes('tab-bench') : false}`);
  console.log(`CHILD_PID=${child.pid}`);
  if (stderr.trim()) {
    console.log('STDERR_TAIL=' + stderr.trim().split('\n').slice(-5).join(' | '));
  }
} finally {
  try {
    child.kill('SIGTERM');
  } catch {
    // ignore
  }
  // give it a moment, then force
  await delay(300);
  if (!child.killed) {
    try { child.kill('SIGKILL'); } catch {}
  }
}

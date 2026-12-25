import { mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const args = process.argv.slice(2);
const state = args[0] === 'swarm' ? 'swarm' : 'empty';
const width = Number(args[1] || 460);
const height = Number(args[2] || 800);
const outDir = args[3] || join(tmpdir(), 'team-board-shots');
const port = Number(process.env.CDP_PORT || 9333);
const pageUrl = process.env.TEAM_URL || 'http://127.0.0.1:47812/';

mkdirSync(outDir, { recursive: true });

const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = list.find((t) => t.type === 'page');
if (!page) throw new Error('no page target on CDP port ' + port);
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener('open', r));
let id = 0;
const pend = new Map();
const errs = [];
ws.addEventListener('message', (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pend.has(m.id)) { pend.get(m.id)(m.result ?? m.error); pend.delete(m.id); }
  if (m.method === 'Runtime.exceptionThrown') {
    const d = m.params.exceptionDetails;
    errs.push((d.text || 'exception') + ' ' + (d.exception?.description || ''));
  }
  if (m.method === 'Runtime.consoleAPICalled' && m.params.type === 'error') {
    errs.push(m.params.args.map((a) => a.value ?? a.description ?? a.type).join(' '));
  }
});
const send = (method, params = {}) => new Promise((r) => { const i = ++id; pend.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const evalValue = async (expression) => {
  const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) return 'EXCEPTION: ' + (r.exceptionDetails.text || '') + ' ' + (r.exceptionDetails.exception?.description || '');
  return r.result?.value;
};

await send('Runtime.enable');
await send('Page.enable');
// The sidecar serves team.css without cache headers; a reused profile would
// otherwise screenshot a stale stylesheet.
await send('Network.enable');
await send('Network.setCacheDisabled', { cacheDisabled: true });
await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
await send('Page.navigate', { url: pageUrl });
await wait(2800);

const shot = async (name) => {
  const r = await send('Page.captureScreenshot', { format: 'png' });
  const file = join(outDir, `${state}-${name}.png`);
  writeFileSync(file, Buffer.from(r.data, 'base64'));
  console.log('shot', file);
};

const clickTab = async (name) => {
  const expr = `(() => {
    const btn = document.querySelector('[data-tab="${name}"]');
    if (!btn) return 'NO BUTTON ' + ${JSON.stringify(name)};
    btn.click();
    return 'clicked ' + ${JSON.stringify(name)} + ' active=' + [...document.querySelectorAll('.tab.active')].map(x=>x.dataset.tab).join(',');
  })()`;
  const v = await evalValue(expr);
  console.log(v);
  await wait(1400);
};

const tabs = state === 'swarm' ? ['feed', 'bench', 'providers', 'brain'] : ['bench', 'providers', 'brain'];
for (const t of tabs) {
  await clickTab(t);
  await shot(t);
}

const metrics = await evalValue(`JSON.stringify({
  state: ${JSON.stringify(state)},
  width: innerWidth,
  height: innerHeight,
  scrollWidth: document.documentElement.scrollWidth,
  clientWidth: document.documentElement.clientWidth,
  bodyScrollWidth: document.body.scrollWidth,
  scrollWidthMinusInnerWidth: document.documentElement.scrollWidth - innerWidth,
  active: [...document.querySelectorAll('.tab.active')].map((x) => x.dataset.tab),
  boardHidden: !!document.getElementById('board')?.classList.contains('hidden'),
  emptyHidden: !!document.getElementById('empty')?.classList.contains('hidden'),
  standaloneVisible: !!document.getElementById('team-standalone') && !document.getElementById('team-standalone').classList.contains('hidden'),
  tabCount: document.querySelectorAll('.tab[data-tab]').length,
})`);
console.log('metrics:', metrics);
console.log('errors:', JSON.stringify(errs));
ws.close();

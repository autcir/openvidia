// Browser check of the Team sidecar board: family logos on bench and providers,
// network and console cleanliness. Run with the sidecar serving 127.0.0.1:47813.
const { spawn } = require('node:child_process');
const { writeFileSync } = require('node:fs');
const { join } = require('node:path');
const CDP_PORT = 9415;
const BASE = process.argv[2] || 'http://127.0.0.1:47813';
const OUT = __dirname;
const sleep2 = (ms) => new Promise((r) => setTimeout(r, ms));

function startChromium(port) {
  return spawn('chromium', [
    '--headless=new',
    `--remote-debugging-port=${port}`,
    '--no-first-run', '--no-default-browser-check', '--no-sandbox',
    '--mute-audio', '--disable-gpu', '--window-size=1440,900', 'about:blank',
  ]);
}

async function connectCdp(port) {
  for (let i = 0; i < 40; i += 1) {
    try {
      const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      const page = targets.find((t) => t.type === 'page');
      if (page) return page.webSocketDebuggerUrl;
    } catch { /* booting */ }
    await sleep2(250);
  }
  throw new Error('chromium did not expose a debug target');
}

async function openCdp(url) {
  const ws = new WebSocket(url);
  await new Promise((res, rej) => {
    ws.addEventListener('open', res, { once: true });
    ws.addEventListener('error', () => rej(new Error('cdp socket failed')), { once: true });
  });
  let nextId = 0;
  const pending = new Map();
  const events = [];
  ws.addEventListener('message', (event) => {
    const m = JSON.parse(event.data);
    if (m.id !== undefined && pending.has(m.id)) {
      const { res, rej } = pending.get(m.id);
      pending.delete(m.id);
      if (m.error) rej(new Error(m.error.message));
      else res(m.result);
    } else if (m.method) events.push(m);
  });
  async function send(method, params) {
    const id = (nextId += 1);
    const p = new Promise((res, rej) => pending.set(id, { res, rej }));
    ws.send(JSON.stringify({ id, method, params: params || {} }));
    return p;
  }
  await send('Page.enable');
  await send('Runtime.enable');
  await send('Network.enable');
  await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  return { send, events, close: () => ws.close() };
}

async function evaluate(session, expression) {
  const r = await session.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails).slice(0, 300));
  return r.result.value;
}

(async () => {
  const child = startChromium(CDP_PORT);
  const problems = [];
  try {
    const wsUrl = await connectCdp(CDP_PORT);
    const session = await openCdp(wsUrl);
    await session.send('Page.navigate', { url: BASE + '/' });
    await sleep2(4000);
    const bench = await evaluate(session, `(function () {
      const marks = [...document.querySelectorAll('.sq-model-mark')].map((w) => {
        const img = w.querySelector('img');
        return { hasImg: !!img, loaded: !!img && img.complete && img.naturalWidth > 0, src: img ? img.getAttribute('src') : null };
      });
      return { total: marks.length, withImg: marks.filter((m) => m.hasImg).length, loaded: marks.filter((m) => m.loaded).length, sample: marks.slice(0, 4) };
    })()`);
    // Switch to the providers tab and measure the logos there too.
    await evaluate(session, `(function () {
      const btn = document.getElementById('tabbtn-providers');
      if (btn) { btn.click(); return true }
      return false
    })()`);
    await sleep2(3000);
    await evaluate(session, `(function(){ const l = document.querySelector('#modelList, .team-standalone-body, main'); window.scrollTo(0, document.body.scrollHeight); return true })()`);
    await sleep2(2500);
    const providers = await evaluate(session, `(function () {
      const marks = [...document.querySelectorAll('.sq-model-mark')].map((w) => {
        const img = w.querySelector('img');
        return { hasImg: !!img, loaded: !!img && img.complete && img.naturalWidth > 0 };
      });
      return { total: marks.length, withImg: marks.filter((m) => m.hasImg).length, loaded: marks.filter((m) => m.loaded).length };
    })()`);
    if (bench.total === 0) problems.push('T1 no model marks on bench');
    if (bench.withImg < bench.total) problems.push(`T2 ${bench.total - bench.withImg} bench marks without image`);
    if (bench.loaded < bench.withImg) problems.push(`T3 ${bench.withImg - bench.loaded} bench images not loaded`);
    if (providers.total === 0) problems.push('T4 no model marks on providers');
    if (providers.loaded < providers.withImg) problems.push(`T5 ${providers.withImg - providers.loaded} provider images not loaded`);
    const consoleErrors = session.events.filter((e) => e.method === 'Runtime.consoleAPICalled' && e.params && e.params.type === 'error');
    if (consoleErrors.length > 0) problems.push(`T6 console: ${consoleErrors[0].params.args.map((a) => a.value || a.description || '').join(' ').slice(0, 120)}`);
    const pageErrors = session.events.filter((e) => e.method === 'Runtime.exceptionThrown');
    if (pageErrors.length > 0) problems.push('T7 page exception');
    const failures = session.events.filter((e) => e.method === 'Network.loadingFailed');
    if (failures.length > 0) problems.push(`T8 ${failures.length} requests failed`);
    const bad = session.events.filter((e) => e.method === 'Network.responseReceived' && e.params.response.status >= 400);
    if (bad.length > 0) problems.push(`T9 ${bad.length} http errors (${bad[0].params.response.url.slice(0, 80)})`);
    const report = { bench, providers };
    const payload = JSON.stringify({ report, problems }, null, 1);
    writeFileSync(join(OUT, 'report.json'), payload + '\n');
    console.log(payload);
    session.close();
  } finally {
    child.kill();
  }
})().catch((e) => { console.error('FAIL', e); process.exit(1); });
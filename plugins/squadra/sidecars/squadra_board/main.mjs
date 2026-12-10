import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { SidecarApp, Response } from 'sidecar_sdk';
import { nativeBoardDir } from './lib/paths.mjs';
import { readBench, readProviders, readBrain, fetchLiveIds } from './lib/data.mjs';

const __dirname = dirname(fileURLToPath(import.meta.url));
const HOME = homedir();

function readText(name) {
  return readFileSync(join(__dirname, name), 'utf-8');
}

function readJsonSafe(path) {
  try {
    return JSON.parse(readFileSync(path, 'utf-8'));
  } catch {
    return null;
  }
}

function brainPaths() {
  const cfgPath = join(HOME, '.config', 'openvidia', 'squadra.json');
  const cfg = readJsonSafe(cfgPath);
  const fromCfg = cfg && Array.isArray(cfg.brainPaths) ? cfg.brainPaths.filter((p) => typeof p === 'string') : [];
  if (fromCfg.length > 0) return fromCfg;
  const defaults = [
    join(HOME, 'Documents', 'cbrain', '00_Ufficio', 'Lezioni_er0s.md'),
    join(HOME, '.claude', 'CLAUDE.md'),
  ];
  return defaults;
}

function dataPaths() {
  const base = join(HOME, '.cache', 'squadra');
  return {
    banco: join(base, 'banco.json'),
    ranking: join(HOME, '.cache', 'modelli-migliori-oggi.json'),
    stato: join(base, 'provider-stato.json'),
    sonda: join(base, 'sonda.json'),
  };
}

function injectHtml(html) {
  if (typeof html !== 'string' || !html.includes('<nav class="tabs"')) {
    console.error('[squadra] native html has no <nav class="tabs"; serving unchanged');
    return html;
  }

  const tabButtons = [
    '        <button type="button" role="tab" id="tabbtn-bench" aria-controls="tab-bench" aria-selected="false" tabindex="-1" data-tab="bench" class="tab" data-testid="swarm-tab-bench">Bench</button>',
    '        <button type="button" role="tab" id="tabbtn-providers" aria-controls="tab-providers" aria-selected="false" tabindex="-1" data-tab="providers" class="tab" data-testid="swarm-tab-providers">Providers</button>',
    '        <button type="button" role="tab" id="tabbtn-brain" aria-controls="tab-brain" aria-selected="false" tabindex="-1" data-tab="brain" class="tab" data-testid="swarm-tab-brain">Brain</button>',
  ].join('\n');

  const sections = [
    '      <section id="tab-bench" class="tab-body" role="tabpanel" aria-labelledby="tabbtn-bench" data-testid="swarm-bench">',
    '        <div class="sq-panel">',
    '          <div class="sq-panel-head">',
    '            <h2 class="sq-title">Bench</h2>',
    '            <p class="sq-sub">Local model scores and timings from the bench cache.</p>',
    '          </div>',
    '          <div id="sq-bench-status" class="sq-status" role="status">Loading bench data...</div>',
    '          <div class="sq-table-wrap">',
    '            <table class="sq-table" aria-label="Bench results">',
    '              <thead><tr><th>Model</th><th>Provider</th><th>Score</th><th>Seconds</th><th>When</th></tr></thead>',
    '              <tbody id="sq-bench-body"></tbody>',
    '            </table>',
    '          </div>',
    '        </div>',
    '      </section>',
    '      <section id="tab-providers" class="tab-body" role="tabpanel" aria-labelledby="tabbtn-providers" data-testid="swarm-providers">',
    '        <div class="sq-panel">',
    '          <div class="sq-panel-head">',
    '            <h2 class="sq-title">Providers</h2>',
    '            <p class="sq-sub">Quota, probe and live availability by provider.</p>',
    '          </div>',
    '          <div id="sq-providers-status" class="sq-status" role="status">Loading provider data...</div>',
    '          <div id="sq-providers-cards" class="sq-cards"></div>',
    '        </div>',
    '      </section>',
    '      <section id="tab-brain" class="tab-body" role="tabpanel" aria-labelledby="tabbtn-brain" data-testid="swarm-brain">',
    '        <div class="sq-panel">',
    '          <div class="sq-panel-head">',
    '            <h2 class="sq-title">Brain</h2>',
    '            <p class="sq-sub">Search local lessons and decisions notes.</p>',
    '          </div>',
    '          <div class="sq-brain-tools">',
    '            <label class="sq-search-label" for="sq-brain-q">Search</label>',
    '            <input id="sq-brain-q" class="sq-search" type="search" placeholder="Search notes" autocomplete="off" spellcheck="false">',
    '          </div>',
    '          <div id="sq-brain-status" class="sq-status" role="status">Loading notes...</div>',
    '          <div id="sq-brain-results" class="sq-brain-results"></div>',
    '        </div>',
    '      </section>',
  ].join('\n');

  let out = html;
  const navClose = out.indexOf('</nav>');
  if (navClose === -1) {
    console.error('[squadra] native html has no </nav>; serving unchanged');
    return html;
  }
  out = out.slice(0, navClose) + tabButtons + '\n      ' + out.slice(navClose);

  const mainClose = out.lastIndexOf('</main>');
  if (mainClose !== -1) {
    out = out.slice(0, mainClose) + sections + '\n    ' + out.slice(mainClose);
  } else {
    const lastSection = out.lastIndexOf('</section>');
    if (lastSection === -1) {
      console.error('[squadra] native html has no insertion point; serving unchanged');
      return html;
    }
    out = out.slice(0, lastSection + '</section>'.length) + '\n' + sections + out.slice(lastSection + '</section>'.length);
  }

  if (out.includes('</head>')) {
    out = out.replace('</head>', '  <link rel="stylesheet" href="/squadra/squadra.css">\n</head>');
  } else {
    console.error('[squadra] native html has no </head>; serving unchanged');
    return html;
  }
  if (out.includes('</body>')) {
    out = out.replace('</body>', '  <script src="/squadra/squadra.js" defer></script>\n</body>');
  } else {
    console.error('[squadra] native html has no </body>; serving unchanged');
    return html;
  }
  return out;
}

async function installSquadra(app, handlers) {
  const paths = dataPaths();
  const originalIndex = handlers.get('/');

  if (typeof originalIndex === 'function') {
    app.page('/', async (...args) => {
      try {
        const res = await originalIndex(...args);
        if (res instanceof Response) {
          const body = typeof res.body === 'string' ? res.body : String(res.body ?? '');
          return new Response(injectHtml(body), {
            contentType: res.contentType || 'text/html',
            status: res.status || 200,
            headers: res.headers,
          });
        }
        if (typeof res === 'string') {
          return injectHtml(res);
        }
        return res;
      } catch (err) {
        console.error('[squadra] failed to render patched index:', err && err.message ? err.message : err);
        return new Response('Squadra failed to load the native board.', { status: 500, contentType: 'text/plain' });
      }
    });
  } else {
    console.error('[squadra] native index handler not found; serving unchanged');
  }

  app.api('/squadra/squadra.js', () => {
    try {
      return new Response(readText('squadra.js'), { contentType: 'application/javascript' });
    } catch (err) {
      return new Response(`// missing squadra.js: ${err && err.message ? err.message : err}`, { contentType: 'application/javascript', status: 500 });
    }
  }, 'GET');

  app.api('/squadra/squadra.css', () => {
    try {
      return new Response(readText('squadra.css'), { contentType: 'text/css' });
    } catch (err) {
      return new Response(`/* missing squadra.css: ${err && err.message ? err.message : err} */`, { contentType: 'text/css', status: 500 });
    }
  }, 'GET');

  app.api('/squadra/api/bench', () => {
    try {
      return readBench(paths.banco, paths.ranking);
    } catch (err) {
      return { rows: [], error: String(err && err.message ? err.message : err).slice(0, 160) };
    }
  }, 'GET');

  app.api('/squadra/api/providers', async () => {
    try {
      const liveIds = await fetchLiveIds();
      return readProviders(paths.stato, paths.sonda, liveIds, Date.now());
    } catch (err) {
      return { rows: [], providers: [], error: String(err && err.message ? err.message : err).slice(0, 160) };
    }
  }, 'GET');

  app.api('/squadra/api/brain', (data) => {
    try {
      const q = data && typeof data.q === 'string' ? data.q : '';
      return readBrain(brainPaths(), q, new Date());
    } catch (err) {
      return { sources: [], total: 0, query: '', error: String(err && err.message ? err.message : err).slice(0, 160) };
    }
  }, 'GET');
}

function startFallback(nativeDir) {
  const app = new SidecarApp();
  const fallbackHtml = `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Squadra</title>
  <style>
    body { font-family: sans-serif; margin: 2rem; line-height: 1.5; color: #1f2937; background: #f8fafc; }
    .box { max-width: 48rem; padding: 1rem 1.25rem; background: #fff; border: 1px solid #d1d5db; border-radius: 8px; }
    code { background: #f3f4f6; padding: 0.1rem 0.3rem; border-radius: 4px; }
  </style>
</head>
<body>
  <div class="box">
    <h1>Squadra</h1>
    <p>Antigravity native swarm panel not found. Squadra tabs need it.</p>
    <p>Expected native board folder: <code>${nativeDir ? nativeDir : 'not found'}</code></p>
  </div>
</body>
</html>`;
  const handler = () => fallbackHtml;
  app.page('/', handler);

  const handlers = new Map();
  handlers.set('/', handler);
  // install our API routes even in fallback mode
  void installSquadra(app, handlers).then(() => app.run()).catch((err) => {
    console.error('[squadra] fallback install failed:', err && err.message ? err.message : err);
    void app.run();
  });
}

const nativeDir = nativeBoardDir(process.env, HOME);
if (!nativeDir) {
  startFallback(nativeDir);
} else {
  const originalPage = SidecarApp.prototype.page;
  const originalRun = SidecarApp.prototype.run;
  const pageHandlers = new WeakMap();
  let installed = false;

  SidecarApp.prototype.page = function patchedPage(path, handler) {
    let map = pageHandlers.get(this);
    if (!map) {
      map = new Map();
      pageHandlers.set(this, map);
    }
    map.set(path, handler);
    return originalPage.call(this, path, handler);
  };

  SidecarApp.prototype.run = async function patchedRun() {
    if (!installed) {
      installed = true;
      try {
        await installSquadra(this, pageHandlers.get(this) || new Map());
      } catch (err) {
        console.error('[squadra] install failed:', err && err.message ? err.message : err);
      }
    }
    return originalRun.call(this);
  };

  try {
    await import(pathToFileURL(join(nativeDir, 'main.mjs')).href);
  } catch (err) {
    console.error('[squadra] failed to import native board:', err && err.message ? err.message : err);
    // Restore prototypes before fallback to avoid double patching.
    SidecarApp.prototype.page = originalPage;
    SidecarApp.prototype.run = originalRun;
    startFallback(nativeDir);
  }
}

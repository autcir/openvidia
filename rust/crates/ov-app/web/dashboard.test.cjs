const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const vm = require('node:vm')
const path = require('node:path')

// Execute the shipped dashboard, with DOM and transport adapters only. The
// action handlers, catalog refresh and rendering are the production functions.
function dashboard(fetch) {
  function element() {
    const listeners = {}
    const classes = new Set()
    const subs = new Map()
    return { children: [], value: '', textContent: '', className: '', style: '', html: '',
      attrs: {}, _listeners: listeners,
      classList: {
        _set: classes,
        add(...v) { v.forEach(x => classes.add(x)) },
        remove(...v) { v.forEach(x => classes.delete(x)) },
        toggle(v) { const now = classes.has(v); if (now) classes.delete(v); else classes.add(v); return !now },
        contains(v) { return classes.has(v) }
      },
      setAttribute(k, v) { this.attrs[k] = String(v) },
      getAttribute(k) { return this.attrs[k] },
      removeAttribute(k) { delete this.attrs[k] },
      toggleAttribute(name, force) { if (force === undefined) { if (this.attrs[name]) delete this.attrs[name]; else this.attrs[name] = '' } else { if (force) this.attrs[name] = ''; else delete this.attrs[name] } },
      addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn) },
      removeEventListener() {}, focus() {}, remove() {},
      removeChild(x) { const i = this.children.indexOf(x); if (i >= 0) this.children.splice(i, 1) },
      appendChild(x) { this.children.push(x); x.parent = this },
      closest(sel) { const key = sel.replace(/^\[|\]$/g, ''); for (let n = this; n; n = n.parent) if (key in n.attrs) return n; return null },
      // One stable child per selector: repeated lookups see the same node. A
      // selector for an attribute this element owns is served from its children.
      querySelector(sel) {
        const attr = sel.startsWith('[') && sel.endsWith(']') ? sel.slice(1, -1) : ''
        if (attr) { const hit = this.children.find(c => attr in c.attrs); if (hit) return hit }
        if (!subs.has(sel)) subs.set(sel, element()); return subs.get(sel)
      },
      set innerHTML(value) { this.children = []; this.html = value },
      get innerHTML() { return this.html || '' }
    }
  }
  const nodes = new Map()
  const selectorNodes = new Map()
  const eventSources = []
  const confirmControl = { value: true }
  const context = vm.createContext({ fetch, console, URLSearchParams, Date, AbortController,
    localStorage: { getItem() { return null }, setItem() {} },
    sessionStorage: { getItem() { return 'test-control-token' }, setItem() {} },
    location: { search: '', pathname: '/' }, history: { replaceState() {} },
    document: { documentElement: element(), querySelectorAll(sel) { return selectorNodes.get(sel) || [] },
      createElement: element, getElementById(id) { if (!nodes.has(id)) nodes.set(id, element()); return nodes.get(id) } },
    EventSource: class { constructor() { eventSources.push(this) } }, setInterval() {}, setTimeout() {}, clearTimeout() {},
    confirmControl, confirm: () => confirmControl.value
  })
  const source = fs.readFileSync(path.join(__dirname, 'main.js'), 'utf8')
  vm.runInContext(source.split('/* ── Init ─')[0], context)
  vm.runInContext('renderUsage = () => {}; const notices = []; toast = (text, level) => notices.push({text, level})', context)
  return { run: code => vm.runInContext(code, context), nodes, eventSources, selectorNodes }
}
const reply = (data, status = 200) => ({ ok: status < 400, status, json: async () => data, text: async () => JSON.stringify(data) })

for (const [action, route, variable, before, after, response] of [
  ["setModel('vendor/new')", '/api/model', 'activeModel', 'vendor/old', 'vendor/new', {ok:true, model:'vendor/new'}],
  ["setThinking('off')", '/api/thinking', 'thinkingMode', 'auto', 'off', {ok:true, mode:'off'}],
  ["setEffort('max')", '/api/reasoning-effort', 'reasoningEffort', 'auto', 'max', {ok:true, effort:'max'}]
]) {
  test(`${route}: authenticate and apply confirmed state`, async () => {
    const calls = []
    const d = dashboard(async (url, options) => { calls.push({url, options}); return reply(url === route ? response : {}) })
    d.run(`${variable} = ${JSON.stringify(before)}`)
    await d.run(action)
    assert.equal(calls[0].url, route)
    assert.equal(calls[0].options.headers['X-OpenVidia-Token'], 'test-control-token')
    assert.equal(d.run(variable), after)
    assert.equal(d.run('notices.at(-1).level'), 'ok')
  })
  for (const result of [reply({error:'denied'}, 401), reply({error:'unavailable'}, 503), reply({ok:false,error:'invalid setting'})]) {
    test(`${route}: rejected requests preserve previous state (${result.status})`, async () => {
      const d = dashboard(async () => result)
      d.run(`${variable} = ${JSON.stringify(before)}`)
      await d.run(action)
      assert.equal(d.run(variable), before)
      assert.equal(d.run('notices.at(-1).level'), 'error')
    })
  }
}

test('the viewport allows browser zoom', () => {
  const html = fs.readFileSync(path.join(__dirname, 'index.html'), 'utf8')
  assert.doesNotMatch(html, /user-scalable=no|maximum-scale=1/)
})

test('both themes are shipped and the dark default has a reason', () => {
  const html = fs.readFileSync(path.join(__dirname, 'index.html'), 'utf8')
  const css = fs.readFileSync(path.join(__dirname, 'styles.css'), 'utf8')
  assert.match(html, /data-theme="dark"/)
  assert.match(css, /\[data-theme="light"\]/)
  assert.match(css, /prefers-reduced-motion:\s*reduce/)
})

test('model health shows measured traffic and circuit state, with empty state', async () => {
  const d = dashboard(async url => {
    if (url === '/api/model-health') return reply({
      'vendor/good': {requests: 10, success: 9, failure_rate: 0.1, median_ttft: 0.4, gateway_timeouts: 0, rate_limited: 1, too_slow: 0, circuit_open: false, consecutive_failures: 0},
      'vendor/down': {requests: 4, success: 0, failure_rate: 1, median_ttft: 0, gateway_timeouts: 4, rate_limited: 0, too_slow: 0, circuit_open: true, consecutive_failures: 3}
    })
    return reply({})
  })
  d.run("allModels = [{id:'vendor/good'},{id:'vendor/down'}]")
  await d.run('pollHealth()')
  assert.equal(d.nodes.get('healthCount').textContent, '2')
  const rows = d.nodes.get('healthList').children
  assert.match(rows[0].children[0].children[1].textContent, /4 req/)
  assert.match(rows[0].children[0].children[2].textContent, /circuit open/)
  assert.match(rows[1].children[0].children[1].textContent, /median TTFT 0.4s/)

  const empty = dashboard(async url => url === '/api/model-health' ? reply({}) : reply({}))
  empty.run("allModels = [{id:'vendor/good'}]")
  await empty.run('pollHealth()')
  assert.equal(empty.nodes.get('healthCount').textContent, '0')
  assert.match(empty.nodes.get('healthStatus').textContent, /No model traffic yet/)
})

test('a resting model is listed with the time left, even without other traffic', async () => {
  const d = dashboard(async url => url === '/api/model-health'
    ? reply({'vendor/good': {requests: 0, success: 0, failure_rate: 0, median_ttft: 0, circuit_open: false, consecutive_failures: 0, resting_s: 290}})
    : reply({}))
  d.run("allModels = [{id:'vendor/good'}]")
  await d.run('pollHealth()')
  assert.equal(d.nodes.get('healthCount').textContent, '1')
  assert.match(d.nodes.get('healthList').children[0].children[0].children[2].textContent, /resting 5 min/)
})

test('traffic store adds p95 TTFT and tokens/s to model health', async () => {
  const d = dashboard(async url => {
    if (url === '/api/model-health') return reply({'vendor/good': {requests: 2, success: 2, failure_rate: 0, median_ttft: 0.4, circuit_open: false, consecutive_failures: 0}})
    if (url === '/ops/traffic') return reply({models: [{model: 'vendor/good', samples: 10, reliability: 1, ttft_p50_s: 0.5, ttft_p95_s: 1.2, total_p50_s: 2.4, tokens_per_s: 42.5}]})
    return reply({})
  })
  d.run("allModels = [{id:'vendor/good'}]")
  await d.run('pollHealth()')
  const row = d.nodes.get('healthList').children[0]
  const text = row.children[0].children[1].textContent
  assert.match(text, /10 req/)
  assert.match(text, /median TTFT 0\.4s/)
  assert.match(text, /p95 TTFT 1\.2s/)
  assert.match(text, /42\.5 tok\/s/)
})

test('daily bench shows quality with its source and a stale warning', async () => {
  const d = dashboard(async url => {
    if (url === '/ops/bench') return reply({
      bench: { updated_epoch_s: 1_700_000_000, fresh: false, models: 3, error: null },
      ranking: { updated_epoch_s: 1_700_003_600, fresh: true, models: 10, error: null },
      models: [
        { model: 'nvidia/good', quality: 0.82, quality_source: 'bench', quality_when: '2020-01-01T00:00:00Z', seconds: 40, ranking_score: 0.7 },
        { model: 'opencode/free', quality: 0.95, quality_source: 'ranking', quality_when: '2999-01-01T00:00:00Z', seconds: 12, ranking_score: 0.95 }
      ]
    })
    return reply({})
  })
  await d.run('pollBench()')
  assert.equal(d.nodes.get('benchCount').textContent, '2')
  assert.match(d.nodes.get('benchStatus').textContent, /stale/)
  assert.match(d.nodes.get('benchStatus').className, /warn/)
  const rows = d.nodes.get('benchList').children
  assert.equal(rows.length, 2)
  const texts = rows.map(r => r.children[0].children.map(c => c.textContent).join(' | '))
  assert.match(texts[0], /nvidia\/good/)
  assert.match(texts[0], /quality 0\.82/)
  assert.match(texts[0], /40s/)
  assert.match(texts[0], /bench/)
  assert.match(texts[0], /stale/)
  assert.match(texts[1], /quality 0\.95/)
  assert.match(texts[1], /ranking/)
  assert.doesNotMatch(texts[1], /stale/)
})

test('daily bench says when no run exists yet', async () => {
  const d = dashboard(async url => url === '/ops/bench'
    ? reply({ bench: { updated_epoch_s: null, fresh: null, models: 0, error: null }, ranking: { updated_epoch_s: null, fresh: null, models: 0, error: null }, models: [] })
    : reply({}))
  await d.run('pollBench()')
  assert.match(d.nodes.get('benchStatus').textContent, /not run yet/)
  assert.match(d.nodes.get('benchList').html, /No daily bench yet/)
})

test('a failed failover is visible in the model list', async () => {
  const d = dashboard(async url => url === '/v1/models' ? reply({data: [
    {id: 'vendor/down', failovers_24h: 3, health: {requests: 3, success: 0, failure_rate: 1, median_ttft: 0, circuit_open: true, consecutive_failures: 3}}
  ]}) : reply({model: 'vendor/down'}))
  d.run("modelFilter = 'all'")
  await d.run('fetchModels()')
  const item = d.nodes.get('modelList').children[0]
  const texts = item.children.map(c => c.textContent)
  assert.ok(texts.some(t => /3 failovers 24h/.test(t)), JSON.stringify(texts))
  assert.ok(texts.some(t => /down/.test(t)), JSON.stringify(texts))
})

test('status reports the port actually bound', async () => {
  const d = dashboard(async url => url === '/api/status' ? reply({running:true,port:1974,keys:2,upstream:{status:'ok',latency_ms:42}}) : reply({}))
  await d.run('updateRunningState()')
  assert.equal(d.nodes.get('portDisplay').textContent, '1974')
  assert.equal(d.nodes.get('hKeyCount').textContent, '2 keys')
  assert.equal(d.nodes.get('upText').textContent, '42ms')
  assert.match(d.nodes.get('hUpstream').className, /up-ok/)
})

test('upstream degradation is visible, not shown as healthy', async () => {
  const d = dashboard(async () => reply({running:true,port:1919,keys:2,upstream:{status:'degraded',healthy:1,total:2}}))
  await d.run('updateRunningState()')
  assert.equal(d.nodes.get('upText').textContent, '1/2 up')
  assert.match(d.nodes.get('hUpstream').className, /up-degraded/)
})

test('catalog refresh discovers new models and preserves the last good list after an outage', async () => {
  let response = reply({data:[{id:'vendor/new', capabilities:{tools:true}}]})
  const d = dashboard(async url => url === '/v1/models' ? response : reply({}))
  await d.run('fetchModels()')
  assert.equal(d.run('allModels[0].id'), 'vendor/new')
  assert.equal(d.run('allModels[0].capabilities.tools'), true)
  assert.match(d.nodes.get('catalogStatus').textContent, /Catalog refreshed/)
  response = reply({error:'busy'}, 503)
  await d.run('fetchModels()')
  assert.equal(d.run('allModels[0].id'), 'vendor/new')
  assert.match(d.nodes.get('catalogStatus').textContent, /refresh failed/)
  response = reply({data:[{id:'vendor/newer'}]})
  await d.run('fetchModels()')
  assert.equal(d.run('allModels[0].id'), 'vendor/newer')
  assert.doesNotMatch(d.nodes.get('catalogStatus').textContent, /refresh failed/)
})

test('invalid catalog does not destroy a previous successful result', async () => {
  let response = reply({data:[{id:'vendor/model'}]})
  const d = dashboard(async url => url === '/v1/models' ? response : reply({}))
  await d.run('fetchModels()')
  response = reply({error:'bad catalog'})
  await d.run('fetchModels()')
  assert.equal(d.run('allModels.length'), 1)
  assert.match(d.nodes.get('catalogStatus').textContent, /Invalid model catalog/)
})

test('retired active model and favorites remain visible but cannot be selected or probed', async () => {
  let calls = 0
  const d = dashboard(async url => { if (url === '/v1/models') { calls++; return reply({data:[{id:'vendor/live'}]}) }; return reply({model:'vendor/retired'}) })
  d.run("activeModel = 'vendor/retired'; presets = ['vendor/retired']; modelFilter = 'starred'")
  await d.run('fetchModels()')
  assert.match(d.nodes.get('activeModelDisplay').textContent, /unavailable/)
  const item = d.nodes.get('modelList').children[0]
  assert.match(item.className, /unavailable/)
  assert.equal(item.onclick, undefined)
  assert.equal(item.children.at(-1).children[0].disabled, true)
  await d.run("setModel('vendor/retired')")
  assert.equal(calls, 1)
  assert.equal(d.run('activeModel'), 'vendor/retired')
})

test('model rows are keyboard reachable (D1)', () => {
  const d = dashboard(async () => reply({}))
  d.run("allModels = [{id:'vendor/alpha', catalog:{endpoint_kind:'free_chat',updated_at:'2026-01-01T00:00:00Z'}}]")
  d.run("modelFilter = 'all'")
  d.run('renderModelList()')
  const item = d.nodes.get('modelList').children[0]
  assert.equal(item.getAttribute('role'), 'button')
  assert.equal(item.getAttribute('tabindex'), '0')
  // Enter on the row selects the model
  d.run("setModel = (id) => { chosen = id }")
  ;(item._listeners['keydown'] || []).forEach(fn => fn({key:'Enter', preventDefault(){}}))
  assert.equal(d.run('chosen'), 'vendor/alpha')
  // A retired row is not keyboard reachable
  d.run("allModels = [{id:'vendor/beta', catalog:{endpoint_kind:'free_chat',updated_at:'2026-01-01T00:00:00Z'}, unavailable:true}]")
  d.run('renderModelList()')
  const dead = d.nodes.get('modelList').children[0]
  assert.equal(dead.getAttribute('aria-disabled'), 'true')
  assert.equal(dead.getAttribute('tabindex'), '-1')
})

test('key copy and delete controls are accessible and confirmed (D2, D9)', async () => {
  let revealed = null
  let removed = null
  const d = dashboard(async url => {
    if (url === '/api/keys/reveal') { revealed = true; return reply({ok:true, key:'nvapi-test-key'}) }
    if (url === '/api/keys/remove') { removed = true; return reply({ok:true, keys:['nvapi-a','nvapi-b']}) }
    return reply({})
  })
  d.run("keys = ['nvapi-a','nvapi-b']")
  d.run('renderKeys({active_index:0, key_stats:{0:{success:1,requests:1,last_used:0},1:{success:0,requests:0,last_used:0}}})')
  const row = d.nodes.get('keysList').children[0]
  const copyBtn = row.children[1]
  assert.equal(copyBtn.getAttribute('aria-label'), 'Copy key')
  // A native button: the browser turns Enter and Space into this click, so there is no keydown handler (it would copy twice).
  assert.equal((copyBtn._listeners['keydown'] || []).length, 0)
  copyBtn.onclick()
  assert.equal(revealed, true)
  const acts = row.children[2]
  const delBtn = acts.children[acts.children.length - 1]
  assert.equal(delBtn.getAttribute('aria-label'), 'Delete key')
  // Refusing the confirmation aborts the deletion
  d.run("confirmControl.value = false")
  delBtn.onclick()
  assert.equal(removed, null)
  // Accepting the confirmation deletes the key
  d.run("confirmControl.value = true")
  delBtn.onclick()
  assert.equal(removed, true)
})

test('collapsible panels toggle aria-expanded and inert (D3)', () => {
  const d = dashboard(async () => reply({}))
  const panel = d.run('document.createElement("div")')
  const hd = d.run('document.createElement("div")')
  const body = d.run('document.createElement("div")')
  panel.appendChild(hd); panel.appendChild(body)
  hd.attrs['data-toggle'] = ''; panel.attrs['data-dropdown'] = ''; body.attrs['data-body'] = ''
  // The shipped initialiser for [data-toggle] runs only at load; run that exact
  // block again against a panel built by the test.
  d.selectorNodes.set('[data-toggle]', [hd])
  d.run(`
    const src = ${JSON.stringify(fs.readFileSync(path.join(__dirname, 'main.js'), 'utf8'))}
    const start = src.indexOf('document.querySelectorAll(\\'[data-toggle]\\')')
    const end = src.indexOf('/* ── Running State')
    new Function('document', src.slice(start, end))(document)
  `)
  assert.equal(hd.getAttribute('role'), 'button')
  assert.equal(hd.getAttribute('tabindex'), '0')
  assert.equal(hd.getAttribute('aria-expanded'), 'false')
  assert.equal(body.getAttribute('inert'), '')
  // Enter opens
  ;(hd._listeners['keydown'] || []).forEach(fn => fn({key:'Enter', preventDefault(){}}))
  assert.equal(hd.getAttribute('aria-expanded'), 'true')
  assert.equal(body.getAttribute('inert'), undefined)
  // Space also toggles
  ;(hd._listeners['keydown'] || []).forEach(fn => fn({key:' ', preventDefault(){}}))
  assert.equal(hd.getAttribute('aria-expanded'), 'false')
  assert.equal(body.getAttribute('inert'), '')
})

test('toasts are announced in a polite live region (D5)', () => {
  const d = dashboard(async () => reply({}))
  d.run('ensureToastContainer()')
  const container = d.nodes.get('toast-container')
  assert.equal(container.getAttribute('role'), 'status')
  assert.equal(container.getAttribute('aria-live'), 'polite')
  d.run('toast("a","ok"); toast("b","error")')
  assert.equal(d.run('notices.length'), 2)
  assert.equal(d.run('notices[1].level'), 'error')
})

test('log keeps at most 500 entries and counts them (D6)', () => {
  const d = dashboard(async () => reply({}))
  const now = Math.floor(Date.now() / 1000)
  for (let i = 0; i < 520; i++) d.run(`appendLog('ok','msg ${i}',${now + i})`)
  assert.equal(d.nodes.get('logArea').children.length, 500)
  assert.equal(d.nodes.get('logCount').textContent, 500)
  assert.equal(d.run('_logEntries'), 500)
})

test('restart shows the server error field instead of a fixed text (D6)', async () => {
  const d = dashboard(async () => reply({ok:false, error:'restart requires the foreground process owner'}, 400))
  const restart = d.nodes.get('restartBtn')
  for (const fn of restart._listeners.click || []) await fn()
  assert.equal(d.run('notices.length'), 1)
  assert.equal(d.run('notices[0].level'), 'error')
  assert.match(d.run('notices[0].text'), /restart requires the foreground process owner/)
})

test('an empty key filter shows its empty state with the filter text (D12)', () => {
  const d = dashboard(async () => reply({}))
  d.run("keys = ['nvapi-a']")
  d.run("keyFilter = 'cooldown'")
  d.run('renderKeys({active_index:-1, key_stats:{0:{success:1,requests:1,last_used:0}}})')
  const empty = d.nodes.get('keysEmpty')
  assert.equal(empty.classList.contains('hidden'), false)
  assert.equal(empty.querySelector('.empty-ttl').textContent, 'No keys match this filter')
  // A filter with a matching row hides it again
  d.run("keyFilter = 'fresh'")
  d.run('renderKeys({active_index:-1, key_stats:{0:{success:1,requests:1,last_used:0}}})')
  assert.equal(empty.classList.contains('hidden'), true)
})

test('with no keys at all the empty state keeps its original text, not the filter text', () => {
  const d = dashboard(async () => reply({}))
  d.run("keys = []")
  d.run("keyFilter = 'cooldown'")
  d.run('renderKeys({active_index:-1, key_stats:{}})')
  const empty = d.nodes.get('keysEmpty')
  assert.equal(empty.classList.contains('hidden'), false)
  assert.equal(empty.querySelector('.empty-ttl').textContent, 'No keys loaded')
  assert.equal(empty.querySelector('.empty-desc').textContent, 'Add keys with the button above')
})

test('key list is drawn before the catalog returns (D10)', async () => {
  let releaseCatalog
  const slowCatalog = new Promise(r => { releaseCatalog = r })
  const d = dashboard(async url => {
    if (url === '/api/keys') return reply({ok:true, keys:['nvapi-a','nvapi-b']})
    if (url === '/api/keys/stats') return reply({active_index:0, key_stats:{0:{success:1,requests:1,last_used:0},1:{success:0,requests:0,last_used:0}}})
    if (url === '/v1/models') return slowCatalog
    return reply({})
  })
  // Replay the shipped start-up in order, stopping while the catalog is pending.
  d.run("keyFilter = 'all'")
  await d.run("api('GET','/api/keys').then(d => { keys = d.keys || [] })")
  await d.run("api('GET','/api/keys/stats').catch(() => null).then(renderKeys)")
  assert.equal(d.nodes.get('keysList').children.length, 2)
  assert.equal(d.run('catalogLoaded'), false)
  // The catalog resolves later; the key rows stay as they were.
  releaseCatalog(reply({data:[]}))
  await d.run('fetchModels()')
  assert.equal(d.run('catalogLoaded'), true)
  assert.equal(d.nodes.get('keysList').children.length, 2)
})

function evidence(overrides = {}) {
  return {status:'passed',tested_at:new Date(Date.now()-60000).toISOString(),expires_at:new Date(Date.now()+3600000).toISOString(),stream:true,tool_call:true,tool_result:true,opencode:false,...overrides}
}

test('Tested tools requires fresh complete protocol evidence, not mere successful traffic', () => {
  const d = dashboard(async () => reply({}))
  const models = [
    {id:'vendor/tools',validation:evidence()},
    {id:'vendor/opencode',validation:evidence({opencode:true})},
    {id:'vendor/answered',health:{success:20,failure_rate:0}},
    {id:'vendor/missing-result',validation:evidence({tool_result:false})},
    {id:'vendor/missing-stream',validation:evidence({stream:false})},
    {id:'vendor/missing-call',validation:evidence({tool_call:false})},
    {id:'vendor/failed',validation:evidence({status:'failed'})},
    {id:'vendor/expired',validation:evidence({expires_at:new Date(Date.now()-1000).toISOString()})},
    {id:'vendor/down',validation:evidence(),health:{circuit_open:true}},
    {id:'vendor/failing',validation:evidence(),health:{requests:8,failure_rate:.75,consecutive_failures:1}},
    {id:'openvidia',validation:evidence()}
  ]
  d.run(`allModels = ${JSON.stringify(models)}`)
  assert.equal(d.run('modelFilter'), 'tested')
  assert.equal(d.run('getFilteredModels().map(m => m.id).sort().join()'), 'vendor/opencode,vendor/tools')
  assert.equal(d.run('validationState(allModels[0]).opencode'), false)
  assert.equal(d.run('validationState(allModels[1]).opencode'), true)
})

test('favorite changes roll back on API failure', async () => {
  const d = dashboard(async () => reply({error:'offline'}, 503))
  d.run("presets = ['vendor/old']")
  assert.equal(await d.run("savePresets(['vendor/new'])"), false)
  assert.equal(d.run('presets.join()'), 'vendor/old')
})


test('refreshes do not overlap while the provider is slow', async () => {
  let resolveFetch
  let requests = 0
  const d = dashboard(async url => {
    if (url !== '/v1/models') return reply({})
    requests++
    return new Promise(resolve => { resolveFetch = resolve })
  })
  const first = d.run('fetchModels()')
  await d.run('fetchModels()')
  assert.equal(requests, 1)
  resolveFetch(reply({data:[]}))
  await first
  assert.equal(d.run('catalogFetchPending'), false)
})

test('Recent lists official dated free chat API models, preserving date order', () => {
  const d = dashboard(async () => reply({}))
  d.run("modelFilter = 'recent'")
  d.run(`allModels = [
    {id:'vendor/old',catalog:{endpoint_kind:'free_chat',updated_at:'2026-10-01T00:00:00Z'}},
    {id:'vendor/new',catalog:{endpoint_kind:'free_chat',updated_at:'2026-11-13T00:00:00Z'}},
    {id:'vendor/legacy'},
    {id:'vendor/embedding',catalog:{endpoint_kind:'other',updated_at:'2026-11-14T00:00:00Z'}},
    {id:'vendor/undated',catalog:{endpoint_kind:'free_chat',updated_at:'not-a-date'}},
    {id:'openvidia',catalog:{endpoint_kind:'free_chat',updated_at:'2026-11-14T00:00:00Z'}}
  ]; activeModel = 'vendor/old'`)
  assert.equal(d.run('getFilteredModels().map(m => m.id).join()'), 'vendor/new,vendor/old')
  d.run("modelFilter = 'all'")
  assert.equal(d.run('getFilteredModels().length'), 6)
})

test('Recent renders official names, exact IDs, dates and use cases as text', async () => {
  const model = {id:'vendor/current', catalog:{endpoint_kind:'free_chat',updated_at:'2026-11-13T12:00:00Z',display_name:'Current <Model>',use_cases:['Agentic coding','Tool use']}}
  const d = dashboard(async url => url === '/v1/models' ? reply({data:[model],catalog:{refreshed_at:'2026-11-13T12:30:00Z',stale:false}}) : reply({model:'vendor/other'}))
  d.run("modelFilter = 'recent'")
  await d.run('fetchModels()')
  const info = d.nodes.get('modelList').children[0].children[0]
  // The row starts with the vendor logo, so the name is picked by class, not index.
  const field = cls => {
    for (const el of info.children) if (el.className.split(' ').indexOf(cls) !== -1) return el
    throw new Error(`no element with class ${cls}`)
  }
  assert.equal(field('browser-name').textContent, 'Current <Model>')
  assert.equal(field('browser-id').textContent, 'vendor/current')
  assert.equal(field('browser-date').textContent, 'Updated 2026-11-13')
  assert.equal(field('browser-use-cases').textContent, 'Agentic coding · Tool use')
  assert.match(d.nodes.get('catalogInfo').textContent, /not benchmark strength/)
  d.nodes.get('modelSearch').value = 'agentic'
  assert.equal(d.run('getFilteredModels().length'), 1)
  assert.equal(d.run('activeModel'), 'vendor/other')
})

test('Recent exposes metadata outages and keeps full API catalog accessible', async () => {
  const d = dashboard(async url => url === '/v1/models' ? reply({data:[{id:'vendor/legacy'}],catalog:{stale:true,matched_models:0}}) : reply({}))
  d.run("modelFilter = 'recent'")
  await d.run('fetchModels()')
  assert.equal(d.run('getFilteredModels().length'), 0)
  assert.match(d.nodes.get('catalogInfo').textContent, /metadata is unavailable/)
  d.run("modelFilter = 'all'")
  assert.equal(d.run('getFilteredModels()[0].id'), 'vendor/legacy')
  d.run("allModels = [{id:'vendor/current',catalog:{endpoint_kind:'free_chat',updated_at:'2026-11-13T00:00:00Z'}}]; renderCatalogStatus()")
  assert.match(d.nodes.get('catalogInfo').textContent, /Metadata is stale/)
})

test('API failures show structured error text rather than raw JSON or an HTML server page', async () => {
  const structured = dashboard(async () => reply({error:{message:'Provider temporarily unavailable'}}, 503))
  await assert.rejects(structured.run("api('POST', '/api/test-model', {model:'vendor/model'})"), /Provider temporarily unavailable/)
  const html = dashboard(async () => ({ok:false,status:500,json:async () => { throw new SyntaxError('Unexpected token < from private server dump') }}))
  await assert.rejects(html.run("api('POST', '/api/test-model', {model:'vendor/model'})"), /HTTP 500: server returned an invalid response/)
  const rejected = dashboard(async () => reply({ok:false,detail:'This model did not return a completion'}))
  await assert.rejects(rejected.run("api('POST', '/api/test-model', {model:'vendor/model'})"), /did not return a completion/)
})


test('Latest failed and expired evidence is visible and cannot remain in Tested tools', async () => {
  let models = [{id:'vendor/model', validation:evidence({opencode:true})}]
  const d = dashboard(async url => url === '/v1/models' ? reply({data:models}) : reply({}))
  await d.run('fetchModels()')
  assert.equal(d.run('getFilteredModels().length'), 1)
  const firstInfo = d.nodes.get('modelList').children[0].children[0]
  assert.equal(firstInfo.children.at(-1).textContent, 'OpenCode client passed')
  models = [{id:'vendor/model',validation:evidence({status:'failed',reason:'tool_result_missing'})}]
  await d.run('fetchModels()')
  assert.equal(d.run('getFilteredModels().length'), 0)
  d.run("modelFilter = 'all'; renderModelList()")
  assert.match(d.nodes.get('modelList').children[0].children[0].children.at(-1).textContent, /^Latest tool check failed · checked/)
  assert.match(d.nodes.get('modelList').children[0].children[0].children.at(-1).title, /tool result missing/)
  d.run(`allModels[0].validation = ${JSON.stringify(evidence({expires_at:new Date(Date.now()-1000).toISOString()}))}; renderModelList()`)
  assert.match(d.nodes.get('modelList').children[0].children[0].children.at(-1).textContent, /^Tool check expired · checked/)
})

test('Check tools authenticates its request and refreshes the saved validation evidence', async () => {
  const calls = []
  let model = {id:'vendor/model'}
  const passed = evidence()
  const d = dashboard(async (url, options) => {
    calls.push({url,options})
    if (url === '/api/validate-model') { model = {...model, validation:passed}; return reply({ok:true,validation:passed}) }
    if (url === '/v1/models') return reply({data:[model]})
    return reply({})
  })
  d.run(`allModels = [${JSON.stringify(model)}]`)
  await d.run("validateModel('vendor/model', {disabled:false,textContent:''})")
  assert.equal(calls[0].url, '/api/validate-model')
  assert.equal(calls[0].options.headers['X-OpenVidia-Token'], 'test-control-token')
  assert.equal(JSON.parse(calls[0].options.body).model, 'vendor/model')
  assert.equal(d.run('getFilteredModels().length'), 1)
  assert.equal(d.run('notices[0].level'), 'ok')
})


test('Historical log replay displays the event occurrence time, not receipt time', () => {
  const d = dashboard(async () => reply({}))
  const timestamp = 946684800
  d.eventSources[0].onmessage({data:JSON.stringify({id:1,msg:'Historical model timeout',timestamp})})
  const row = d.nodes.get('logArea').children[0]
  assert.equal(row.children[0].textContent, new Date(timestamp*1000).toLocaleTimeString('en-GB',{hour:'2-digit',minute:'2-digit',second:'2-digit'}))
  assert.equal(row.children[0].title, '2000-01-01T00:00:00.000Z')
  assert.equal(row.children[1].textContent, 'Historical model timeout')
})

test('Log events without valid timestamps explicitly show unknown time', () => {
  const d = dashboard(async () => reply({}))
  d.run("appendLog('info', 'Old untimestamped event')")
  d.run("appendLog('info', 'Invalid timestamp', NaN)")
  for (const row of d.nodes.get('logArea').children) {
    assert.equal(row.children[0].textContent, 'unknown')
    assert.equal(row.children[0].title, 'Event timestamp unavailable')
  }
})


test('Fresh tool proof recovers a model after historical failures once consecutive failures reset', () => {
  const d = dashboard(async () => reply({}))
  const models = [
    {id:'vendor/recovered',validation:evidence(),health:{requests:100,failure_rate:.9,consecutive_failures:0,circuit_open:false}},
    {id:'vendor/current-failure',validation:evidence(),health:{requests:100,failure_rate:.1,consecutive_failures:1,circuit_open:false}},
    {id:'vendor/open-circuit',validation:evidence(),health:{requests:100,failure_rate:.1,consecutive_failures:0,circuit_open:true}}
  ]
  d.run(`allModels = ${JSON.stringify(models)}`)
  assert.equal(d.run('getFilteredModels().map(m => m.id).join()'), 'vendor/recovered')
  d.run('renderModelList()')
  assert.equal(d.nodes.get('modelList').children[0].children.some(child => child.textContent === 'failing'), false)
})

test('providers panel shows each pool and manages provider keys', async () => {
  const calls = []
  const d = dashboard(async (url, options) => {
    calls.push({url, options})
    if (url === '/api/providers') return reply({providers: [
      {id:'nim', prefix:'on-nim', label:'NVIDIA NIM', keys:2, live_keys:2, keys_masked:['nvapi-…'], endpoints:[{healthy:true}], healthy_endpoints:1, catalog:{models:0}, key_stats:{}},
      {id:'openrouter', prefix:'on-opr', label:'OpenRouter', keys:1, live_keys:1, keys_masked:['sk-or-…'], endpoints:[{healthy:true}], healthy_endpoints:1, catalog:{models:3}, key_stats:{}}
    ], total_keys:3, live_keys:3})
    if (url === '/api/provider-keys/add') return reply({ok:true, provider:'openrouter', keys:['sk-or-…','sk-new-…']})
    if (url === '/api/provider-keys/remove') return reply({ok:true, provider:'openrouter', keys:['sk-new-…']})
    return reply({})
  })
  await d.run('pollProviders()')
  assert.equal(d.nodes.get('providerCount').textContent, '2')
  assert.match(d.nodes.get('providerStatus').textContent, /2\/2/)
  const textOf = node => [node.textContent || '', ...(node.children || []).map(textOf)].join(' ')
  const rows = d.nodes.get('providerList').children
  assert.equal(rows.length, 2)
  const openrouterText = textOf(rows[1])
  assert.match(openrouterText, /OpenRouter/)
  assert.match(openrouterText, /catalog 3 models/)
  assert.match(openrouterText, /sk-or-…/)
  d.run("document.getElementById('providerSelect').value = 'openrouter'; document.getElementById('newProviderKeyInput').value = 'sk-new-value'")
  await d.run('addProviderKey()')
  const addCall = calls.find(c => c.url === '/api/provider-keys/add')
  assert.ok(addCall)
  const addBody = JSON.parse(addCall.options.body)
  assert.equal(addBody.provider, 'openrouter')
  assert.equal(addBody.key, 'sk-new-value')
  assert.equal(d.nodes.get('newProviderKeyInput').value, '')
  await d.run("removeProviderKey('openrouter', 0)")
  assert.ok(calls.some(c => c.url === '/api/provider-keys/remove'))
})

test('provider filter narrows the model list', () => {
  const d = dashboard(async () => reply({}))
  d.run("providers = [{id:'nim',label:'NVIDIA NIM',prefix:'on-nim'},{id:'tokenrouter',label:'TokenRouter',prefix:'on-tkr'}]; allModels = [{id:'vendor/nim',provider:'nim'},{id:'on-tkr/foo/bar',provider:'tokenrouter'}]; modelFilter = 'all'")
  d.run("providerFilter = 'tokenrouter'")
  d.run('renderModelList()')
  assert.equal(d.nodes.get('modelList').children.length, 1)
  const textOf = node => [node.textContent || '', ...(node.children || []).map(textOf)].join(' ')
  const rowText = textOf(d.nodes.get('modelList').children[0])
  assert.match(rowText, /on-tkr\/foo\/bar/)
})

test('All hides models that cannot chat until somebody searches for them', () => {
  const d = dashboard(async () => reply({}))
  d.run("modelFilter = 'all'; allModels = [{id:'a/chat',chat:true},{id:'a/embed',chat:false},{id:'a/unknown'}]")
  assert.equal(d.run('getFilteredModels().map(m => m.id).join()'), 'a/chat,a/unknown')
  d.nodes.get('modelSearch').value = 'embed'
  assert.equal(d.run('getFilteredModels().map(m => m.id).join()'), 'a/embed')
})

test('a refused key is reported and the form stays open', async () => {
  const sent = []
  const d = dashboard(async (url, init) => { sent.push([url, init && init.body]); return reply({ok:false,refused:true,error:'NVIDIA refused this key'}) })
  d.nodes.get('newKeyInput').value = 'nvapi-wrong'
  await d.nodes.get('confirmAddKeyBtn')._listeners.click[0]()
  assert.equal(JSON.parse(sent[0][1]).check, true)
  assert.equal(d.run('notices.at(-1).text'), 'NVIDIA refused this key')
  assert.equal(d.nodes.has('keyAddForm'), false, 'the form is not touched')
  assert.equal(d.nodes.get('confirmAddKeyBtn').disabled, false)
})

test('without a key the page asks for one first, and stops asking once it has it', async () => {
  let total = 0
  const d = dashboard(async () => reply({running:true, port:1919, total_keys:total}))
  await d.run('updateRunningState()')
  assert.equal(d.nodes.get('statusText').textContent, 'Add a key to start')
  assert.equal(d.nodes.get('statusDot').querySelector('.pulse-dot').className, 'pulse-dot waiting')
  assert.ok(d.nodes.get('panels').classList.contains('first-run'))
  total = 1
  await d.run('updateRunningState()')
  assert.equal(d.nodes.get('statusText').textContent, 'Running')
  assert.equal(d.nodes.get('panels').classList.contains('first-run'), false)
})

test('with no model chosen and none tested the page opens on All, unless a filter was picked', async () => {
  const catalog = { data: [{ id: 'a/chat', chat: true }] }
  const fetch = async url => reply(url === '/v1/models' ? catalog : { model: '' })
  const d = dashboard(fetch)
  await d.run('fetchModels()')
  assert.equal(d.run('modelFilter'), 'all')
  const picked = dashboard(fetch)
  picked.run('filterChosen = true')
  await picked.run('fetchModels()')
  assert.equal(picked.run('modelFilter'), 'tested')
})

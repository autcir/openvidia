let theme = localStorage.getItem('openvidia-theme') || 'dark'
let keys = []
let activeModel = ''
let allModels = []
let presets = []
let _logEntries = 0
let modelFilter = 'tested'
let filterChosen = false
let keyFilter = 'active'
let providers = []
let providerFilter = 'all'
let _lastKeyStats = null

// Catalog and health come from the proxy. Never bake model ids into this UI.
let catalogLoaded = false
let catalogRefreshedAt = null
let catalogError = ''
let catalogFetchPending = false
let catalogMetadata = {}

const $ = id => document.getElementById(id)

/* ── Control-plane token ─────────────────────────
   The proxy hands it over in the URL on open. It goes into sessionStorage and
   out of the address bar immediately: leaving it there would put a live
   credential into the window title, the history, and any screenshot. */
const TOKEN_HEADER = 'X-OpenVidia-Token'

function readToken() {
  const fromUrl = new URLSearchParams(location.search).get('token')
  if (fromUrl) {
    sessionStorage.setItem('openvidia-token', fromUrl)
    history.replaceState(null, '', location.pathname)
    return fromUrl
  }
  return sessionStorage.getItem('openvidia-token') || ''
}

let controlToken = readToken()

/* ── API helper ──────────────────────────────── */
function serverMessage(data, fallback) {
  const value = data?.detail || data?.error
  if (typeof value === 'string') return value.slice(0, 240)
  if (value && typeof value.message === 'string') return value.message.slice(0, 240)
  return fallback
}

async function api(method, path, body) {
  const opts = { method, headers: {} }
  if (controlToken) opts.headers[TOKEN_HEADER] = controlToken
  if (body) { opts.headers['Content-Type'] = 'application/json'; opts.body = JSON.stringify(body) }
  const r = await fetch(path, opts)
  if (r.status === 401) {
    throw new Error('This dashboard has no control token. Reopen it from the OpenVidia app, or append ?token=<contents of ~/.config/openvidia/control_token>')
  }
  let data
  try { data = await r.json() } catch (_) { throw new Error(`HTTP ${r.status}: server returned an invalid response. Try again or check the service.`) }
  if (!r.ok) throw new Error(serverMessage(data, `HTTP ${r.status}: request failed`))
  if (data && data.ok === false) throw new Error(serverMessage(data, 'Request rejected'))
  return data
}

/* ── Toast ──────────────────────────────────── */
let _toastTimer = null
let _toastLast = 0
function ensureToastContainer() {
  const container = $('toast-container')
  if (container && !container.getAttribute('role')) {
    container.setAttribute('role', 'status')
    container.setAttribute('aria-live', 'polite')
  }
}
function toast(msg, level = 'info') {
  const icons = { ok: '✓', error: '✕', warn: '⚠', info: 'ℹ' }
  const current = $('toast-container').querySelector('.toast')
  if (current) {
    current.classList.add('toast-out')
    setTimeout(() => current.remove(), 260)
  }
  const el = document.createElement('div')
  el.className = 'toast'
  // msg carries server text verbatim, including upstream error bodies, so
  // it is set as text, never parsed as markup.
  const ic = document.createElement('span')
  ic.className = `toast-icon ${level}`; ic.textContent = icons[level] || icons.info
  const tx = document.createElement('span'); tx.textContent = msg
  el.appendChild(ic); el.appendChild(tx)
  $('toast-container').appendChild(el)
  ensureToastContainer()
  clearTimeout(_toastTimer)
  _toastTimer = setTimeout(() => {
    el.classList.add('toast-out'); setTimeout(() => el.remove(), 260)
  }, 6000)
  el.addEventListener('mouseenter', () => clearTimeout(_toastTimer))
  el.addEventListener('mouseleave', () => { _toastTimer = setTimeout(() => { el.classList.add('toast-out'); setTimeout(() => el.remove(), 260) }, 6000) })
}

/* ── Theme ──────────────────────────────────── */
function applyTheme(t) {
  theme = t
  document.documentElement.setAttribute('data-theme', t)
  $('themeLabel').textContent = t === 'dark' ? 'Dark' : 'Light'
  $('themeToggle').setAttribute('aria-label', t === 'dark' ? 'Switch to light theme' : 'Switch to dark theme')
  localStorage.setItem('openvidia-theme', t)
}
$('themeToggle').addEventListener('click', () => applyTheme(theme === 'dark' ? 'light' : 'dark'))
applyTheme(theme)

/* ── Bento Dropdowns ────────────────────────── */
document.querySelectorAll('[data-toggle]').forEach(hd => {
  const panel = hd.closest('[data-dropdown]')
  const body = panel.querySelector('[data-body]')
  const open = () => panel.classList.contains('open')
  hd.setAttribute('role', 'button')
  hd.setAttribute('tabindex', '0')
  hd.setAttribute('aria-expanded', String(open()))
  if (body) body.toggleAttribute('inert', !open())
  const toggle = () => {
    const now = panel.classList.toggle('open')
    hd.setAttribute('aria-expanded', String(now))
    if (body) body.toggleAttribute('inert', !now)
  }
  hd.addEventListener('click', toggle)
  hd.addEventListener('keydown', e => {
    if (e.key === 'Enter') toggle()
    if (e.key === ' ') { e.preventDefault(); toggle() }
  })
})

/* ── Running State ──────────────────────────── */
function renderUpstream(up) {
  const badge = $('hUpstream')
  const dot = $('upDot')
  const txt = $('upText')
  if (!badge) return
  const st = (up && up.status) || 'unknown'
  const ms = up && up.latency_ms
  badge.className = `header-stat upstream-badge up-${st}`
  if (st === 'ok') {
    txt.textContent = ms != null ? `${Math.round(ms)}ms` : 'ok'
    badge.title = 'NVIDIA model metadata is reachable; inference availability must be checked separately'
  } else if (st === 'slow') {
    txt.textContent = ms != null ? `slow ${Math.round(ms)}ms` : 'slow'
    badge.title = `NVIDIA metadata is slow (${(up && up.detail) || 'high latency'}); this does not establish inference or key health`
  } else if (st === 'degraded') {
    txt.textContent = `${(up && up.healthy) || 0}/${(up && up.total) || 0} up`
    badge.title = 'Some NVIDIA endpoints are blacklisted after failures; the proxy is still serving through the others'
  } else if (st === 'down') {
    txt.textContent = 'down'
    badge.title = 'Every NVIDIA endpoint is blacklisted after failures; requests wait for the breaker to half-open'
  } else {
    txt.textContent = '…'
    badge.title = 'NVIDIA metadata reachability has not been measured yet'
  }
}

// Without a key nothing can answer: say so, and put the key form first and open.
let firstRun = false
function renderFirstRun(on) {
  if (on) {
    $('statusText').textContent = 'Add a key to start'
    $('statusDot').querySelector('.pulse-dot').className = 'pulse-dot waiting'
  }
  if (on === firstRun) return
  firstRun = on
  const grid = $('panels')
  if (on) { grid.classList.add('first-run'); $('keyAddForm').classList.remove('hidden') }
  else grid.classList.remove('first-run')
  renderCatalogStatus()
}

async function updateRunningState() {
  try {
    const st = await api('GET', '/api/status')
    const running = st.running
    $('statusText').textContent = running ? 'Running' : 'Stopped'
    $('statusDot').querySelector('.pulse-dot').className = `pulse-dot ${running ? 'running' : ''}`
    const total = st.total_keys ?? st.keys ?? 0
    renderFirstRun(running && total === 0)
    if (st.port) $('portDisplay').textContent = String(st.port)
    $('stopBtn').style.display = running ? '' : 'none'
    $('startBtn').style.display = running ? 'none' : ''
    $('hKeyCount').textContent = `${total} ${total === 1 ? 'key' : 'keys'}`
    renderUpstream(st.upstream)
  } catch (_) {
    $('statusText').textContent = 'Offline'
    $('statusDot').querySelector('.pulse-dot').className = 'pulse-dot'
  }
}

let _statsErrorToastAt = 0
$('stopBtn').addEventListener('click', async () => { try { await api('POST', '/api/stop'); toast('Proxy stopped', 'warn') } catch (e) { toast(e && e.message ? e.message : 'Request failed', 'error') } await updateRunningState() })
$('startBtn').addEventListener('click', async () => { try { await api('POST', '/api/start'); toast('Proxy started', 'ok') } catch (e) { toast(e && e.message ? e.message : 'Request failed', 'error') } await updateRunningState() })

$('restartBtn').addEventListener('click', async () => {
  $('restartBtn').textContent = '⟳…'
  try { await api('POST', '/api/restart'); toast('Restarting…', 'info') } catch (e) { toast(e && e.message ? e.message : 'Request failed', 'error') }
  $('restartBtn').textContent = '⟳'
})

/* ── Stats polling ───────────────────────────── */
$('portDisplay').textContent = '1919'
setInterval(async () => {
  try {
    const s = await api('GET', '/api/stats')
    $('statReqs').textContent = s.requests
    $('statOk').textContent = s.success
    $('statRots').textContent = s.rotations
    const cd = s.cooldowns || 0
    $('statCooldowns').textContent = cd
    $('cdMini').classList.toggle('warn', cd > 0)
    $('hRpm').textContent = `${s.total_rpm || 0} RPM`
    await updateRunningState()
  } catch (e) {
    const now = Date.now()
    if (now - _statsErrorToastAt >= 30000) {
      _statsErrorToastAt = now
      toast(e && e.message ? e.message : 'Request failed', 'error')
    }
  }
}, 2000)

/* ── Starred models (= presets = quick-pick shortlist) ────── */
async function loadPresets() {
  try { const r = await api('GET', '/api/presets'); presets = r.presets || [] } catch (_) { presets = [] }
  renderFilters(); renderModelList()
}
async function savePresets(next) {
  try {
    await api('POST', '/api/presets', { presets: next })
    presets = next
    renderFilters(); renderModelList()
    return true
  } catch (e) { toast(`Could not save favorites: ${e.message}`, 'error'); return false }
}

// Antigravity answers with the catalog or the favorites only (cloudcode_scope.json).
async function loadCloudScope() {
  try {
    const r = await api('GET', '/api/cloudcode-scope')
    $('cloudScopeToggle').checked = r.only_favorites === true
  } catch (_) { $('cloudScopeToggle').checked = false }
}
$('cloudScopeToggle').addEventListener('change', async e => {
  const only = e.target.checked === true
  try {
    await api('POST', '/api/cloudcode-scope', { only_favorites: only })
    toast(only ? 'Antigravity will list your favorites only' : 'Antigravity will list the full catalog', 'ok')
  } catch (err) {
    e.target.checked = !only
    toast(`Could not change the Antigravity list: ${err && err.message ? err.message : 'request failed'}`, 'error')
  }
})

function shortLabel(id) {
  return id.split('/').pop()
}

async function setModel(id) {
  if (catalogLoaded && id && !allModels.some(m => m.id === id)) {
    toast('This model is absent from the current catalog. Refresh or choose another model.', 'error')
    return
  }
  try {
    const result = await api('POST', '/api/model', { model: id })
    activeModel = result.model ?? id
    renderCatalogStatus()
    renderModelList(); renderUsage()
    await Promise.all([loadThinking(), loadEffort(), loadFallback()])
    toast(`Model: ${activeModel || 'none'}`, 'ok')
  } catch (e) { toast(`Model change failed: ${e.message}`, 'error') }
}

async function loadModel() {
  try { const r = await api('GET', '/api/model'); activeModel = r.model || ''; renderCatalogStatus() } catch (e) { toast(e && e.message ? e.message : 'Request failed', 'error') }
  loadThinking()
  loadEffort()
  loadFallback()
}

document.querySelectorAll('.think-btn').forEach(b => {
  b.addEventListener('click', () => setThinking(b.dataset.think))
})

/* ── Reasoning toggle ─────────────────────────
   A hybrid reasoning model withholds every byte until it finishes thinking.
   The switch is per active model and stored server-side, so all four CLIs
   pick it up without touching their own configs. */
let thinkingMode = 'auto'

function renderThinking() {
  document.querySelectorAll('.think-btn').forEach(b => {
    b.classList.toggle('active', b.dataset.think === thinkingMode)
  })
}

async function loadThinking() {
  try {
    const r = await api('GET', '/api/thinking')
    thinkingMode = r.mode || 'auto'
    renderThinking()
  } catch (e) { toast(e && e.message ? e.message : 'Request failed', 'error') }
}

async function setThinking(mode) {
  try {
    const result = await api('POST', '/api/thinking', { mode })
    thinkingMode = result.mode ?? mode
    renderThinking()
    toast(`Thinking: ${thinkingMode}${activeModel ? ' (' + activeModel + ')' : ''}`, 'ok')
  } catch (e) { toast(`Thinking change failed: ${e.message}`, 'error') }
}

/* ── Reasoning effort ──────────────────────────
   Finer granularity than thinking on/off.
   Kimi K3.1 uses native low/high/max; medium maps to high. */
let reasoningEffort = 'auto'

document.querySelectorAll('.effort-btn').forEach(b => {
  b.addEventListener('click', () => setEffort(b.dataset.effort))
})

function renderEffort() {
  document.querySelectorAll('.effort-btn').forEach(b => {
    b.classList.toggle('active', b.dataset.effort === reasoningEffort)
  })
}

async function loadEffort() {
  try {
    const r = await api('GET', '/api/reasoning-effort')
    reasoningEffort = r.effort || 'auto'
    renderEffort()
  } catch (e) { toast(e && e.message ? e.message : 'Request failed', 'error') }
}

async function setEffort(effort) {
  try {
    const result = await api('POST', '/api/reasoning-effort', { effort })
    reasoningEffort = result.effort ?? effort
    renderEffort()
    toast(`Effort: ${reasoningEffort}${activeModel ? ' (' + activeModel + ')' : ''}`, 'ok')
  } catch (e) { toast(`Effort change failed: ${e.message}`, 'error') }
}

/* ── Fallback toggle ───────────────────────────
   When a model's circuit is open, the proxy can either failover to the
   next healthy preset or return 503. off = never failover, on = always. */
let fallbackMode = 'off'

document.querySelectorAll('.fallback-btn').forEach(b => {
  b.addEventListener('click', () => setFallback(b.dataset.fallback))
})

function renderFallback() {
  document.querySelectorAll('.fallback-btn').forEach(b => {
    b.classList.toggle('active', b.dataset.fallback === fallbackMode)
  })
}

async function loadFallback() {
  try {
    const r = await api('GET', '/api/fallback')
    fallbackMode = r.fallback || 'off'
    renderFallback()
  } catch (e) { toast(e && e.message ? e.message : 'Request failed', 'error') }
}

async function setFallback(mode) {
  try {
    await api('POST', '/api/fallback', { fallback: mode })
    fallbackMode = mode
    renderFallback()
    toast(`Fallback: ${mode}${activeModel ? ' (' + activeModel + ')' : ''}`, 'ok')
  } catch (e) { toast(`Fallback change failed: ${e.message}`, 'error') }
}

/* ── Models browser ──────────────────────────── */
const FILTERS = ['tested', 'recent', 'starred', 'all']

// Logo of the model family, or a colored monogram when no logo is bundled yet.
function modelMark(m) {
  const rawId = String(m.upstream_id || m.id || '').replace(/^on-(nim|opr|tkr|exp)\//, '')
  const fam = rawId.split('/')[0] || m.owned_by || ''
  if (typeof m.logo === 'string' && /^\/logos\/[\w.-]+$/.test(m.logo)) {
    const wrap = document.createElement('span')
    wrap.className = 'model-logo'
    const img = document.createElement('img')
    img.src = m.logo
    img.alt = ''
    img.width = 20
    img.height = 20
    img.loading = 'lazy'
    img.decoding = 'async'
    wrap.appendChild(img)
    wrap.title = fam
    return wrap
  }
  if (!fam) return null
  const mark = document.createElement('span')
  mark.className = 'model-mark'
  mark.textContent = fam.slice(0, 1).toUpperCase()
  mark.title = fam
  let hash = 0
  for (const ch of fam) hash = (hash * 31 + ch.charCodeAt(0)) % 360
  mark.style.background = `hsl(${hash} 62% 42%)`
  return mark
}

function validationState(model) {
  const evidence = model.validation
  if (!evidence || typeof evidence !== 'object') return { eligible: false, kind: '', label: 'Tools not tested', detail: 'Use Check tools for streaming and a tool-result round trip.' }
  const tested = Date.parse(evidence.tested_at)
  const expires = Date.parse(evidence.expires_at)
  const now = Date.now()
  const fresh = Number.isFinite(tested) && Number.isFinite(expires) && tested <= now && expires > now && expires > tested
  const checksPassed = evidence.stream === true && evidence.tool_call === true && evidence.tool_result === true
  const unhealthy = model.health?.circuit_open || model.health?.consecutive_failures > 0
  const recorded = Number.isFinite(tested) ? `Checked ${new Date(tested).toLocaleString()}` : 'Check time unavailable'
  const reason = typeof evidence.reason === 'string' ? evidence.reason.replaceAll('_', ' ') : ''
  if (evidence.status === 'failed') return { eligible: false, kind: 'failed', label: 'Latest tool check failed', detail: `${recorded}${reason ? ': ' + reason : ''}. Run Check tools again.` }
  if (evidence.status !== 'passed' || !checksPassed) return { eligible: false, kind: 'warn', label: 'Tool check incomplete', detail: `${recorded}. Streaming, tool call and tool result must all pass.` }
  if (!fresh) return { eligible: false, kind: 'warn', label: 'Tool check expired', detail: `${recorded}. Run Check tools to refresh the evidence.` }
  if (unhealthy) return { eligible: false, kind: 'failed', label: 'Currently failing', detail: `${recorded}; recent traffic reports failures. Run Check tools before relying on this model.` }
  return { eligible: true, kind: 'passed', label: 'Tools passed', detail: `${recorded}; valid until ${new Date(expires).toLocaleString()}. Streaming, tool call and tool result passed; this is not a coding-quality benchmark.`, opencode: evidence.opencode === true }
}
function modelProvider(m) {
  if (m && typeof m.provider === 'string' && m.provider) return m.provider
  const id = String((m && m.id) || '')
  if (id.startsWith('on-opr/')) return 'openrouter'
  if (id.startsWith('on-tkr/')) return 'tokenrouter'
  if (id.startsWith('on-exp/')) return 'experiential'
  return 'nim'
}

function providerLabel(id) {
  const known = providers.find(p => p.id === id)
  if (known && known.label) return known.label
  return ({nim:'NVIDIA NIM', openrouter:'OpenRouter', tokenrouter:'TokenRouter', experiential:'Experiential'}[id]) || id
}

function getFilteredModels() {
  let list
  if (modelFilter === 'tested') {
    list = allModels.filter(m => m.id !== 'openvidia' && validationState(m).eligible)
      .sort((a, b) => Date.parse(b.validation.tested_at) - Date.parse(a.validation.tested_at) || a.id.localeCompare(b.id))
  } else if (modelFilter === 'recent') {
    // Official update dates measure recency, never relative model strength.
    list = allModels.filter(m => m.id !== 'openvidia' && m.catalog?.endpoint_kind === 'free_chat' && Number.isFinite(Date.parse(m.catalog.updated_at)))
      .sort((a, b) => Date.parse(b.catalog.updated_at) - Date.parse(a.catalog.updated_at) || a.id.localeCompare(b.id))
  } else if (modelFilter === 'starred') {
    // in the order they were starred
    list = presets.map(id => allModels.find(m => m.id === id) || { id, owned_by: '', unavailable: catalogLoaded })
  } else {
    // Embedding, safety and detection models cannot chat: a search still finds them.
    list = allModels.filter(m => m.chat !== false || m.id === activeModel || $('modelSearch').value)
  }
  if (providerFilter !== 'all') list = list.filter(m => modelProvider(m) === providerFilter)
  const q = ($('modelSearch').value || '').toLowerCase()
  if (q) list = list.filter(m => [m.id, m.catalog?.display_name || '', ...(Array.isArray(m.catalog?.use_cases) ? m.catalog.use_cases : [])].some(value => String(value).toLowerCase().includes(q)))
  // Keep Recent strictly ordered by official date; the header shows the active model.
  if (activeModel && modelFilter !== 'recent') {
    const i = list.findIndex(m => m.id === activeModel)
    if (i > 0) { const [a] = list.splice(i, 1); list.unshift(a) }
  }
  return list
}

function renderProviderFilters() {
  const c = $('providerFilters'); if (!c) return
  const counts = new Map()
  for (const m of allModels) {
    const id = modelProvider(m)
    counts.set(id, (counts.get(id) || 0) + 1)
  }
  const ids = ['all']
  for (const p of providers) if (p.id && p.id !== 'all' && !ids.includes(p.id)) ids.push(p.id)
  for (const id of counts.keys()) if (!ids.includes(id)) ids.push(id)
  if (providers.length === 0 && !ids.includes('nim')) ids.push('nim')
  c.innerHTML = ''
  for (const id of ids) {
    const b = document.createElement('button')
    b.type = 'button'
    b.className = `browser-filter ${providerFilter === id ? 'active' : ''}`
    const count = id === 'all' ? allModels.filter(m => m.id !== 'openvidia').length : (counts.get(id) || 0)
    b.textContent = `${id === 'all' ? 'All providers' : providerLabel(id)} ${count}`
    b.title = id === 'all' ? 'Show models from every provider' : `Show only ${providerLabel(id)} models`
    b.onclick = () => { providerFilter = id; renderProviderFilters(); renderModelList() }
    c.appendChild(b)
  }
}

function renderFilters() {
  renderProviderFilters()
  const c = $('modelFilters'); c.innerHTML = ''
  FILTERS.forEach(f => {
    const b = document.createElement('button')
    b.className = `browser-filter ${f === modelFilter ? 'active' : ''}`
    if (f === 'tested') { b.textContent = 'Tested tools'; b.title = 'Fresh successful streaming, tool-call and tool-result checks; not a model-strength ranking' }
    else if (f === 'recent') { b.textContent = 'Recent'; b.title = 'Recent free chat API models from NVIDIA Build, ordered by official update date; recency is not a quality ranking' }
    else if (f === 'starred') b.innerHTML = `★ Favorites <span class="filter-count">${presets.length}</span>`
    else b.textContent = 'All'
    b.onclick = () => { filterChosen = true; modelFilter = f; renderFilters(); renderModelList(); renderCatalogStatus() }
    c.appendChild(b)
  })
}

function renderCatalogStatus() {
  const absent = catalogLoaded && activeModel && !allModels.some(m => m.id === activeModel)
  $('activeModelDisplay').textContent = (activeModel || 'none') + (absent ? ' : unavailable in catalog' : '')
  const status = $('catalogStatus')
  status.className = `catalog-status${catalogError || absent ? ' warn' : ''}`
  const freshness = catalogRefreshedAt ? `Catalog refreshed ${catalogRefreshedAt.toLocaleTimeString()}` : 'Catalog not loaded'
  status.textContent = catalogError
    ? `${freshness}: refresh failed; showing the last successful catalog. ${catalogError}`
    : `${freshness}${absent ? ' : choose another active model; it is no longer listed.' : ''}`
  const count = allModels.filter(m => m.id !== 'openvidia' && m.catalog?.endpoint_kind === 'free_chat' && Number.isFinite(Date.parse(m.catalog.updated_at))).length
  const officialTime = Date.parse(catalogMetadata.refreshed_at)
  $('catalogInfo').textContent = modelFilter === 'tested'
    ? `${allModels.filter(m => m.id !== 'openvidia' && validationState(m).eligible).length} models have fresh tool checks. OpenCode has a separate client-test badge. Use Check tools in Recent or All. No quality ranking.`
    : count
    ? `Recent: ${count} free chat API models from NVIDIA Build’s latest page. Ordered by update date, not benchmark strength.${Number.isFinite(officialTime) ? ' Metadata checked ' + new Date(officialTime).toLocaleString() + '.' : ''}${catalogMetadata.stale ? ' Metadata is stale; showing the last successful refresh.' : ''} All lists every chat model; search also finds the others.`
    : 'Recent metadata is unavailable. Open All for the complete API catalog; previews without API access are not selectable.'
  $('catalogInfo').className = `catalog-status${catalogMetadata.stale || !count ? ' warn' : ''}`
  if (firstRun) {
    status.className = $('catalogInfo').className = 'catalog-status'
    status.textContent = 'The models appear here after you add a key.'
    $('catalogInfo').textContent = ''
    $('modelList').textContent = ''
  }
}

async function fetchModels() {
  if (catalogFetchPending) return
  catalogFetchPending = true
  const controller = new AbortController()
  const deadline = setTimeout(() => controller.abort(), 15000)
  try {
    const r = await fetch('/v1/models', { signal: controller.signal })
    if (!r.ok) throw new Error(`HTTP ${r.status}`)
    const d = await r.json()
    const models = d.data || d.models
    if (!Array.isArray(models) || models.some(m => !m || typeof m.id !== 'string')) throw new Error('Invalid model catalog')
    allModels = models.map(m => ({ ...m, provider: modelProvider(m), owned_by: m.owned_by || '', health: m.health || null, failovers_24h: m.failovers_24h || 0 }))
    catalogMetadata = d.catalog && typeof d.catalog === 'object' ? d.catalog : {}
    catalogLoaded = true
    catalogRefreshedAt = new Date()
    catalogError = ''
    await loadModel()
    // Nothing chosen and nothing tested yet: the tested list would be an empty first screen.
    if (!filterChosen && modelFilter === 'tested' && !activeModel && !allModels.some(m => m.validation)) modelFilter = 'all'
    renderFilters(); renderModelList(); renderUsage()
  } catch (e) {
    catalogError = e.name === 'AbortError' ? 'Request timed out' : e.message
    if (!catalogLoaded) $('modelList').textContent = 'Catalog unavailable. Retrying automatically.'
  } finally {
    clearTimeout(deadline)
    catalogFetchPending = false
  }
  renderCatalogStatus()
}
$('refreshModelsBtn').addEventListener('click', fetchModels)
// Refresh the catalog every 60s: NVIDIA removes/renames models without notice,
// and the list has to follow along without a page reload.
setInterval(fetchModels, 60000)

async function testModel(id, btn) {
  btn.className = 'browser-test testing'; btn.textContent = '…'
  const r = document.createElement('div'); r.className = 'test-result'
  btn.parentElement.parentElement.after(r)
  try {
    const res = await api('POST', '/api/test-model', { model: id })
    if (res.ok) { r.className = 'test-result ok'; r.textContent = `✓ ${String(res.response || '').slice(0, 80)}`; btn.className = 'browser-test done'; btn.textContent = '✓' }
    else { r.className = 'test-result fail'; r.textContent = `✗ ${serverMessage(res, 'Availability check failed')}`.slice(0, 120); btn.className = 'browser-test fail'; btn.textContent = '✗' }
  } catch (e) { r.className = 'test-result fail'; r.textContent = `✗ ${e.message.slice(0, 80)}`; btn.className = 'browser-test fail'; btn.textContent = '✗' }
  setTimeout(() => r.remove(), 8000)
  setTimeout(() => { btn.className = 'browser-test'; btn.textContent = '▶' }, 5000)
}

async function validateModel(id, button) {
  button.disabled = true
  button.textContent = 'Checking…'
  try {
    const result = await api('POST', '/api/validate-model', { model: id })
    if (!result.validation || typeof result.validation !== 'object') throw new Error('Server did not return tool-check evidence')
    const model = allModels.find(m => m.id === id)
    if (model && result.validation) model.validation = result.validation
    const state = validationState(model || { validation: result.validation })
    toast(state.eligible ? `Tools passed: ${id}` : `${state.label}: ${id}`, state.eligible ? 'ok' : 'warn')
    renderModelList(); renderCatalogStatus()
  } catch (e) { toast(`Tool check failed: ${e.message}`, 'error') }
  finally {
    button.disabled = false
    button.textContent = 'Check tools'
    await fetchModels()
  }
}

function renderModelList() {
  const f = getFilteredModels()
  $('modelCount').textContent = `${f.length} / ${allModels.length}`
  if (!f.length) {
    const hint = modelFilter === 'tested'
      ? 'No fresh passing tool checks. Open Recent or All and click Check tools. An availability response alone does not qualify.'
      : modelFilter === 'recent'
      ? 'No recent API models with official metadata. Open All to browse the complete catalog.'
      : modelFilter === 'starred'
      ? 'No starred models: tap ☆ on any model in All'
      : 'No models found'
    $('modelList').innerHTML = `<div class="browser-empty">${hint}</div>`
    return
  }
  $('modelList').innerHTML = ''
  f.forEach(m => {
    const item = document.createElement('div')
    item.className = `browser-item ${m.id === activeModel ? 'active' : ''}${m.unavailable ? ' unavailable' : ''}`
    item.setAttribute('role', 'button')
    if (m.unavailable) {
      item.setAttribute('tabindex', '-1')
      item.setAttribute('aria-disabled', 'true')
    } else {
      item.setAttribute('tabindex', '0')
    }
    item.addEventListener('keydown', e => {
      if (m.unavailable) return
      if (e.key === 'Enter') setModel(m.id)
      if (e.key === ' ') { e.preventDefault(); setModel(m.id) }
    })
    // m.id / m.owned_by / m.health come straight from the upstream /v1/models
    // response (enriched by the proxy with ModelHealth). Remote data never
    // becomes markup.
    const info = document.createElement('div'); info.className = 'browser-info'
    const logo = modelMark(m)
    if (logo) info.appendChild(logo)
    const officialName = typeof m.catalog?.display_name === 'string' ? m.catalog.display_name : ''
    const nm = document.createElement('span'); nm.className = 'browser-name'; nm.textContent = officialName || m.id
    info.appendChild(nm)
    if (officialName && officialName !== m.id) {
      const id = document.createElement('span'); id.className = 'browser-id'; id.textContent = m.id
      info.appendChild(id)
    }
    const updated = Date.parse(m.catalog?.updated_at)
    if (Number.isFinite(updated)) {
      const date = document.createElement('span'); date.className = 'browser-date'
      date.textContent = `Updated ${new Date(updated).toISOString().slice(0, 10)}`
      date.title = 'Official NVIDIA Build update date; not a benchmark or release-date guarantee'
      info.appendChild(date)
    }
    if (Array.isArray(m.catalog?.use_cases) && m.catalog.use_cases.length) {
      const tags = document.createElement('span'); tags.className = 'browser-use-cases'
      tags.textContent = m.catalog.use_cases.slice(0, 3).join(' · ')
      tags.title = m.catalog.use_cases.join(' · ')
      info.appendChild(tags)
    }
    // The vendor sits in the metadata line, third column of .browser-info,
    // before the validation badges: the row keeps one meta line.
    if (m.owned_by) {
      const ow = document.createElement('span'); ow.className = 'browser-owner'; ow.textContent = m.owned_by
      info.appendChild(ow)
    }
    const evidence = validationState(m)
    const result = document.createElement('span'); result.className = `validation-badge ${evidence.kind}`
    const checkedAt = Date.parse(m.validation?.tested_at)
    const expiresAt = Date.parse(m.validation?.expires_at)
    result.textContent = evidence.label + (Number.isFinite(checkedAt) ? ` · checked ${new Date(checkedAt).toLocaleTimeString()}` : '')
    if (evidence.eligible && Number.isFinite(expiresAt)) result.textContent += ` · expires ${new Date(expiresAt).toLocaleTimeString()}`
    result.title = evidence.detail
    info.appendChild(result)
    if (evidence.opencode) {
      const client = document.createElement('span'); client.className = 'validation-badge passed'
      client.textContent = 'OpenCode client passed'; client.title = evidence.detail
      info.appendChild(client)
    }
    item.appendChild(info)
    if (m.unavailable) {
      const badge = document.createElement('span'); badge.className = 'health-badge health-bad'; badge.textContent = 'not listed'; item.appendChild(badge)
      item.title = 'Absent from the current catalog. Remove this favorite or wait for a refresh.'
    }
    // Health badge: open circuit (model down) or high failure rate
    // (model degraded) → the problem is NVIDIA, not the keys.
    if (m.health) {
      const h = m.health
      let cls = '', label = ''
      if (h.circuit_open) { cls = 'health-bad'; label = 'down' }
      else if (h.resting_s > 0) { cls = 'health-slow'; label = restLabel(h) }
      else if (h.consecutive_failures > 0) { cls = 'health-bad'; label = 'failing' }
      else if (h.median_ttft > 5 && h.requests >= 4) { cls = 'health-slow'; label = `slow ${Math.round(h.median_ttft)}s` }
      if (cls) {
        const hb = document.createElement('span')
        hb.className = `health-badge ${cls}`; hb.textContent = label
        hb.title = `${h.requests} req · ${Math.round(h.failure_rate * 100)}% fail · median ttft ${Math.round(h.median_ttft)}s: upstream NVIDIA, not your keys`
        item.appendChild(hb)
      }
    }
    // Requests meant for this model that another model answered in the last 24h.
    if (m.failovers_24h > 0) {
      const fb = document.createElement('span')
      fb.className = 'health-badge health-slow'; fb.textContent = `${m.failovers_24h} failover${m.failovers_24h === 1 ? '' : 's'} 24h`
      fb.title = 'Requests for this model answered by another model (queue, open circuit or failed rotation). See failover.jsonl.'
      item.appendChild(fb)
    }
    const acts = document.createElement('div'); acts.className = 'browser-acts'
    const test = document.createElement('button'); test.className = 'browser-test'; test.textContent = '▶'; test.title = 'Check availability only: this does not certify tools or OpenCode compatibility'
    test.disabled = Boolean(m.unavailable)
    test.onclick = e => { e.stopPropagation(); testModel(m.id, test) }
    acts.appendChild(test)
    const validate = document.createElement('button'); validate.className = 'browser-validate'; validate.textContent = 'Check tools'
    validate.title = 'Run streaming, tool-call and tool-result checks; this uses provider quota and does not benchmark coding quality'
    validate.disabled = Boolean(m.unavailable)
    validate.onclick = e => { e.stopPropagation(); validateModel(m.id, validate) }
    acts.appendChild(validate)
    const starred = presets.includes(m.id)
    const star = document.createElement('button')
    star.className = `browser-star ${starred ? 'on' : ''}`
    star.textContent = starred ? '★' : '☆'
    star.title = starred ? 'Unstar: remove from shortlist' : 'Star: add to shortlist'
    star.onclick = async e => {
      e.stopPropagation()
      const next = starred ? presets.filter(x => x !== m.id) : [...presets, m.id]
      if (await savePresets(next)) toast(`${starred ? 'Unstarred' : 'Starred'} ${shortLabel(m.id)}`, 'ok')
    }
    acts.appendChild(star)
    item.appendChild(acts)
    if (!m.unavailable) item.onclick = () => setModel(m.id)
    $('modelList').appendChild(item)
  })
}
$('modelSearch').addEventListener('input', renderModelList)

/* ── Key management: CRUD + filters ──────────── */
function copyToClipboard(t) { navigator.clipboard.writeText(t).then(() => toast('Key copied', 'ok')).catch(() => {}) }

/* Keys live server-side. The page only ever holds masked strings, so copying
   asks for the one key it needs, when the user asks for it. */
async function copyKey(i) {
  try {
    const d = await api('POST', '/api/keys/reveal', { index: i })
    if (d.ok) copyToClipboard(d.key); else toast(d.error || 'Reveal failed', 'error')
  } catch (e) { toast(`Reveal failed: ${e.message}`, 'error') }
}

async function removeKey(i) {
  try {
    const d = await api('POST', '/api/keys/remove', { index: i })
    if (!d.ok) return toast(d.error || 'Remove failed', 'error')
    keys = d.keys || []
    toast('Key removed', 'warn')
    renderKeys(await api('GET', '/api/keys/stats').catch(() => null))
  } catch (e) { toast(`Remove failed: ${e.message}`, 'error') }
}
function timeAgo(ts) { if (!ts) return ''; const s = Math.floor(Date.now() / 1000 - ts); if (s < 60) return `${s}s`; if (s < 3600) return `${Math.floor(s / 60)}m`; return `${Math.floor(s / 3600)}h` }

function keyStatus(k, i, stats) {
  const s = stats ? stats[String(i)] : null
  if (s && s.cooldown > 0) return 'cooldown'
  if (s && s.success > 0) return 'fresh'
  return 'idle'
}

function updateFilterCounts(stats) {
  if (!stats) return
  const sm = stats.key_stats || {}
  let active = 0, cooldown = 0, fresh = 0, idle = 0
  keys.forEach((k, i) => {
    const st = keyStatus(k, i, sm)
    if (st === 'cooldown') cooldown++
    else if (st === 'fresh') fresh++
    else idle++
    if (i === stats.active_index) active++
  })
  $('fAll').textContent = keys.length
  $('fActive').textContent = active
  $('fCooldown').textContent = cooldown
  $('fFresh').textContent = fresh
  $('fIdle').textContent = idle
}

function renderKeys(data) {
  _lastKeyStats = data
  const list = $('keysList')
  list.innerHTML = ''
  $('keyCount').textContent = String(keys.length)
  const ai = data ? data.active_index : -1
  const sm = data ? data.key_stats || {} : {}
  updateFilterCounts(data)
  let shown = 0
  keys.forEach((k, i) => {
    const s = sm[String(i)]
    const status = keyStatus(k, i, sm)
    if (keyFilter !== 'all' && keyFilter !== status && !(keyFilter === 'active' && i === ai)) return
    shown++
    const isCd = s && s.cooldown > 0
    const row = document.createElement('div')
    row.className = `key-row ${i === ai ? 'active' : ''}`
    const dot = document.createElement('span')
    dot.className = `key-dot key-${status}`
    row.appendChild(dot)
    const val = document.createElement('button')
    val.className = 'key-val'; val.textContent = k; val.title = 'Click to copy'
    val.setAttribute('aria-label', 'Copy key')
    val.onclick = () => copyKey(i)
    row.appendChild(val)
    const acts = document.createElement('div'); acts.className = 'key-acts'
    if (i === ai) { const b = document.createElement('span'); b.className = `key-badge ${isCd ? 'cd' : ''}`; b.textContent = isCd ? '⏳' : 'active'; acts.appendChild(b) }
    const info = document.createElement('span'); info.className = 'key-info'
    if (isCd) { info.textContent = `⏳ ${Math.ceil(s.cooldown)}s`; info.title = s.cooldown_reason || '' }
    else if (s && s.requests > 0) { info.textContent = `${s.success}✓${s.failed > 0 ? ' ' + s.failed + '✗' : ''} ${timeAgo(s.last_used)}`; info.title = s.last_error || '' }
    else { info.textContent = 'idle' }
    acts.appendChild(info)
    const cp = document.createElement('button'); cp.className = 'key-act'; cp.innerHTML = '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>'; cp.setAttribute('aria-label', 'Copy key'); cp.title = 'Copy'; cp.onclick = () => copyKey(i)
    acts.appendChild(cp)
    const del = document.createElement('button'); del.className = 'key-act danger'; del.innerHTML = '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>'; del.setAttribute('aria-label', 'Delete key'); del.title = 'Remove'; del.onclick = () => { if (confirm('Delete this key?')) removeKey(i) }
    acts.appendChild(del)
    row.appendChild(acts)
    list.appendChild(row)
  })
  const empty = $('keysEmpty')
  if (shown === 0) {
    empty.classList.remove('hidden')
    // Zero keys at all keeps the original text; the filter text only appears when keys exist.
    const filtered = keys.length > 0
    empty.querySelector('.empty-ttl').textContent = filtered ? 'No keys match this filter' : 'No keys loaded'
    empty.querySelector('.empty-desc').textContent = filtered ? 'Choose another filter above' : 'Add keys with the button above'
  } else {
    empty.classList.add('hidden')
  }
}

async function pollKeyStats() {
  try {
    const data = await api('GET', '/api/keys/stats')
    renderKeys(data)
  } catch (e) {
    const now = Date.now()
    if (now - _statsErrorToastAt >= 30000) {
      _statsErrorToastAt = now
      toast(e && e.message ? e.message : 'Request failed', 'error')
    }
  }
}


/* ── Key filter buttons ──────────────────────── */
document.querySelectorAll('.key-filter').forEach(btn => {
  btn.addEventListener('click', () => {
    keyFilter = btn.dataset.filter
    document.querySelectorAll('.key-filter').forEach(b => b.classList.toggle('active', b === btn))
    renderKeys(_lastKeyStats)
  })
})

/* ── Add key form ────────────────────────────── */
$('addKeyBtn').addEventListener('click', () => { $('keyAddForm').classList.remove('hidden'); $('newKeyInput').value = ''; $('newKeyInput').focus() })
$('cancelAddKeyBtn').addEventListener('click', () => $('keyAddForm').classList.add('hidden'))
$('confirmAddKeyBtn').addEventListener('click', async () => {
  const v = $('newKeyInput').value.trim()
  if (!v) return toast('Enter a key', 'warn')
  const btn = $('confirmAddKeyBtn')
  try {
    // The pool is server-side, so duplicate detection lives there too, and the
    // page cannot compare a cleartext key against its masked list.
    btn.disabled = true; btn.textContent = 'Checking…'
    const d = await api('POST', '/api/keys/add', { key: v, check: true })
    if (!d.ok) return toast(d.error || 'Add failed', d.refused ? 'error' : 'warn')
    keys = d.keys || []
    $('keyAddForm').classList.add('hidden')
    updateRunningState()
    toast(d.checked ? 'Key accepted by NVIDIA and saved' : 'Key saved. NVIDIA did not answer in time, so it is not checked yet', d.checked ? 'ok' : 'warn')
    renderKeys(await api('GET', '/api/keys/stats').catch(() => null))
    // The first key opens the catalog: do not wait for the next minute.
    fetchModels()
  } catch (e) { toast(e.message, 'error') }
  finally { btn.disabled = false; btn.textContent = 'Add' }
})
$('newKeyInput').addEventListener('keydown', e => { if (e.key === 'Enter') $('confirmAddKeyBtn').click() })

/* ── Log ────────────────────────────────────── */
$('clearLogBtn').addEventListener('click', () => { $('logArea').innerHTML = '<div class="log-empty">Cleared</div>'; _logEntries = 0; $('logCount').textContent = '0' })

function appendLog(level, msg, timestamp) {
  const occurred = typeof timestamp === 'number' && Number.isFinite(timestamp) ? new Date(timestamp * 1000) : null
  const knownTime = occurred && Number.isFinite(occurred.getTime())
  const t = knownTime ? occurred.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit', second: '2-digit' }) : 'unknown'
  const el = document.createElement('div')
  el.className = `log-entry ${level}`
  const time = document.createElement('span'); time.className = 'log-time'; time.textContent = t; time.title = knownTime ? occurred.toISOString() : 'Event timestamp unavailable'
  const text = document.createElement('span'); text.className = 'log-msg'; text.textContent = msg
  el.appendChild(time); el.appendChild(text)
  const e = $('logArea').querySelector('.log-empty')
  if (e) e.remove()
  $('logArea').appendChild(el)
  while ($('logArea').children.length > 500) $('logArea').removeChild($('logArea').children[0])
  $('logArea').scrollTop = $('logArea').scrollHeight
  _logEntries = $('logArea').children.length; $('logCount').textContent = _logEntries
  $('logDot').className = 'log-dot active'
  clearTimeout($('logDot')._timer)
  $('logDot')._timer = setTimeout(() => { $('logDot').className = 'log-dot' }, 2000)
}

// EventSource cannot set request headers, which is the reason the middleware
// accepts ?token= as well as the header.
new EventSource(`/api/logs/stream?token=${encodeURIComponent(controlToken)}`).onmessage = e => {
  try {
    const { msg, timestamp } = JSON.parse(e.data)
    if (typeof msg !== 'string') return
    let level = 'info'
    if (/cooldown|429|rate.limit|⏳/.test(msg)) level = 'cooldown'
    else if (/error|Error|✗|failed/.test(msg)) level = 'error'
    else if (/OK|✔|✓|revived/.test(msg)) level = 'ok'
    appendLog(level, msg, timestamp)
  } catch (_) {
    // malformed log frame: skip silently
  }
}

/* ── CLI Setup tab (opencode / Codex / Claude Code / Grok / Jcode) ──────── */
let currentCli = 'opencode'
const CLI_TABS = [
  { id: 'opencode', label: 'opencode' },
  { id: 'codex',    label: 'Codex' },
  { id: 'claude',   label: 'Claude' },
  { id: 'grok',     label: 'Grok' },
  { id: 'jcode',    label: 'Jcode' },
]

function renderCliTabs() {
  const c = $('cliTabs')
  if (!c) return
  c.innerHTML = ''
  CLI_TABS.forEach(t => {
    const b = document.createElement('button')
    b.className = `cli-tab ${t.id === currentCli ? 'active' : ''}`
    b.innerHTML = t.label
    b.onclick = () => { currentCli = t.id; renderCliTabs(); renderUsage() }
    c.appendChild(b)
  })
}

function renderUsage() {
  const m = activeModel || 'openvidia'
  const examples = {
    opencode: {
      title: 'opencode',
      steps: [
        { label: 'Auto-setup (opencode is the one CLI OpenVidia configures)', code: `openvidia setup` },
        { label: 'Manual: ~/.config/opencode/opencode.json', code: `{
  "provider": {
    "openvidia": {
      "npm": "@ai-sdk/openai-compatible",
      "options": { "apiKey": "ignored", "baseURL": "http://localhost:1919/v1" },
      "models": { "${m}": { "name": "OpenVidia", "tools": true } }
    }
  },
  "model": "openvidia/${m}",
  "compaction": { "auto": true, "prune": true, "reserved": 8000 }
}` },
        { label: 'Run', code: `opencode` },
      ],
    },
    codex: {
      title: 'Codex CLI',
      steps: [
        { label: 'Run against the proxy (nothing is written)', code: `openvidia-rs run codex` },
        { label: 'If Codex needs its own provider block: ~/.codex/config.toml', code: `model = "${m}"
model_provider = "openvidia"

[model_providers.openvidia]
name = "OpenVidia"
base_url = "http://localhost:1919/v1"
env_key = "OPENVIDIA_API_KEY"
wire_api = "responses"

[model_providers.openvidia.models.${m}]
name = "OpenVidia (NVIDIA NIM via proxy)"
context_window = 128000
supports_tool_use = true
supports_parallel_tool_use = true
cost_input_tokens = 0
cost_output_tokens = 0` },
        { label: 'Env', code: `export OPENVIDIA_API_KEY=ignored` },
        { label: 'Run', code: `codex --model ${m}` },
      ],
    },
    claude: {
      title: 'Claude Code',
      steps: [
        { label: 'Run against the proxy (nothing is written)', code: `openvidia-rs run claude` },
        { label: 'With arguments', code: `openvidia-rs run claude -p "explain this file"` },
        { label: 'Equivalent by hand: one shell, no config edits', code: `ANTHROPIC_BASE_URL=http://localhost:1919 \\
  ANTHROPIC_API_KEY=ignored \\
  claude --model ${m}` },
      ],
    },
    grok: {
      title: 'Grok (xAI)',
      steps: [
        { label: 'Run against the proxy (nothing is written)', code: `openvidia-rs run grok` },
        { label: 'If Grok needs its own provider block: ~/.grok/config.toml', code: `[models]
default = "${m}"

[model.${m}]
api_key = "ignored"
base_url = "http://localhost:1919/v1"
api_backend = "chat_completions"
context_window = 128000` },
        { label: 'Run', code: `grok -m ${m} "explain this codebase"` },
      ],
    },
    jcode: {
      title: 'Jcode',
      steps: [
        { label: 'Auto-setup (configures ~/.jcode/config.toml)', code: `openvidia setup` },
        { label: 'Manual: ~/.jcode/config.toml', code: `[provider]
default_provider = "openvidia"
default_model = "${m}"

[providers.openvidia]
type = "openai-compatible"
base_url = "http://localhost:1919/v1"
auth = "none"
default_model = "${m}"
requires_api_key = false
model_catalog = true
stream_idle_timeout_secs = 300

[[providers.openvidia.models]]
id = "${m}"
context_window = 202752` },
        { label: 'Run', code: `jcode` },
        { label: 'Switch model inside Jcode', code: `/model openvidia` },
      ],
    },
  }

  const ex = examples[currentCli]
  if (!ex) return
  const container = $('usageCode') || $('cliSetup')
  if (!container) return
  // s.code interpolates activeModel, which is server-persisted state. Building
  // this as an HTML string would make a stored model name executable markup,
  // so the whole block is assembled from nodes and text.
  container.innerHTML = ''
  const wrap = document.createElement('div'); wrap.className = 'cli-setup-content'
  const h = document.createElement('h4'); h.textContent = ex.title
  wrap.appendChild(h)
  ex.steps.forEach((s, i) => {
    const step = document.createElement('div'); step.className = 'cli-step'
    const lab = document.createElement('div'); lab.className = 'cli-step-label'
    lab.textContent = `${i + 1}. ${s.label}`
    const pre = document.createElement('pre'); pre.className = 'cli-step-code'
    const code = document.createElement('code'); code.textContent = s.code
    pre.appendChild(code)
    step.appendChild(lab); step.appendChild(pre)
    wrap.appendChild(step)
  })
  container.appendChild(wrap)
}

/* ── Model health ───────────────────────────── */
function renderHealth(list) {
  const box = $('healthList')
  if (!box) return
  box.innerHTML = ''
  const models = allModels
    .filter(m => m.health && (m.health.requests > 0 || m.health.circuit_open || m.health.resting_s > 0))
    .sort((a, b) => Number(b.health.circuit_open) - Number(a.health.circuit_open) || String(a.id).localeCompare(String(b.id)))
  $('healthCount').textContent = String(models.length)
  $('healthStatus').className = 'catalog-status'
  if (!models.length) {
    $('healthStatus').textContent = 'No model traffic yet. Health appears after a real request.'
    box.innerHTML = '<div class="browser-empty">No model traffic yet.</div>'
    return
  }
  $('healthStatus').textContent = `${models.length} model(s) with traffic.`
  for (const m of models) {
    const h = m.health
    const item = document.createElement('div'); item.className = 'browser-item'
    const info = document.createElement('div'); info.className = 'browser-info'
    const nm = document.createElement('span'); nm.className = 'browser-name'; nm.textContent = m.id
    info.appendChild(nm)
    const detail = document.createElement('span'); detail.className = 'browser-date'
    const ttft = Number.isFinite(h.median_ttft) ? ` · median TTFT ${h.median_ttft}s` : ''
    const p95 = Number.isFinite(h.p95_ttft_s) ? ` · p95 TTFT ${h.p95_ttft_s}s` : ''
    const tps = Number.isFinite(h.tokens_per_s) ? ` · ${h.tokens_per_s.toFixed(1)} tok/s` : ''
    detail.textContent = `${h.requests} req · ${h.success || 0} ok · ${Math.round((h.failure_rate || 0) * 100)}% fail${ttft}${p95}${tps}`
    detail.title = `gateway timeouts ${h.gateway_timeouts || 0}; rate limits ${h.rate_limited || 0}; too slow ${h.too_slow || 0}`
    info.appendChild(detail)
    if (h.circuit_open) {
      const badge = document.createElement('span'); badge.className = 'health-badge health-bad'; badge.textContent = 'circuit open'
      info.appendChild(badge)
    } else if (h.resting_s > 0) {
      const badge = document.createElement('span'); badge.className = 'health-badge health-slow'; badge.textContent = restLabel(h)
      badge.title = 'It was missing or silent. Other models go first until the rest is over, then it is tried again.'
      info.appendChild(badge)
    } else if (h.consecutive_failures > 0) {
      const badge = document.createElement('span'); badge.className = 'health-badge health-bad'; badge.textContent = 'failing'
      info.appendChild(badge)
    }
    item.appendChild(info)
    box.appendChild(item)
  }
}

function restLabel(health) {
  return `resting ${Math.max(1, Math.ceil(health.resting_s / 60))} min`
}

async function pollHealth() {
  try {
    const [rows, traffic] = await Promise.all([
      api('GET', '/api/model-health'),
      api('GET', '/ops/traffic').catch(() => null)
    ])
    const map = rows && typeof rows === 'object' ? rows : {}
    const measured = new Map(((traffic && traffic.models) || []).map(r => [r.model, r]))
    allModels = allModels.map(m => {
      const t = measured.get(m.id)
      const h = map[m.id] || m.health || null
      if (!t) return { ...m, health: h }
      // Pool counters reset on restart; the traffic store keeps the last samples,
      // with p95 TTFT and tokens/s that the pool does not track.
      const merged = {
        ...(h || {}),
        requests: Math.max((h && h.requests) || 0, t.samples || 0),
        samples: t.samples,
        reliability: t.reliability,
        p95_ttft_s: t.ttft_p95_s,
        total_p50_s: t.total_p50_s,
        tokens_per_s: t.tokens_per_s
      }
      return { ...m, health: merged }
    })
    renderHealth(rows)
  } catch (e) {
    const st = $('healthStatus')
    if (st) { st.className = 'catalog-status warn'; st.textContent = `Health unavailable: ${e.message}` }
  }
}

/* ── Providers ─────────────────────────────── */
function renderProviders(data) {
  const list = Array.isArray(data?.providers) ? data.providers : []
  providers = list
  const count = $('providerCount'); if (count) count.textContent = String(list.length)
  const status = $('providerStatus')
  if (status) {
    const live = list.filter(p => (p.live_keys || 0) > 0).length
    const errors = list.filter(p => p.catalog && p.catalog.error).length
    status.className = `catalog-status${errors || live === 0 ? ' warn' : ''}`
    status.textContent = `${live}/${list.length} providers with live keys · ${data?.total_keys ?? list.reduce((n, p) => n + (p.keys || 0), 0)} keys total${errors ? ` · ${errors} catalog error(s)` : ''}`
  }
  const sel = $('providerSelect')
  if (sel) {
    const current = sel.value
    sel.innerHTML = ''
    for (const p of list) {
      if (p.id === 'nim') continue
      const opt = document.createElement('option')
      opt.value = p.id
      opt.textContent = `${p.label || p.id} (${p.prefix || p.id})`
      sel.appendChild(opt)
    }
    if (current && list.some(p => p.id === current)) sel.value = current
  }
  const box = $('providerList'); if (!box) return
  box.innerHTML = ''
  if (!list.length) {
    const empty = document.createElement('div'); empty.className = 'browser-empty'
    empty.textContent = 'No provider state yet.'
    box.appendChild(empty)
    return
  }
  for (const p of list) {
    const item = document.createElement('div'); item.className = 'browser-item provider-row'
    const info = document.createElement('div'); info.className = 'browser-info'
    const name = document.createElement('span'); name.className = 'browser-name'
    name.textContent = `${p.label || p.id} · ${p.prefix || ''}`
    info.appendChild(name)
    const detail = document.createElement('span'); detail.className = 'browser-date'
    const models = p.catalog && Number.isFinite(p.catalog.models) ? p.catalog.models : 0
    const healthy = p.healthy_endpoints ?? (Array.isArray(p.endpoints) ? p.endpoints.filter(e => e.healthy).length : 0)
    const totalEndpoints = Array.isArray(p.endpoints) ? p.endpoints.length : 0
    detail.textContent = `${p.live_keys ?? 0}/${p.keys ?? 0} keys live · catalog ${models} models · ${healthy}/${totalEndpoints} endpoints healthy`
    info.appendChild(detail)
    if (p.catalog && p.catalog.error) {
      const err = document.createElement('span'); err.className = 'health-badge health-bad'; err.textContent = 'catalog error'
      err.title = String(p.catalog.error)
      info.appendChild(err)
    }
    const keysBox = document.createElement('div'); keysBox.className = 'provider-keys'
    const maskedKeys = Array.isArray(p.keys_masked) ? p.keys_masked : []
    maskedKeys.forEach((masked, i) => {
      const row = document.createElement('span'); row.className = 'provider-key'
      const label = document.createElement('span'); label.textContent = String(masked)
      row.appendChild(label)
      if (p.id !== 'nim') {
        const rm = document.createElement('button'); rm.type = 'button'; rm.textContent = '×'
        rm.title = `Remove key ${i + 1} from ${p.label || p.id}`
        rm.setAttribute('aria-label', `Remove key ${i + 1} from ${p.label || p.id}`)
        rm.onclick = () => removeProviderKey(p.id, i)
        row.appendChild(rm)
      }
      keysBox.appendChild(row)
    })
    if (p.id !== 'nim' && maskedKeys.length === 0) {
      const none = document.createElement('span'); none.className = 'browser-date'; none.textContent = 'no keys yet'
      keysBox.appendChild(none)
    }
    info.appendChild(keysBox)
    item.appendChild(info)
    box.appendChild(item)
  }
}

async function pollProviders() {
  try {
    const data = await api('GET', '/api/providers')
    renderProviders(data)
    renderProviderFilters()
    if (catalogLoaded) renderModelList()
  } catch (e) {
    const st = $('providerStatus')
    if (st) { st.className = 'catalog-status warn'; st.textContent = `Providers unavailable: ${e.message}` }
  }
}

async function addProviderKey() {
  const sel = $('providerSelect')
  const input = $('newProviderKeyInput')
  const provider = (sel && sel.value) || 'openrouter'
  const key = String((input && input.value) || '').trim()
  if (!key) { toast('Provider key required', 'warn'); return }
  try {
    const r = await api('POST', '/api/provider-keys/add', { provider, key, check: true })
    input.value = ''
    toast(r.checked ? `Key accepted by ${providerLabel(provider)} and saved` : `Key saved for ${providerLabel(provider)}, not checked yet`, r.checked ? 'ok' : 'warn')
    if (r && r.provider) providers = providers.map(p => p.id === r.provider ? { ...p, keys_masked: r.keys || p.keys_masked } : p)
    await pollProviders()
  } catch (e) { toast(`Could not add provider key: ${e.message}`, 'error') }
}

async function removeProviderKey(provider, index) {
  try {
    await api('POST', '/api/provider-keys/remove', { provider, index })
    toast(`Key removed from ${providerLabel(provider)}`, 'warn')
    await pollProviders()
  } catch (e) { toast(`Could not remove provider key: ${e.message}`, 'error') }
}

const _addProviderKeyBtn = $('addProviderKeyBtn')
if (_addProviderKeyBtn) _addProviderKeyBtn.addEventListener('click', addProviderKey)

/* ── Daily bench ───────────────────────────── */
function benchWhen(epochSeconds) {
  if (!Number.isFinite(epochSeconds)) return ''
  return new Date(epochSeconds * 1000).toLocaleString([], { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit' })
}

function benchDate(value) {
  const t = Date.parse(value)
  if (!Number.isFinite(t)) return value || ''
  return new Date(t).toLocaleDateString([], { day: '2-digit', month: 'short' })
}

function renderBench(data) {
  const box = $('benchList')
  if (!box) return
  box.innerHTML = ''
  const bench = (data && data.bench) || {}
  const ranking = (data && data.ranking) || {}
  const models = Array.isArray(data && data.models) ? data.models : []
  $('benchCount').textContent = String(models.length)
  const status = $('benchStatus')
  const parts = []
  if (Number.isFinite(bench.updated_epoch_s)) parts.push(`Bench ${benchWhen(bench.updated_epoch_s)}${bench.fresh === false ? ' (stale)' : ''}`)
  else parts.push('Bench not run yet')
  if (Number.isFinite(ranking.updated_epoch_s)) parts.push(`ranking ${benchWhen(ranking.updated_epoch_s)}`)
  const errors = [bench.error, ranking.error].filter(Boolean)
  status.className = 'catalog-status' + (errors.length || bench.fresh === false ? ' warn' : '')
  status.textContent = parts.join(' · ') + (errors.length ? ` · ${errors.join('; ')}` : '')
  if (!models.length) {
    box.innerHTML = '<div class="browser-empty">No daily bench yet. The nightly job runs the Team bench on the models OpenVidia serves.</div>'
    return
  }
  for (const row of models) {
    const item = document.createElement('div'); item.className = 'browser-item'
    const info = document.createElement('div'); info.className = 'browser-info'
    const name = document.createElement('span'); name.className = 'browser-name'; name.textContent = row.model
    info.appendChild(name)
    const detail = document.createElement('span'); detail.className = 'browser-date'
    const quality = Number.isFinite(row.quality) ? `quality ${row.quality.toFixed(2)}` : 'quality not measured'
    const seconds = Number.isFinite(row.seconds) ? ` · ${row.seconds}s` : ''
    const when = row.quality_when ? ` · ${benchDate(row.quality_when)}` : ''
    detail.textContent = `${quality}${seconds}${when}`
    info.appendChild(detail)
    if (row.quality_source) {
      const badge = document.createElement('span'); badge.className = 'health-badge'; badge.textContent = row.quality_source
      info.appendChild(badge)
    }
    const measured = Date.parse(row.quality_when)
    if (Number.isFinite(measured) && Date.now() - measured > 24 * 3600 * 1000) {
      const badge = document.createElement('span'); badge.className = 'health-badge health-bad'; badge.textContent = 'stale'
      info.appendChild(badge)
    }
    item.appendChild(info)
    box.appendChild(item)
  }
}

async function pollBench() {
  try {
    renderBench(await api('GET', '/ops/bench'))
  } catch (e) {
    const st = $('benchStatus')
    if (st) { st.className = 'catalog-status warn'; st.textContent = `Bench unavailable: ${e.message}` }
  }
}

/* ── Init ───────────────────────────────────── */
;(async () => {
  try {
    const d = await api('GET', '/api/keys'); keys = d.keys || []
    // Draw the key list immediately, before the catalog finishes: keys must be
    // visible even when /v1/models is slow or timed out (defect D10).
    renderKeys(await api('GET', '/api/keys/stats').catch(() => null))
    if (keys.length) toast(`${keys.length} ${keys.length === 1 ? 'key' : 'keys'} loaded`, 'ok')
    await loadModel()
    await loadPresets()
    await loadCloudScope()
    await fetchModels()
    // Enrich the key list with stats once they arrive; do not change what the
    // list shows once the catalog is loaded.
    renderKeys(await api('GET', '/api/keys/stats').catch(() => null))
    if (keys.length) toast(`${keys.length} ${keys.length === 1 ? 'key' : 'keys'} loaded`, 'ok')
  } catch (e) { toast(e && e.message ? e.message : 'Request failed', 'error') }
  await updateRunningState()
  renderCliTabs()
  renderUsage()
  await pollHealth()
  await pollBench()
  await pollProviders()
  setInterval(pollKeyStats, 2000)
  setInterval(pollHealth, 5000)
  setInterval(pollBench, 60000)
  setInterval(pollProviders, 5000)
})()

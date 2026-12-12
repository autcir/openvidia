// Browser check of the OpenVidia dashboard: family logos, Antigravity scope
// toggle, persistence, phone width, console and network cleanliness.
// Run with: node check.cjs   (the proxy must run on 127.0.0.1:1919)
const { spawn } = require('node:child_process')
const { writeFileSync } = require('node:fs')
const { join } = require('node:path')

const CDP_PORT = 9412
const BASE = 'http://127.0.0.1:1919'
const OUT = __dirname
const sleep2 = (ms) => new Promise((r) => setTimeout(r, ms))

function startChromium(port) {
  return spawn('chromium', [
    '--headless=new',
    `--remote-debugging-port=${port}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--no-sandbox',
    '--mute-audio',
    '--disable-gpu',
    '--window-size=1440,900',
    'about:blank',
  ])
}

async function connectCdp(port) {
  for (let i = 0; i < 40; i += 1) {
    try {
      const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()
      const page = targets.find((t) => t.type === 'page')
      if (page) return page.webSocketDebuggerUrl
    } catch { /* booting */ }
    await sleep2(250)
  }
  throw new Error('chromium did not expose a debug target')
}

async function openCdp(url) {
  const ws = new WebSocket(url)
  await new Promise((res, rej) => {
    ws.addEventListener('open', res, { once: true })
    ws.addEventListener('error', () => rej(new Error('cdp socket failed')), { once: true })
  })
  let nextId = 0
  const pending = new Map()
  const events = []
  ws.addEventListener('message', (event) => {
    const m = JSON.parse(event.data)
    if (m.id !== undefined && pending.has(m.id)) {
      const { resolve, reject } = pending.get(m.id)
      pending.delete(m.id)
      if (m.error) reject(new Error(JSON.stringify(m.error)))
      else resolve(m.result)
    } else if (m.method) events.push(m)
  })
  function send(method, params) {
    nextId += 1
    const id = nextId
    ws.send(JSON.stringify({ id, method, params: params ?? {} }))
    return new Promise((resolve, reject) => pending.set(id, { resolve, reject }))
  }
  async function evaluate(expression) {
    const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
    if (r.exceptionDetails) throw new Error('page error: ' + (r.exceptionDetails.exception?.description ?? 'unknown'))
    return r.result.value
  }
  return { send, evaluate, events, close: () => ws.close() }
}

async function goto(session, url) {
  await session.send('Page.navigate', { url })
  for (let i = 0; i < 80; i += 1) {
    const ready = await session.evaluate('document.readyState')
    if (ready === 'complete') return
    await sleep2(125)
  }
  throw new Error('page never reached complete')
}

async function setViewport(session, width, height) {
  await session.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: width < 500 })
}

async function shot(session, name) {
  const { data } = await session.send('Page.captureScreenshot', { format: 'png' })
  writeFileSync(join(OUT, name), Buffer.from(data, 'base64'))
}

async function waitFor(fn, label, tries = 60) {
  for (let i = 0; i < tries; i += 1) {
    let value = null
    try { value = await fn() } catch { value = null }
    if (value) return value
    await sleep2(250)
  }
  throw new Error('timeout waiting for ' + label)
}

async function main() {
  const chromium = startChromium(CDP_PORT)
  const problems = []
  try {
    const session = await openCdp(await connectCdp(CDP_PORT))
    await session.send('Page.enable')
    await session.send('Runtime.enable')
    await session.send('Network.enable')

    await setViewport(session, 1440, 900)
    // The dashboard is a control plane: the headless browser needs the token in
    // the URL, which the local app hands to the dashboard on loopback.
    const token = require('node:fs').readFileSync(require('node:os').homedir() + '/.config/openvidia/control_token', 'utf-8').trim()
    await goto(session, BASE + '/?token=' + encodeURIComponent(token))

    // The picker fills itself from /v1/models: wait for rows, not just the shell.
    // The picker opens on Tested tools, which is empty with no fresh tool checks:
    // a real user opens All or Recent to browse the catalog.
    await session.evaluate(`(function () {
      const buttons = [...document.querySelectorAll('#modelFilters button, #modelFilters [role="tab"], #modelFilters label')]
      const all = buttons.find((b) => b.textContent.trim().toLowerCase() === 'all')
      if (all) all.click()
      return !!all
    })()`)

    const rows = await waitFor(async () => {
      const n = await session.evaluate(`document.querySelectorAll('#modelList li, #modelList > *').length`)
      return n >= 5 ? n : null
    }, 'model rows')
    await sleep2(1500)

    const logoStats = await session.evaluate(`(function () {
      const imgs = [...document.querySelectorAll('.model-logo img')]
      const marks = [...document.querySelectorAll('.model-mark')]
      return {
        imgCount: imgs.length,
        loaded: imgs.filter((i) => i.complete && i.naturalWidth > 0).length,
        broken: imgs.filter((i) => i.complete && i.naturalWidth === 0).length,
        srcs: imgs.slice(0, 5).map((i) => i.getAttribute('src')),
        markCount: marks.length
      }
    })()`)
    if (logoStats.broken > 0) problems.push(`D2 ${logoStats.broken} logo images broken`)
    if (logoStats.imgCount === 0) problems.push('D1 no .model-logo img on desktop')
    if (logoStats.loaded === 0) problems.push('D3 no logo finished loading')
    // Lazy logos fetch only while visible: scroll the whole list, then recount.
    await session.evaluate(`(function () {
      const el = document.querySelector('#modelList')
      if (el) el.scrollTop = el.scrollHeight
      window.scrollTo(0, document.body.scrollHeight)
      return true
    })()`)
    await sleep2(2500)
    const afterScroll = await session.evaluate(`(function () {
      const imgs = [...document.querySelectorAll('.model-logo img')]
      return { loaded: imgs.filter((i) => i.complete && i.naturalWidth > 0).length, total: imgs.length, broken: imgs.filter((i) => i.complete && i.naturalWidth === 0).length }
    })()`)
    if (afterScroll.broken > 0) problems.push(`D7 ${afterScroll.broken} logos broken after scroll`)
    if (afterScroll.loaded < afterScroll.total) problems.push(`D8 ${afterScroll.total - afterScroll.loaded} logos still unloaded`)

    // Scope toggle: on, reload, still on; then off and leave it off.
    const toggle = await session.evaluate(`!!document.querySelector('#cloudScopeToggle')`)
    if (!toggle) problems.push('D4 #cloudScopeToggle missing')
    const setScope = (v) => session.evaluate(`(function () {
      const el = document.querySelector('#cloudScopeToggle')
      el.checked = ${v}
      el.dispatchEvent(new Event('change', { bubbles: true }))
      return el.checked
    })()`)
    await setScope(true)
    await sleep2(900)
    await goto(session, BASE + '/?token=' + encodeURIComponent(token))
    await sleep2(1500)
    const afterReloadOn = await session.evaluate(`document.querySelector('#cloudScopeToggle') && document.querySelector('#cloudScopeToggle').checked`)
    if (afterReloadOn !== true) problems.push('D5 scope true did not persist across reload')
    await setScope(false)
    await sleep2(900)
    await shot(session, 'desktop-logos.png')

    await setViewport(session, 390, 844)
    await sleep2(900)
    const overflow = await session.evaluate(`document.documentElement.scrollWidth - window.innerWidth`)
    if (overflow > 0) problems.push(`D6 phone horizontal overflow ${overflow}px`)
    await shot(session, 'mobile-logos.png')

    const consoleErrors = session.events.filter((e) => e.method === 'Runtime.exceptionThrown').length
    const bad = []
    for (const e of session.events) {
      if (e.method === 'Runtime.consoleAPICalled' && e.params.type === 'error') {
        const first = e.params.args && e.params.args[0]
        bad.push('console:' + (first && first.value !== undefined ? first.value : first && first.description))
      }
      if (e.method === 'Network.responseReceived') {
        const r = e.params.response
        if (r && r.status >= 400 && !/fonts|gstatic|favicon/.test(r.url)) bad.push(`net ${r.status} ${r.url}`)
      }
    }
    const report = { rows, logoStats, afterScroll, afterReloadOn, overflow, consoleErrors, networkProblems: bad.slice(0, 20) }
    writeFileSync(join(OUT, 'report.json'), JSON.stringify(report, null, 1))
    console.log(JSON.stringify(report, null, 1))
    if (problems.length) console.log('PROBLEMS: ' + problems.join(' | '))
    else console.log('PROBLEMS: none')
    await session.send('Page.navigate', { url: 'about:blank' })
    session.close()
  } finally {
    chromium.kill()
  }
}

main().catch((e) => { console.error('ERR ' + e.message); process.exit(1) })
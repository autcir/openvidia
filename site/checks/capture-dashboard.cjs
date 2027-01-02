// Captures the real local dashboard for the site screenshots. The control
// token is read from the config directory and never printed; the keys
// panel is never captured because it renders full key material.
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { spawn } = require('node:child_process')

const OUT_DIR = path.join(__dirname, '..', 'public', 'shots')
// A separate instance keeps real keys and traffic out of the pictures:
// XDG_CONFIG_HOME and OPENVIDIA_PORT select it, as they do for the program.
const CONFIG_HOME = process.env.XDG_CONFIG_HOME || path.join(os.homedir(), '.config')
const TOKEN_FILE = path.join(CONFIG_HOME, 'openvidia', 'control_token')
const BASE = `http://127.0.0.1:${process.env.OPENVIDIA_PORT || 1919}`
const QUALITY = 82

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

async function main() {
  const token = fs.readFileSync(TOKEN_FILE, 'utf8').trim()
  if (!token) throw new Error('empty control token')

  fs.mkdirSync(OUT_DIR, { recursive: true })

  const chromium = spawn('chromium', [
    '--headless=new',
    '--remote-debugging-port=9322',
    '--no-first-run',
    '--no-default-browser-check',
    '--no-sandbox',
    '--mute-audio',
    '--disable-gpu',
    '--window-size=1280,860',
    'about:blank',
  ], { stdio: ['ignore', 'ignore', 'ignore'] })

  try {
    let wsUrl = null
    for (let i = 0; i < 40 && !wsUrl; i++) {
      try {
        const targets = await (await fetch('http://127.0.0.1:9322/json/list')).json()
        const page = targets.find((t) => t.type === 'page')
        if (page) wsUrl = page.webSocketDebuggerUrl
      } catch {}
      if (!wsUrl) await sleep(250)
    }
    if (!wsUrl) throw new Error('chromium did not expose a debug target')

    const ws = new WebSocket(wsUrl)
    await new Promise((res, rej) => { ws.addEventListener('open', res, { once: true }); ws.addEventListener('error', () => rej(new Error('cdp failed')), { once: true }) })

    let nextId = 0
    const pending = new Map()
    ws.addEventListener('message', (event) => {
      const message = JSON.parse(event.data)
      if (message.id === undefined || !pending.has(message.id)) return
      const { resolve, reject } = pending.get(message.id)
      pending.delete(message.id)
      if (message.error) reject(new Error(JSON.stringify(message.error)))
      else resolve(message.result)
    })
    const send = (method, params) => new Promise((resolve, reject) => {
      nextId += 1
      pending.set(nextId, { resolve, reject })
      ws.send(JSON.stringify({ id: nextId, method, params: params ?? {} }))
    })
    const evalJs = async (expression) => {
      const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? 'page error')
      return r.result.value
    }

    await send('Page.enable')
    await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 860, deviceScaleFactor: 2, mobile: false })
    await send('Page.navigate', { url: `${BASE}/?token=${encodeURIComponent(token)}` })
    await sleep(1500)

    // wait until the status panel and the model list have real data
    for (let i = 0; i < 40; i++) {
      const ready = await evalJs(`(() => {
        const t = document.body.innerText || ''
        const rows = document.querySelectorAll('#modelList .browser-item').length
        return /teamswarm/i.test(t) && rows > 0
      })()`)
      if (ready) break
      await sleep(500)
    }
    await sleep(1200)

    // The key panel renders full key material when open. Close it before
    // any capture, and show the recent models instead of the empty
    // "tested tools" view.
    await evalJs(`(() => {
      const keys = document.querySelector('.cell-keys')
      if (keys && keys.classList.contains('open')) {
        const head = keys.querySelector('.bento-hd')
        if (head) head.click()
      }
      const recent = [...document.querySelectorAll('#modelFilters .browser-filter')]
        .find((button) => button.textContent.trim() === 'Recent')
      if (recent) recent.click()
      return true
    })()`)
    for (let i = 0; i < 30; i++) {
      const rows = await evalJs(`document.querySelectorAll('#modelList .browser-item').length`)
      if (rows > 3) break
      await sleep(300)
    }
    // A notice covers the header while it shows.
    for (let i = 0; i < 40; i++) {
      if (await evalJs(`!document.querySelector('#toast-container .toast')`)) break
      await sleep(300)
    }
    await sleep(800)

    const capture = async (name, clip) => {
      const data = await send('Page.captureScreenshot', {
        format: 'webp',
        quality: QUALITY,
        clip,
      })
      const file = path.join(OUT_DIR, name + '.webp')
      fs.writeFileSync(file, Buffer.from(data.data, 'base64'))
      const bytes = fs.statSync(file).size
      console.log('OK ' + name + ' ' + Math.round(clip.width) + 'x' + Math.round(clip.height) + ' ' + Math.round(bytes / 1024) + 'KB')
    }

    // 1. the dashboard as it opens: status, stats and the model column
    await evalJs(`window.scrollTo(0, 0)`)
    await sleep(400)
    await capture('dashboard-top', { x: 0, y: 0, width: 1280, height: 860, scale: 1 })

    // 2. the model column on its own, kept clear of the key panel
    const rect = await evalJs(`(() => {
      const cell = document.querySelector('.cell-models')
      if (!cell) return null
      const head = cell.querySelector('.bento-hd')
      if (head && !cell.classList.contains('open')) head.click()
      return true
    })()`)
    if (!rect) throw new Error('models cell not found')
    await sleep(800)
    const box = await evalJs(`(() => {
      const cell = document.querySelector('.cell-models')
      cell.scrollIntoView({ block: 'start' })
      const r = cell.getBoundingClientRect()
      return { x: Math.max(0, r.x), top: r.top + window.scrollY, width: Math.min(r.width, 1280), height: r.height }
    })()`)
    await sleep(600)
    const top = Math.max(0, Math.round(box.top))
    await capture('dashboard-models', {
      x: Math.round(box.x),
      y: top,
      width: Math.round(box.width),
      height: Math.round(Math.min(box.height, 900)),
      scale: 1,
    })
  } finally {
    chromium.kill()
  }
}

main().catch((err) => { console.error(err.message); process.exit(1) })

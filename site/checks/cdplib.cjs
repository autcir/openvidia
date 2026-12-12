// Shared helpers: static server + headless chromium over CDP.
const fs = require("node:fs")
const path = require("node:path")
const http = require("node:http")
const { spawn } = require("node:child_process")

const OUT = process.env.SITE_CHECK_ROOT || path.join(__dirname, "..", "out")
const PORT = Number(process.env.SITE_CHECK_PORT || 4317)
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

// A tiny static server that answers once and closes: python's http.server
// wedges on a kept-alive idle socket, and the harness waits on it forever.
const MIME = {
  '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript',
  '.json': 'application/json', '.webp': 'image/webp', '.png': 'image/png',
  '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.ico': 'image/x-icon',
  '.txt': 'text/plain', '.map': 'application/json',
}
const send = (res, status, file) => {
  res.writeHead(status, {
    'Content-Type': MIME[path.extname(file) || '.html'] || 'application/octet-stream',
    'Content-Length': fs.statSync(file).size,
    'Connection': 'close',
    'Cache-Control': 'no-store',
  })
  fs.createReadStream(file).pipe(res)
}
function startServer() {
  const server = http.createServer((req, res) => {
    const url = decodeURIComponent(req.url.split("?")[0])
    let file = path.join(OUT, url)
    try {
      if (fs.existsSync(file) && fs.statSync(file).isDirectory()) file = path.join(file, 'index.html')
      if (!file.startsWith(OUT) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {
        res.writeHead(404, { 'Content-Type': 'text/plain', 'Connection': 'close' })
        res.end('not found')
        return
      }
      send(res, 200, file)
    } catch {
      res.writeHead(500, { 'Content-Type': 'text/plain', 'Connection': 'close' })
      res.end('error')
    }
  })
  server.listen(PORT, '127.0.0.1')
  return server
}

function startChromium(port, extraArgs) {
  const child = spawn('chromium', [
    '--headless=new',
    `--remote-debugging-port=${port}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--no-sandbox',
    '--mute-audio',
    '--disable-gpu',
    '--window-size=1280,900',
    ...extraArgs,
    'about:blank',
  ], {})
  child.stdout.on('data', () => {})
  child.stderr.on('data', () => {})
  return child
}

async function waitForServer() {
  for (let attempt = 0; attempt < 40; attempt += 1) {
    try {
      const response = await fetch('http://127.0.0.1:' + PORT + '/', { method: 'HEAD' })
      if (response.status === 200) return
    } catch {
      // still booting
    }
    await sleep(250)
  }
  throw new Error('static server never answered')
}

async function connectCdp(port) {
  for (let attempt = 0; attempt < 40; attempt += 1) {
    try {
      const response = await fetch(`http://127.0.0.1:${port}/json/list`)
      const targets = await response.json()
      const page = targets.find((target) => target.type === 'page')
      if (page) return page.webSocketDebuggerUrl
    } catch {
      // chromium is still starting
    }
    await sleep(250)
  }
  throw new Error('chromium did not expose a debug target')
}

async function openCdp(webSocketDebuggerUrl) {
  const ws = new WebSocket(webSocketDebuggerUrl)
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true })
    ws.addEventListener('error', () => reject(new Error('cdp socket failed')), { once: true })
  })

  let nextId = 0
  const pending = new Map()
  const events = []
  const debugCdp = !!process.env.CDP_DEBUG
  const traceCdp = (line) => { if (debugCdp) process.stderr.write(line + '\n') }

  ws.addEventListener('message', (event) => {
    const message = JSON.parse(event.data)
    if (message.id !== undefined && pending.has(message.id)) {
      const { resolve, reject, method } = pending.get(message.id)
      pending.delete(message.id)
      traceCdp('<- ' + message.id + ' ' + method + (message.error ? ' ERR' : ''))
      if (message.error) reject(new Error(JSON.stringify(message.error)))
      else resolve(message.result)
    } else if (message.method) {
      events.push(message)
    }
  })

  function send(method, params) {
    nextId += 1
    const id = nextId
    const shown = (params && typeof params.expression === 'string')
      ? params.expression.replace(/\s+/g, ' ').slice(0, 90)
      : ''
    traceCdp('-> ' + id + ' ' + method + (shown ? ' ' + shown : ''))
    ws.send(JSON.stringify({ id, method, params: params ?? {} }))
    const request = new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject, method })
    })
    // A lost CDP reply must fail the check, not hang the harness forever.
    return Promise.race([
      request,
      sleep(60000).then(() => { pending.delete(id); throw new Error('cdp call timed out: ' + method) }),
    ])
  }

  async function evaluate(expression) {
    const result = await send('Runtime.evaluate', {
      expression,
      returnByValue: true,
      awaitPromise: true,
    })
    if (result.exceptionDetails) {
      throw new Error(`page error: ${result.exceptionDetails.exception?.description ?? 'unknown'}`)
    }
    return result.result.value
  }

  return { send, evaluate, events, close: () => ws.close() }
}

async function launch(chromiumArgs, port) {
  const server = startServer()
  const chromium = startChromium(port, chromiumArgs)
  try {
    await waitForServer()
    const session = await openCdp(await connectCdp(port))
    await session.send('Page.enable')
    await session.send('Runtime.enable')
    return { session, server, chromium }
  } catch (error) {
    chromium.kill()
    server.closeAllConnections?.()
    server.close()
    throw error
  }
}

async function goto(session, url) {
  await session.send('Page.navigate', { url })
  for (let attempt = 0; attempt < 80; attempt += 1) {
    const ready = await session.evaluate('document.readyState')
    if (ready === 'complete') return
    await sleep(125)
  }
  throw new Error('page never reached complete')
}

async function setViewport(session, width, height) {
  await session.send('Emulation.setDeviceMetricsOverride', {
    width,
    height,
    deviceScaleFactor: 1,
    mobile: width < 500,
  })
}

async function evaluate(session, expression) {
  return session.evaluate(expression)
}

async function scrollTo(session, x, y) {
  await session.evaluate(`window.scrollTo(${x}, ${y}); 'ok'`)
}

module.exports = { launch, goto, sleep, evaluate, setViewport, scrollTo }
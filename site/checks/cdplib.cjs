// Shared helpers: static server + headless chromium over CDP.
const path = require("node:path")
const { spawn } = require("node:child_process")

const OUT = process.env.SITE_CHECK_ROOT || path.join(__dirname, "..", "out")
const PORT = Number(process.env.SITE_CHECK_PORT || 4317)
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

function startServer() {
  const child = spawn('/usr/bin/python3', ['-m', 'http.server', '--bind', '127.0.0.1', String(PORT)], { cwd: OUT })
  child.stdout.on('data', () => {})
  child.stderr.on('data', () => {})
  return child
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

  ws.addEventListener('message', (event) => {
    const message = JSON.parse(event.data)
    if (message.id !== undefined && pending.has(message.id)) {
      const { resolve, reject } = pending.get(message.id)
      pending.delete(message.id)
      if (message.error) reject(new Error(JSON.stringify(message.error)))
      else resolve(message.result)
    } else if (message.method) {
      events.push(message)
    }
  })

  function send(method, params) {
    nextId += 1
    const id = nextId
    ws.send(JSON.stringify({ id, method, params: params ?? {} }))
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject })
    })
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
    server.kill()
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
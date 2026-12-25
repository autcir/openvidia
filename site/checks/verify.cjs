const { launch, goto, evaluate, sleep, setViewport, scrollTo } = require('./cdplib.cjs')

const URL = process.env.URL || 'http://127.0.0.1:4317/'
const PORT = Number(process.env.PORT || 9240)

/*
  Everything a reader would notice, measured on the live page: the blocks
  stay inside their column, the numbers line up with the index, the code
  wells hold their own scroll, the diagrams keep their text, the header
  buttons and links are big enough for a finger, both schemes paint and
  the theme choice survives a reload.
*/
const DIAG = `(() => {
  const html = document.documentElement
  const blocks = [...document.querySelectorAll(
    '.stop-in, .words, .picks, .picks button, .band, .band-head, .wrap, .facts, .split, .well, .flow, .flow-node, .rows, .rows li, .callout, .docs-grid, .docs-body, .sect, .list li, .foot-in, .foot-links, .family, .family li, .cta-row, .endpoint-row'
  )]
  const loose = blocks
    .filter((el) => el.scrollWidth > el.clientWidth + 1)
    .map((el) => (el.className || el.tagName) + ' ' + el.scrollWidth + '/' + el.clientWidth)
  const heads = [...document.querySelectorAll('h1, h2, h3')].map((el) => ({
    tag: el.tagName,
    clipped: el.scrollWidth > el.clientWidth + 1,
    size: Math.round(parseFloat(getComputedStyle(el).fontSize)),
  }))
  const nums = [...document.querySelectorAll('section.sect h2.h > .num')].map((el) => ({
    text: el.textContent.trim(),
    exact: /^[0-9]{2}$/.test(el.textContent.trim()),
    visible: el.getBoundingClientRect().height > 6,
    tight: el.scrollWidth <= el.clientWidth + 1,
  }))
  const wells = [...document.querySelectorAll('.well')].map((well) => ({
    head: !!well.querySelector('.well-head'),
    pres: well.querySelectorAll('pre').length,
    copy: well.querySelectorAll('.well-head .copy').length,
    fits: well.scrollWidth <= well.clientWidth + 1,
    preScrolls: (() => { const p = well.querySelector('pre'); return p ? p.scrollWidth >= p.clientWidth : false })(),
    inside: well.getBoundingClientRect().right <= well.closest('.band, .sect')?.getBoundingClientRect().right + 1,
  }))
  const rail = [...document.querySelectorAll('aside.rail nav a')].map((el) => ({
    href: el.getAttribute('href'),
    num: el.querySelector('.rail-num')?.textContent.trim() || '',
    label: el.textContent.replace(/\\s+/g, ' ').trim(),
    hidden: !!el.closest('[hidden]'),
  }))
  const flowNodes = [...document.querySelectorAll('.flow-node')].map((el) => ({
    text: el.textContent.replace(/\\s+/g, ' ').trim().slice(0, 40),
    clipped: el.scrollWidth > el.clientWidth + 1,
    visible: el.getBoundingClientRect().height > 40,
  }))
  const flowLinks = [...document.querySelectorAll('.flow-link')].map((el) => el.getBoundingClientRect().height > 8)
  const shots = [...document.querySelectorAll('.shot img')].map((el) => ({
    src: el.getAttribute('src'),
    loaded: el.complete && el.naturalWidth > 0,
    alt: (el.getAttribute('alt') || '').length > 20,
  }))
  const families = new Set()
  for (const el of document.querySelectorAll('body *')) {
    if (!el.firstChild) continue
    const text = el.textContent || ''
    if (text.trim().length < 2) continue
    if (el.closest('[hidden]')) continue
    families.add(getComputedStyle(el).fontFamily.split(',')[0].replace(/"/g, ''))
  }
  const sized = {
    body: parseFloat(getComputedStyle(document.body).fontSize),
    h1: parseFloat(getComputedStyle(document.querySelector('.stage h1')).fontSize),
    band: parseFloat(getComputedStyle(document.querySelector('.h2')).fontSize),
    lead: parseFloat(getComputedStyle(document.querySelector('.band-lead')).fontSize),
    note: parseFloat(getComputedStyle(document.querySelector('.note')).fontSize),
    pre: parseFloat(getComputedStyle(document.querySelector('.well pre')).fontSize),
    fact: parseFloat(getComputedStyle(document.querySelector('.facts dd')).fontSize),
  }
  const preFamily = getComputedStyle(document.querySelector('.well pre')).fontFamily
  const h1Family = getComputedStyle(document.querySelector('.stage h1')).fontFamily
  const bodyFamily = getComputedStyle(document.body).fontFamily
  return {
    horizontal: html.scrollWidth - html.clientWidth,
    loose,
    heads,
    nums,
    sections: [...document.querySelectorAll('section.sect')].map((el) => el.id),
    wells,
    rail,
    railVisible: (() => { const r = document.querySelector('aside.rail'); return r ? getComputedStyle(r).display !== 'none' : false })(),
    menuVisible: (() => { const b = document.querySelector('.menu-btn'); return b ? getComputedStyle(b).display !== 'none' : false })(),
    flowNodes,
    flowLinks,
    shots,
    families: [...families].sort(),
    sized,
    preFamily,
    h1Family,
    bodyFamily,
    active: {
      count: document.querySelectorAll('aside.rail a[aria-current="true"]').length,
      label: document.querySelector('aside.rail a[aria-current="true"]')?.textContent?.replace(/\\s+/g, ' ').trim() || null,
    },
    theme: {
      scheme: html.getAttribute('data-theme'),
      stored: window.localStorage.getItem('theme'),
      meta: document.querySelector('meta[name="color-scheme"]')?.getAttribute('content') || '',
      bodyBg: getComputedStyle(document.body).backgroundColor,
      stageBg: getComputedStyle(document.querySelector('.stage')).backgroundColor,
    },
    headBottom: Math.round(document.querySelector('.site-head').getBoundingClientRect().bottom),
  }
})()`

const CONTRAST = `(() => {
  // computed colors arrive as rgb(), color(srgb …) or oklab(); let the canvas
  // normalise every one of them to 8-bit channels before comparing anything
  const ctx = document.createElement('canvas').getContext('2d')
  const parse = (value) => {
    ctx.fillStyle = value
    const normalized = ctx.fillStyle
    if (normalized.startsWith('#')) {
      return [1, 3, 5].map((i) => parseInt(normalized.slice(i, i + 2), 16))
    }
    const nums = (normalized.match(/[\\d.]+/g) || []).map(Number)
    if (normalized.startsWith('color(')) {
      // serialized as color(srgb r g b [/ a]) with 0..1 channels
      const out = [0, 1, 2].map((i) => (nums[i] ?? 0) * 255)
      if (nums[3] !== undefined) out.push(nums[3])
      return out
    }
    return nums.slice(0, 4)
  }
  const channel = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4) }
  const lum = (c) => { const [r, g, b] = c; return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b) }
  const flatten = (fg, bg) => {
    const a = fg[3] === undefined ? 1 : fg[3]
    return [0, 1, 2].map((i) => fg[i] * a + bg[i] * (1 - a))
  }
  const walk = (el, bg, out) => {
    if (el.hidden) return
    const style = getComputedStyle(el)
    if (style.display === 'none' || style.visibility === 'hidden') return
    let next = bg
    const own = parse(style.backgroundColor)
    if (own.length >= 3 && (own[3] === undefined || own[3] > 0)) {
      next = own[3] === undefined || own[3] === 1 ? own.slice(0, 3) : flatten(own, bg)
    }
    const direct = [...el.childNodes].some((n) => n.nodeType === 3 && (n.textContent || '').trim().length > 1)
    const range = direct ? document.createRange() : null
    if (range) {
      range.selectNodeContents(el)
      for (const rect of range.getClientRects()) {
        if (rect.width < 3 || rect.height < 3) continue
        const middle = document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2)
        if (middle && !el.contains(middle)) {
          const overlay = getComputedStyle(middle).backgroundColor
          const color = parse(overlay)
          if (color.length >= 3 && (color[3] === undefined || color[3] > 0.5)) {
            next = color[3] === undefined || color[3] === 1 ? color.slice(0, 3) : flatten(color, next)
          }
        }
        break
      }
    }
    const color = parse(style.color)
    if (direct && color.length >= 3) {
      const fg = flatten(color, next)
      const l1 = lum(fg), l2 = lum(next)
      const ratio = (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)
      const size = parseFloat(style.fontSize)
      const large = size >= 24 || (size >= 18.66 && Number(style.fontWeight) >= 700)
      const decorative = !!el.closest('[aria-hidden="true"]')
      out.push({
        text: el.textContent.trim().slice(0, 42),
        fg: fg.map(Math.round),
        bg: next.map(Math.round),
        ratio: Math.round(ratio * 100) / 100,
        need: decorative ? 3 : large ? 3 : 4.5,
        size,
        decorative,
        cls: (el.className || '').toString().split(' ')[0],
      })
    }
    for (const child of el.children) walk(child, next, out)
  }
  const out = []
  walk(document.body, parse(getComputedStyle(document.body).backgroundColor).slice(0, 3), out)
  return out
})()`

const TAP_TARGETS = `(() => {
  const selectors = ['.btn', '.picks button', '.theme-btn', '.menu-btn', '.head-gh', '.brand-link', '.copy', '.rail nav a', '.menu-group a', '.foot-links a', '.family a', '.rail-search']
  const out = []
  for (const selector of selectors) {
    for (const el of document.querySelectorAll(selector)) {
      const style = getComputedStyle(el)
      if (style.display === 'none' || style.visibility === 'hidden') continue
      const rect = el.getBoundingClientRect()
      if (rect.width < 1 || rect.height < 1) continue
      out.push({ selector, height: Math.round(rect.height), width: Math.round(rect.width) })
    }
  }
  return out
})()`

;(async () => {
  const { session, server, chromium } = await launch([], PORT)
  const failures = []
  const note = (ok, label, detail = '') => {
    const line = (ok ? 'PASS ' : 'FAIL ') + label + (detail ? ' :: ' + detail : '') + '\n'
    process.stderr.write(line)
    if (!ok) failures.push(label + ' :: ' + detail)
  }
  const contrast = async (tag) => {
    const entries = await evaluate(session, CONTRAST)
    const bad = entries.filter((e) => e.ratio < e.need)
    note(bad.length === 0, tag + ' text contrast', bad.length ? JSON.stringify(bad.slice(0, 8)) : 'failures ' + bad.length)
  }
  // the export is static, but the buttons only answer once React holds them
  const hydrate = async () => {
    for (let attempt = 0; attempt < 60; attempt += 1) {
      const ready = await evaluate(session, `(() => {
        const el = document.getElementById('theme-toggle')
        return !!(el && Object.keys(el).some((k) => k.startsWith('__reactProps')))
      })()`)
      if (ready) return
      await sleep(250)
    }
    throw new Error('react never hydrated')
  }
  const settle = async () => {
    await hydrate()
    // Wait fonts only: the second screenshot is loading="lazy", so it loads
    // when a reader scrolls to it. The screenshot check scrolls to it itself.
    await evaluate(session, `(async () => { if (document.fonts && document.fonts.ready) await document.fonts.ready })()`)
  }
  const scrollSettle = async () => {
    let last = -1
    for (let attempt = 0; attempt < 40; attempt += 1) {
      const y = await evaluate(session, `window.scrollY`)
      if (y === last) return
      last = y
      await sleep(150)
    }
  }
  try {
    for (const scheme of ['dark', 'light']) {
      process.stderr.write('--- scheme ' + scheme + '\n')
      await goto(session, URL)
      await evaluate(session, `localStorage.setItem('theme', ${JSON.stringify(scheme)})`)
      await goto(session, URL)
      await settle()
      note(await evaluate(session, `document.documentElement.getAttribute('data-theme')`) === scheme,
        scheme + ' resolves from the stored preference', await evaluate(session, `document.documentElement.getAttribute('data-theme')`))
      const d = await evaluate(session, DIAG)
      // The second screenshot is lazy: scroll to it like a reader, then wait.
      for (let i = 0; i < d.shots.length; i += 1) {
        if (d.shots[i].loaded) continue
        await evaluate(session, `(() => { const el = document.querySelectorAll('.shot img')[${i}]; el.scrollIntoView({ block: 'center', behavior: 'instant' }); return true })()`)
        for (let tick = 0; tick < 40; tick += 1) {
          d.shots[i].loaded = await evaluate(session, `(() => { const el = document.querySelectorAll('.shot img')[${i}]; return !!(el.complete && el.naturalWidth > 0) })()`)
          if (d.shots[i].loaded) break
          await sleep(250)
        }
        await evaluate(session, `(() => { window.scrollTo(0, 0); return true })()`)
        await sleep(120)
      }
      process.stdout.write('\n[' + scheme + '] ' + JSON.stringify(d, null, 2) + '\n')
      note(d.theme.meta === scheme, scheme + ' the color-scheme meta follows', d.theme.meta)
      note(d.horizontal === 0, scheme + ' no horizontal overflow', String(d.horizontal))
      note(d.loose.length === 0, scheme + ' every block stays inside its column', JSON.stringify(d.loose))
      note(d.heads.every((h) => !h.clipped), scheme + ' no clipped heading', JSON.stringify(d.heads.filter((h) => h.clipped)))
      note(d.sections.length === 10 && d.nums.length === 10 && d.nums.every((n) => n.exact && n.visible && n.tight),
        scheme + ' ten sections, two-digit visible numbers', d.nums.map((n) => n.text).join(' '))
      note(d.rail.length === d.sections.length && d.rail.every((r) => /^[0-9]{2}$/.test(r.num) && !r.hidden),
        scheme + ' the rail lists every section, numbered and visible', d.rail.length + '/' + d.sections.length)
      note(d.rail.every((r) => r.href === '#' + d.sections[Number(r.num) - 1]), scheme + ' rail order matches the sections',
        JSON.stringify(d.rail.map((r) => r.href)))
      note(d.wells.length === 4 && d.wells.every((w) => w.head && w.pres === 1 && w.copy === 1 && w.fits && w.inside),
        scheme + ' every code well has a head, one block, a copy button and holds its own scroll',
        JSON.stringify(d.wells))
      note(d.flowNodes.length === 3 && d.flowNodes.every((n) => !n.clipped && n.visible) && d.flowLinks.every(Boolean),
        scheme + ' the flow diagram keeps its three nodes legible', JSON.stringify(d.flowNodes))
      note(d.shots.length === 2 && d.shots.every((s) => s.loaded && s.alt),
        scheme + ' both dashboard screenshots load and carry a real alt', JSON.stringify(d.shots))
      note(d.families.length <= 3 && !d.families.some((f) => /^Times|^serif/i.test(f)),
        scheme + ' three type families at most, no fallback serif', d.families.join(' | '))
      note(/plex[\\s_-]*mono/i.test(d.preFamily) && !/plex[\\s_-]*mono/i.test(d.bodyFamily),
        scheme + ' code runs in the mono family, copy does not', d.preFamily)
      note(d.sized.body === 16, scheme + ' body text is 16px', String(d.sized.body))
      note(d.sized.h1 >= 33, scheme + ' the hero headline leads', String(d.sized.h1))
      note(d.sized.band >= 28, scheme + ' band headings carry the section', String(d.sized.band))
      note(d.sized.lead >= 17 && d.sized.note >= 15 && d.sized.fact >= 15,
        scheme + ' body-copy sizes stay readable', JSON.stringify(d.sized))
      await contrast(scheme)

      // the button a reader presses, once per scheme
      const shown = `(() => {
        const el = [...document.querySelectorAll('#theme-toggle .theme-word')].find((s) => getComputedStyle(s).display !== 'none')
        return el ? el.textContent.trim() : ''
      })()`
      const before = await evaluate(session, `(() => ({ theme: document.documentElement.getAttribute('data-theme'), body: getComputedStyle(document.body).backgroundColor, label: (${shown}), name: document.getElementById('theme-toggle')?.getAttribute('aria-label') }))()`)
      const after = await evaluate(session, `(() => {
        const html = document.documentElement
        document.getElementById('theme-toggle').click()
        return { theme: html.getAttribute('data-theme'), body: getComputedStyle(document.body).backgroundColor, stored: localStorage.getItem('theme'), label: (${shown}), name: document.getElementById('theme-toggle').getAttribute('aria-label') }
      })()`)
      note(after.theme !== before.theme && after.body !== before.body && after.stored === after.theme,
        scheme + ' the theme button repaints the page and keeps the choice', before.theme + ' -> ' + after.theme)
      note(before.label !== after.label,
        scheme + ' the switch shows the scheme it offers', before.label + ' -> ' + after.label)
      const settled = await evaluate(session, `(() => ({ label: (${shown}), name: document.getElementById('theme-toggle').getAttribute('aria-label') }))()`)
      note(settled.name.toLowerCase().includes(settled.label.toLowerCase()),
        scheme + ' the accessible name matches what it offers', settled.name + ' / ' + settled.label)
      await goto(session, URL)
      await settle()
      const kept = await evaluate(session, `document.documentElement.getAttribute('data-theme')`)
      note(kept === after.theme, scheme + ' the chosen scheme survives a reload', String(kept))
      await evaluate(session, `localStorage.clear()`)
    }

    for (const width of [1280, 700, 375]) {
      process.stderr.write('--- width ' + width + '\n')
      await setViewport(session, width, 900)
      await goto(session, URL)
      await settle()
      const m = await evaluate(session, DIAG)
      note(m.horizontal === 0, width + ' no horizontal overflow', String(m.horizontal))
      note(m.loose.length === 0, width + ' blocks contained', JSON.stringify(m.loose))
      const targets = await evaluate(session, TAP_TARGETS)
      const small = targets.filter((t) => t.height < 44)
      note(small.length === 0, width + ' tap targets are at least 44px', JSON.stringify(small))
      if (width === 1280) {
        note(m.railVisible && !m.menuVisible, '1280 keeps the rail and hides the menu button', String(m.railVisible) + '/' + String(m.menuVisible))
      } else {
        note(!m.railVisible && m.menuVisible, width + ' hides the rail and offers the menu button', String(m.railVisible) + '/' + String(m.menuVisible))
      }
      await contrast(width + ' ')
    }

    // the switchboard answers its buttons, with or without the drawing behind it
    await setViewport(session, 1280, 900)
    await goto(session, URL)
    await settle()
    const board = await evaluate(session, `(async () => {
      const said = () => document.querySelector('#keys .on-line').innerText.trim()
      const rest = () => new Promise((done) => setTimeout(done, 80))
      const press = async (selector, i) => { document.querySelectorAll(selector)[i].click(); await rest() }
      const start = said()
      await press('#models .sockets button', 1)
      const moved = said() + ' ' + document.querySelector('.request').innerText
      await press('#keys .locks button', 0)
      const next = said()
      for (const i of [1, 2, 3]) await press('#keys .locks button', i)
      const none = said()
      await press('#keys .locks button', 2)
      const back = said()
      const still = document.querySelector('.stage-view img')
      return { start, moved, next, none, back, still: still.complete && still.naturalWidth > 0 }
    })()`)
    note(/GLM 5\.3, with key 1/.test(board.start) && /Kimi K3\.1, with key 1.*kimi-k3\.1-pro/.test(board.moved), 'a cord moves to another model', board.moved)
    note(/key 2/.test(board.next) && /no key is left/.test(board.none) && /key 3/.test(board.back), 'the next key answers, and no key is said plainly', [board.next, board.none, board.back].join(' | '))
    note(board.still, 'the photograph of the board loads', String(board.still))

    // the phone layout really opens and closes its contents
    await setViewport(session, 375, 812)
    await goto(session, URL)
    await settle()
    const menu = await evaluate(session, `(() => {
      const button = document.querySelector('.menu-btn')
      const panel = document.getElementById('site-menu')
      button.click()
      return true
    })()`)
    await sleep(300)
    const menuState = await evaluate(session, `(() => {
      const panel = document.getElementById('site-menu')
      const head = document.querySelector('.site-head')
      return {
        open: !panel.hasAttribute('hidden'),
        top: Math.round(panel.getBoundingClientRect().top),
        headBottom: Math.round(head.getBoundingClientRect().bottom),
        fits: panel.scrollWidth <= panel.clientWidth + 1,
        link: !!panel.querySelector('a')
      }
    })()`)
    note(menuState.open && menuState.top >= menuState.headBottom - 1 && menuState.fits && menuState.link,
      'the contents panel opens under the header, inside the screen', JSON.stringify(menuState))
    await evaluate(session, `window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`)
    await sleep(300)
    const closed = await evaluate(session, `document.getElementById('site-menu').hasAttribute('hidden')`)
    note(closed, 'escape closes the contents panel', String(closed))

    // the rail follows the reader, and a jump leaves the heading clear of the header
    await setViewport(session, 1280, 900)
    await goto(session, URL)
    await settle()
    await evaluate(session, `(() => { const a = document.querySelector('aside.rail a[href="#dashboard"]'); a.click(); return !!a })()`)
    await scrollSettle()
    const jumped = await evaluate(session, `(() => {
      const head = document.querySelector('#dashboard .h').getBoundingClientRect()
      const siteHead = document.querySelector('.site-head').getBoundingClientRect()
      return {
        headTop: Math.round(head.top),
        headBottom: Math.round(siteHead.bottom),
        active: document.querySelector('aside.rail a[aria-current="true"]')?.textContent?.replace(/\\s+/g, ' ').trim(),
        count: document.querySelectorAll('aside.rail a[aria-current="true"]').length
      }
    })()`)
    note(jumped.headTop >= jumped.headBottom, 'a jump leaves the heading clear of the header', JSON.stringify(jumped))
    note(jumped.count === 1 && jumped.active === '05 Dashboard', 'the rail marks the landed section', JSON.stringify(jumped))
    await evaluate(session, `window.scrollTo(0, 0)`)
    await scrollSettle()
    const top = await evaluate(session, DIAG)
    note(top.active.count === 0, 'above the first section the rail has no mark', top.active.label + ' count ' + top.active.count)

    const copy = await evaluate(session, `(() => {
      const well = document.querySelector('.well')
      const button = well.querySelector('.well-head .copy')
      button.click()
      const rect = button.getBoundingClientRect()
      const box = well.getBoundingClientRect()
      return { label: button.textContent.trim(), clamped: rect.right <= box.right + 1 && rect.left >= box.left - 1 }
    })()`)
    note(copy.clamped, 'the copy action stays inside its block', copy.label)
    await evaluate(session, `localStorage.clear()`)
  } finally {
    session.close()
    chromium.kill()
    server.closeAllConnections?.()
    server.close()
  }
  process.stderr.write('\n' + (failures.length ? 'FAILURES ' + failures.length + '\n' + failures.join('\n') : 'ALL CHECKS PASSED') + '\n')
  process.exit(failures.length ? 1 : 0)
})()
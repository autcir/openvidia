const { launch, goto, evaluate, sleep, setViewport, scrollTo } = require('./cdplib.cjs')

const URL = process.env.URL || 'http://127.0.0.1:4317/'
const PORT = Number(process.env.PORT || 9240)

const DIAG = `(() => {
  const html = document.documentElement
  const wide = [...document.querySelectorAll('.page, .frame, .sect, .post, .lead, .well')]
    .filter((el) => el.scrollWidth > el.clientWidth + 1)
    .map((el) => el.className + ' ' + el.scrollWidth + '/' + el.clientWidth)
  const loose = [...document.querySelectorAll('.page, .frame, .sect, .well, .cols, .list')]
    .filter((el) => el.scrollWidth > el.clientWidth + 1)
    .map((el) => (el.className || el.tagName) + ' ' + el.scrollWidth + '/' + el.clientWidth)
  const clip = [...document.querySelectorAll('.panel textarea, .btn, .chip')]
    .filter((el) => el.scrollHeight > el.clientHeight + 1 && !el.matches('textarea'))
  const badges = [...document.querySelectorAll('.sect .h .num')].map((el) => {
    const text = el.textContent.trim()
    const well = el.closest('.sect')?.querySelector('.well')
    return {
      text,
      exact: /^[0-9]{2}$/.test(text),
      hasWell: !!well,
      tight: well ? well.scrollWidth <= well.clientWidth + 1 : true,
      visible: el.getBoundingClientRect().height > 6,
    }
  })
  const heads = [...document.querySelectorAll('.sect .h')].map((el) => {
    const rect = el.getBoundingClientRect()
    return { width: Math.round(rect.width), clipped: el.scrollWidth > el.clientWidth + 1 }
  })
  const hairlines = [...new Set([...document.querySelectorAll('.sect')]
    .map((el) => { const s = getComputedStyle(el); return s.borderTopColor + '/' + s.borderTopWidth }))]
  const fonts = {}
  for (const el of document.querySelectorAll('*')) {
    if (!el.firstChild) continue
    const text = el.textContent || ''
    if (text.trim().length < 2) continue
    const name = getComputedStyle(el).fontFamily.split(',')[0].replace(/"/g, '')
    const size = getComputedStyle(el).fontSize
    fonts[name + ' ' + size] = (fonts[name + ' ' + size] || 0) + 1
  }
  const toc = [...document.querySelectorAll('.toc a')]
  const sections = [...document.querySelectorAll('section.sect')].map((el) => el.id)
  const activeIndex = document.querySelectorAll('.toc a[aria-current="true"]').length
  return {
    scrollHeight: html.scrollHeight,
    horizontal: html.scrollWidth - html.clientWidth,
    noticeHeight: Math.round(document.querySelector('.notice')?.getBoundingClientRect().height || 0),
    fontTags: html.getAttribute('class') || '',
    codeBlocks: [...document.querySelectorAll('.well pre')].length,
    wellsInSections: [...document.querySelectorAll('.well')].filter((w) => !!w.closest('.sect')).length,
    wellsOwned: [...document.querySelectorAll('.well')].filter((w) => w.querySelectorAll('pre').length === 1).length,
    codeBlocksScrolling: [...document.querySelectorAll('.well pre')].filter((p) => p.scrollWidth > p.clientWidth + 1).length,
    active: {
      count: activeIndex,
      label: document.querySelector('.toc a[aria-current="true"]')?.textContent?.replace(/\\s+/g, ' ').trim() || null,
    },
    toc: {
      count: toc.length,
      withNumber: toc.filter((a) => /^\\s*[0-9]{2}/.test(a.textContent || '')).length,
      hiddenLinks: toc.filter((a) => a.closest('[hidden]')).length,
    },
    sections: { ids: sections.length, withNum: document.querySelectorAll('.sect .h .num').length, headingsWithLabel: [...document.querySelectorAll('.sect .h')].filter((h) => (h.textContent || '').trim().length > 2).length },
    wide,
    loose,
    clip: clip.length,
    badges,
    heads,
    hairlines,
    fonts,
    sceneDark: getComputedStyle(document.querySelector('.scene-stack')).backgroundColor,
  }
})()`

const CONTRAST = `(() => {
  const parse = (value) => (value.match(/[\\d.]+/g) || []).slice(0, 4).map(Number)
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

;(async () => {
  const { session, server, chromium } = await launch([], PORT)
  const failures = []
  const note = (ok, label, detail = '') => {
    process.stdout.write((ok ? 'PASS ' : 'FAIL ') + label + (detail ? ' :: ' + detail : '') + '\n')
    if (!ok) failures.push(label + ' :: ' + detail)
  }
  try {
    // the scheme a reader lands on with nothing stored, and the one the button
    // switches to: both must resolve on their own, with no separate class
    // the scheme a reader lands on with nothing stored, and the one the button
    // switches to: both must resolve on their own, with no separate class
    for (const scheme of ['dark', 'light']) {
      await goto(session, URL)
      await evaluate(session, `localStorage.setItem('theme', ${JSON.stringify(scheme)}); location.reload()`)
      await sleep(600)
      note(await evaluate(session, `document.documentElement.getAttribute('data-theme')`) === scheme,
        scheme + ' resolves from the stored preference', await evaluate(session, `document.documentElement.getAttribute('data-theme')`))
      await evaluate(session, `localStorage.setItem('theme', ${JSON.stringify(scheme)}); location.reload()`)
      await sleep(600)
      const d = await evaluate(session, DIAG)
      process.stdout.write('\n[' + scheme + '] ' + JSON.stringify(d, null, 2) + '\n')
      note(d.horizontal === 0, scheme + ' no horizontal overflow', String(d.horizontal))
      note(d.loose.length === 0, scheme + ' every block stays inside its column', JSON.stringify(d.loose))
      note(d.codeBlocks === 4, scheme + ' four code blocks on the page', String(d.codeBlocks))
      note(d.badges.every((b) => b.exact && b.tight && b.visible), scheme + ' section numbers two digits, visible, inside their block', JSON.stringify(d.badges.filter((b) => !b.exact || !b.tight || !b.visible)))
      note(d.wellsInSections === d.codeBlocks && d.wellsOwned === d.codeBlocks, scheme + ' every well sits in a section with one code block', d.wellsOwned + '/' + d.wellsInSections + ' of ' + d.codeBlocks)
      note(d.toc.count === d.sections.ids, scheme + ' index has one entry per section', d.toc.count + '/' + d.sections.ids)
      note(d.toc.withNumber === d.toc.count && d.toc.hiddenLinks === 0, scheme + ' index entries numbered and visible', d.toc.withNumber + '/' + d.toc.count)
      note(d.sections.withNum === d.sections.ids && d.sections.headingsWithLabel === d.sections.ids, scheme + ' every section head numbered and labelled', d.sections.ids + '')
      note(d.clip === 0, scheme + ' no clipped buttons', String(d.clip))
      note(!Object.keys(d.fonts).some((k) => k.startsWith('Times') || k.startsWith('serif,')), scheme + ' one typeface', Object.keys(d.fonts).join(' | '))
      const entries = await evaluate(session, CONTRAST)
      const bad = entries.filter((e) => e.ratio < e.need)
      note(bad.length === 0, scheme + ' contrast over the page body', bad.length ? JSON.stringify(bad.slice(0, 8)) : 'failures ' + bad.length)

      // the button a reader presses, once per scheme
      const shownLabel = `(() => {
        const shown = [...document.querySelectorAll('.opt-ink, .opt-paper')].find((span) => getComputedStyle(span).display !== 'none')
        return shown ? shown.textContent.trim() : ''
      })()`
      const before = await evaluate(session, `(() => ({ theme: document.documentElement.getAttribute('data-theme'), body: getComputedStyle(document.body).backgroundColor, label: (${shownLabel}), name: document.getElementById('theme-toggle')?.getAttribute('aria-label') }))()`)
      const after = await evaluate(session, `(() => {
        const html = document.documentElement
        document.getElementById('theme-toggle').click()
        return { theme: html.getAttribute('data-theme'), body: getComputedStyle(document.body).backgroundColor, stored: localStorage.getItem('theme'), label: (${shownLabel}), name: document.getElementById('theme-toggle').getAttribute('aria-label') }
      })()`)
      note(after.theme !== before.theme && after.body !== before.body && after.stored === after.theme,
        scheme + ' the theme button repaints the page and keeps the choice', before.theme + ' -> ' + after.theme)
      note(before.label !== after.label,
        scheme + ' the switch shows the scheme it offers', before.label + ' -> ' + after.label)
      await sleep(150)
      const settled = await evaluate(session, `(() => ({ label: (${shownLabel}), name: document.getElementById('theme-toggle').getAttribute('aria-label') }))()`)
      note(settled.name.includes(settled.label.slice(1, -1)),
        scheme + ' the accessible name matches what it offers', settled.name + ' / ' + settled.label)
      await goto(session, URL)
      await sleep(400)
      const kept = await evaluate(session, `document.documentElement.getAttribute('data-theme')`)
      note(kept === after.theme, scheme + ' the chosen scheme survives a reload', String(kept))
      await evaluate(session, `localStorage.clear()`)
    }

    for (const width of [1280, 700, 375]) {
      await setViewport(session, width, 900)
      await goto(session, URL)
      await sleep(500)
      const m = await evaluate(session, DIAG)
      note(m.horizontal === 0, width + ' no horizontal overflow', String(m.horizontal))
      note(m.loose.length === 0, width + ' blocks contained', JSON.stringify(m.loose))
      const entries = await evaluate(session, CONTRAST)
      const bad = entries.filter((e) => e.ratio < e.need)
      note(bad.length === 0, width + ' contrast', bad.length ? JSON.stringify(bad.slice(0, 8)) : 'failures ' + bad.length)
    }
    await setViewport(session, 1280, 900)

    // the index follows the reader and landmarks are handed over by scroll
    await evaluate(session, `(() => {
      const section = document.getElementById('workspace')
      const style = getComputedStyle(section)
      window.scrollTo({ top: section.offsetTop - parseFloat(style.scrollMarginTop), behavior: 'instant' })
      return window.scrollY > 0
    })()`)
    await sleep(400)
    const mid = await evaluate(session, DIAG)
    note(mid.active.count === 1 && mid.active.label === '05workspace', 'scroll into a section marks it in the index', mid.active.label + ' count ' + mid.active.count)

    await evaluate(session, `window.scrollTo(0, 0)`)
    await sleep(300)
    const top = await evaluate(session, DIAG)
    note(top.active.count === 0, 'above the first section the index has no mark', top.active.label + ' count ' + top.active.count)

    await evaluate(session, `(() => {
      const section = document.getElementById('how')
      window.scrollTo({ top: section.offsetTop - 46, behavior: 'instant' })
      return window.scrollY > 0
    })()`)
    await sleep(700)
    const landed = await evaluate(session, `(() => {
      const head = document.querySelector('#how .h').getBoundingClientRect()
      const notice = document.querySelector('.notice').getBoundingClientRect()
      return { headTop: Math.round(head.top), noticeBottom: Math.round(notice.bottom), active: document.querySelector('.toc a[aria-current="true"]')?.textContent?.replace(/\\s+/g,' ').trim(), y: Math.round(window.scrollY) }
    })()`)
    note(landed.headTop >= landed.noticeBottom, 'anchoring a section keeps its head out from under the notice', JSON.stringify(landed))
    note(landed.active === '05how it works', 'after the jump the index marks the landed section', String(landed.active))

    const copy = await evaluate(session, `(() => {
      const button = document.querySelector('.well-head .copy')
      button.click()
      const note = document.querySelector('.well-head .copy')
      return { label: note.textContent.trim(), clamped: note.getBoundingClientRect().right <= document.querySelector('.well').getBoundingClientRect().right + 1 }
    })()`)
    note(copy.clamped, 'the copy action stays inside its block', copy.label)
  } finally {
    session.close()
    chromium.kill()
    server.kill()
  }
  process.stdout.write('\n' + (failures.length ? 'FAILURES ' + failures.length + '\n' + failures.join('\n') : 'ALL CHECKS PASSED') + '\n')
  process.exit(failures.length ? 1 : 0)
})()
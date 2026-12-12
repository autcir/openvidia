'use client'

import { useEffect, useRef } from 'react'

/*
  The hero scene: one request walking from a client, through the proxy,
  through the key that serves it, into NVIDIA NIM, and back.

  It is a text grid, not a canvas: three stacked <pre> layers (the static
  drawing, the dim trail, the hot head and the serving key), rewritten
  from a requestAnimationFrame loop that only paints when the frame index
  changes. Paused when the scene is off screen, when the tab is hidden,
  and never started at all under prefers-reduced-motion.
*/

const W = 100
const H = 24

const CLIENT = { top: 2, left: 1, w: 20, h: 8 }
const HUB = { top: 2, left: 27, w: 36, h: 15 }
const NIM = { top: 3, left: 71, w: 29, h: 19 }

const KEY_COL = 66
const KEY_ROWS = [5, 8, 11, 14, 17, 20]

const CLIENT_EXIT = { c: 20, r: 6 }
const LANE_ROW = 13
const HUB_EXIT_C = 64

const STEP_MS = 1050
const FRAME_MS = 60
const REQUEST_END = 0.45
const HOLD_END = 0.55
const TRAIL = 18

type Pt = { c: number; r: number }
type Grid = string[][]

function blank(): Grid {
  return Array.from({ length: H }, () => Array.from({ length: W }, () => ' '))
}

function set(grid: Grid, row: number, col: number, char: string) {
  const target = grid[row]
  if (!target || col < 0 || col >= W) return
  target[col] = char
}

function put(grid: Grid, row: number, col: number, text: string) {
  for (let i = 0; i < text.length; i += 1) {
    set(grid, row, col + i, text[i] as string)
  }
}

function center(grid: Grid, row: number, left: number, width: number, text: string) {
  put(grid, row, left + Math.max(0, Math.floor((width - text.length) / 2)), text)
}

function box(grid: Grid, spec: { top: number; left: number; w: number; h: number }) {
  const bottom = spec.top + spec.h - 1
  const right = spec.left + spec.w - 1
  put(grid, spec.top, spec.left, `┌${'─'.repeat(spec.w - 2)}┐`)
  put(grid, bottom, spec.left, `└${'─'.repeat(spec.w - 2)}┘`)
  for (let row = spec.top + 1; row < bottom; row += 1) {
    set(grid, row, spec.left, '│')
    set(grid, row, right, '│')
  }
}

function keyRowAt(index: number): number {
  const rows = KEY_ROWS.length
  return KEY_ROWS[((index % rows) + rows) % rows] as number
}

function buildBase(): Grid {
  const grid = blank()

  put(grid, 1, 2, 'your apps')
  box(grid, CLIENT)
  put(grid, 3, 3, 'opencode')
  put(grid, 4, 3, 'codex cli')
  put(grid, 5, 3, 'claude code')
  put(grid, 6, 3, 'antigravity')
  put(grid, 7, 3, 'any oai client')
  put(grid, 8, 3, 'localhost:1919/v1')

  box(grid, HUB)
  center(grid, 4, HUB.left, HUB.w, 'openvidia')
  put(grid, 6, 38, 'rotate keys')
  put(grid, 7, 38, 'rpm ladders per key')
  put(grid, 8, 38, 'breaker per endpoint')
  put(grid, 9, 38, 'per-model timeouts')
  put(grid, 10, 38, 'thinking + effort')
  put(grid, 11, 38, 'route by content')
  center(grid, 15, HUB.left, HUB.w, '30 keys pooled')

  box(grid, NIM)
  center(grid, 5, NIM.left, NIM.w, 'nvidia nim')
  put(grid, 8, 73, 'integrate.api.nvidia.com')
  put(grid, 11, 73, '/v1/chat/completions')
  put(grid, 12, 73, '/v1/responses')
  put(grid, 13, 73, '/v1/messages')
  put(grid, 16, 73, 'free keys, one endpoint')
  put(grid, 18, 73, 'streaming and tools')

  for (const row of KEY_ROWS) {
    put(grid, row, KEY_COL, '·')
  }
  put(grid, 21, 58, 'keys in rotation')

  put(grid, 22, 2, '> request    < response    . idle key    • serving key')

  return grid
}

function buildPath(keyRow: number): Pt[] {
  return [
    { c: CLIENT_EXIT.c, r: CLIENT_EXIT.r },
    { c: 23, r: CLIENT_EXIT.r },
    { c: 23, r: LANE_ROW },
    { c: HUB.left + HUB.w - 1, r: LANE_ROW },
    { c: HUB_EXIT_C, r: LANE_ROW },
    { c: HUB_EXIT_C, r: keyRow },
    { c: NIM.left, r: keyRow },
  ]
}

function pathLength(path: Pt[]): number {
  let total = 0
  for (let i = 0; i < path.length - 1; i += 1) {
    const from = path[i] as Pt
    const to = path[i + 1] as Pt
    total += Math.abs(to.c - from.c) + Math.abs(to.r - from.r)
  }
  return total
}

function walk(path: Pt[], offset: number) {
  let remaining = Math.max(0, Math.min(offset, pathLength(path)))
  for (let i = 0; i < path.length - 1; i += 1) {
    const from = path[i] as Pt
    const to = path[i + 1] as Pt
    const length = Math.abs(to.c - from.c) + Math.abs(to.r - from.r)
    if (remaining <= length || i === path.length - 2) {
      const dc = Math.sign(to.c - from.c)
      const dr = Math.sign(to.r - from.r)
      return {
        c: dc === 0 ? from.c : from.c + dc * remaining,
        r: dr === 0 ? from.r : from.r + dr * remaining,
        dc,
        dr,
      }
    }
    remaining -= length
  }
  const end = path[path.length - 1] as Pt
  return { c: end.c, r: end.r, dc: 0, dr: 0 }
}

function toText(grid: Grid): string {
  return grid.map((row) => row.join('').replace(/\s+$/, '')).join('\n')
}

function paint(trailGrid: Grid, hotGrid: Grid, keyRow: number, local: number) {
  const path = buildPath(keyRow)
  const total = pathLength(path)
  const forward = local < HOLD_END
  const travelled =
    local < REQUEST_END
      ? (local / REQUEST_END) * total
      : local < HOLD_END
        ? total
        : (1 - (local - HOLD_END) / (1 - HOLD_END)) * total

  const head = Math.round(travelled)
  const from = forward ? Math.max(0, head - TRAIL) : head + 1
  const to = forward ? head : Math.min(total, head + TRAIL)
  for (let offset = from; offset < to; offset += 1) {
    const cell = walk(path, offset)
    put(trailGrid, cell.r, cell.c, '·')
  }

  const cell = walk(path, Math.min(travelled, total - 1))
  const dc = forward ? cell.dc : -cell.dc
  const dr = forward ? cell.dr : -cell.dr
  const glyph = dc > 0 ? '>' : dc < 0 ? '<' : dr > 0 ? 'v' : dr < 0 ? '^' : '•'
  put(hotGrid, cell.r, cell.c, glyph)

  // the key that serves this request lights for the whole step
  if (local > 0.08) put(hotGrid, keyRow, KEY_COL, '•')
  // and the packet lands on the NIM border before the answer starts back
  if (local > REQUEST_END - 0.05 && local < HOLD_END + 0.05) put(hotGrid, keyRow, NIM.left - 1, '•')
}

export function FlowScene() {
  const trailRef = useRef<HTMLPreElement>(null)
  const hotRef = useRef<HTMLPreElement>(null)

  useEffect(() => {
    const trail = trailRef.current
    const hot = hotRef.current
    if (!trail || !hot) return

    const trailEl: HTMLPreElement = trail
    const hotEl: HTMLPreElement = hot

    let frame = -1
    let raf = 0
    const start = performance.now()

    const still = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    if (still) {
      const trailGrid = blank()
      const hotGrid = blank()
      paint(trailGrid, hotGrid, keyRowAt(0), REQUEST_END + 0.02)
      trailEl.textContent = toText(trailGrid)
      hotEl.textContent = toText(hotGrid)
      return
    }

    let running = true

    function draw(elapsed: number) {
      const step = Math.floor(elapsed / STEP_MS)
      const keyRow = keyRowAt(step)
      const local = (elapsed % STEP_MS) / STEP_MS
      const trailGrid = blank()
      const hotGrid = blank()
      paint(trailGrid, hotGrid, keyRow, local)
      trailEl.textContent = toText(trailGrid)
      hotEl.textContent = toText(hotGrid)
    }

    function loop(now: number) {
      if (!running) return
      const next = Math.floor((now - start) / FRAME_MS)
      if (next !== frame) {
        frame = next
        draw(now - start)
      }
      raf = requestAnimationFrame(loop)
    }

    const observer = new IntersectionObserver(
      (entries) => {
        const visible = entries.some((entry) => entry.isIntersecting)
        if (visible && !running) {
          running = true
          raf = requestAnimationFrame(loop)
        } else if (!visible && running) {
          running = false
          cancelAnimationFrame(raf)
        }
      },
      { threshold: 0 },
    )
    observer.observe(trailEl)

    const onVisibility = () => {
      if (document.hidden) {
        running = false
        cancelAnimationFrame(raf)
      } else if (!running) {
        running = true
        raf = requestAnimationFrame(loop)
      }
    }
    document.addEventListener('visibilitychange', onVisibility)

    raf = requestAnimationFrame(loop)

    return () => {
      running = false
      cancelAnimationFrame(raf)
      observer.disconnect()
      document.removeEventListener('visibilitychange', onVisibility)
    }
  }, [])

  const baseText = buildBase()

  return (
    <figure className="scene" aria-label="A request leaves the client, takes a key from the proxy, reaches NVIDIA NIM and comes back.">
      <div className="scene-stack">
        <pre className="scene-layer scene-base">{toText(baseText)}</pre>
        <pre ref={trailRef} className="scene-layer scene-trail" aria-hidden="true" />
        <pre ref={hotRef} className="scene-layer scene-hot" aria-hidden="true" />
      </div>
      <figcaption className="scene-cap">
        <span>
          <b>{'>'}</b> request <b>{'<'}</b> response <b>{'.'}</b> idle <b>{'•'}</b> serving
        </span>
        <span>keys take turns as the rpm ladders fill</span>
      </figcaption>
    </figure>
  )
}
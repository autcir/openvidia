'use client'

import { useEffect, useState } from 'react'

type Scheme = 'light' | 'dark'

const STORAGE_KEY = 'theme'
const PAPER = '#f4f5f6'
const INK = '#131518'

/** The scheme the page is actually rendering. */
function renderedScheme(): Scheme {
  const root = document.documentElement
  const painted = root.dataset.theme
  if (painted === 'light' || painted === 'dark') return painted
  const meta = document.querySelector('meta[name="color-scheme"]')
  const value = meta?.getAttribute('content')
  if (value === 'light' || value === 'dark') return value
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
}

function publish(scheme: Scheme) {
  const root = document.documentElement
  root.setAttribute('data-theme', scheme)
  const schemeMeta = document.querySelector('meta[name="color-scheme"]')
  if (schemeMeta) schemeMeta.setAttribute('content', scheme)
  const colorMeta = document.querySelector('meta[name="theme-color"]')
  if (colorMeta) colorMeta.setAttribute('content', scheme === 'dark' ? INK : PAPER)
}

/**
 * Two options, one button, no icon-only affordance: the label says which
 * scheme it switches to, so nobody has to decode a moon glyph. The visible
 * label is CSS-driven from `data-theme` on <html>, the accessible name is
 * set here.
 */
export function ThemeToggle() {
  const [scheme, setScheme] = useState<Scheme | null>(null)

  useEffect(() => {
    setScheme(renderedScheme())
  }, [])

  useEffect(() => {
    function onStorage(event: StorageEvent) {
      if (event.key !== STORAGE_KEY) return
      if (event.newValue === 'light' || event.newValue === 'dark') {
        publish(event.newValue)
        setScheme(event.newValue)
      }
    }
    window.addEventListener('storage', onStorage)
    return () => window.removeEventListener('storage', onStorage)
  }, [])

  function toggle() {
    const next: Scheme = renderedScheme() === 'dark' ? 'light' : 'dark'
    try {
      window.localStorage.setItem(STORAGE_KEY, next)
    } catch {
      // private mode: the toggle still works for this page view
    }
    publish(next)
    setScheme(next)
  }

  return (
    <button
      type="button"
      id="theme-toggle"
      className="btn ghost"
      onClick={toggle}
      aria-label={scheme === 'dark' ? 'Switch to the paper theme' : 'Switch to the ink theme'}
    >
      <span className="opt-ink" aria-hidden="true">
        [ink]
      </span>
      <span className="opt-paper" aria-hidden="true">
        [paper]
      </span>
    </button>
  )
}
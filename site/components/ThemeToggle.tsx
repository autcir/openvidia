'use client'

import { useEffect, useState } from 'react'

type Scheme = 'light' | 'dark'

const STORAGE_KEY = 'theme'
const PAPER = '#f6f6f2'
const INK = '#0b0f0c'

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
 * One button, two options. The visible word is the scheme the button
 * switches to, driven by `data-theme` so nothing differs between the
 * static export and the first client render; the accessible name says
 * the same thing in full.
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
      className="theme-btn"
      onClick={toggle}
      aria-label={scheme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'}
    >
      <svg viewBox="0 0 20 20" aria-hidden="true" focusable="false" className="theme-icon">
        <circle cx="10" cy="10" r="7.2" fill="none" stroke="currentColor" strokeWidth="1.6" />
        <circle cx="10" cy="10" r="3" fill="currentColor" />
      </svg>
      <span className="theme-word opt-light" aria-hidden="true">
        Light
      </span>
      <span className="theme-word opt-dark" aria-hidden="true">
        Dark
      </span>
    </button>
  )
}

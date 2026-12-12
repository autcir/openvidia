'use client'

import { useEffect, useMemo, useRef, useState } from 'react'
import { Brand } from '@/components/Brand'
import { ThemeToggle } from '@/components/ThemeToggle'
import { links, nav, REPO } from '@/lib/nav'

const TOP_LINKS = [
  { label: 'What it does', href: '#features' },
  { label: 'Install', href: '#start' },
  { label: 'Docs', href: '#docs' },
  { label: 'Dashboard', href: '#dashboard' },
]

export function SiteHeader() {
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState('')
  const buttonRef = useRef<HTMLButtonElement>(null)
  const inputRef = useRef<HTMLInputElement>(null)

  const needle = query.trim().toLowerCase()

  const groups = useMemo(
    () =>
      nav
        .map((group) => ({
          title: group.title,
          items: group.items.filter((item) => needle.length === 0 || item.label.toLowerCase().includes(needle)),
        }))
        .filter((group) => group.items.length > 0),
    [needle],
  )

  const elsewhere = useMemo(
    () => links.filter((link) => needle.length === 0 || link.label.toLowerCase().includes(needle)),
    [needle],
  )

  useEffect(() => {
    if (!open) return
    const previous = document.body.style.overflow
    document.body.style.overflow = 'hidden'
    inputRef.current?.focus()

    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        setOpen(false)
        buttonRef.current?.focus()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => {
      document.body.style.overflow = previous
      window.removeEventListener('keydown', onKeyDown)
    }
  }, [open])

  useEffect(() => {
    const wide = window.matchMedia('(min-width: 901px)')
    function onChange() {
      if (wide.matches) setOpen(false)
    }
    wide.addEventListener('change', onChange)
    return () => wide.removeEventListener('change', onChange)
  }, [])

  function close() {
    setOpen(false)
  }

  return (
    <header className="site-head">
      <div className="head-in">
        <a className="brand-link" href="#top" aria-label="OpenVidia, back to top">
          <Brand />
        </a>

        <nav className="head-nav" aria-label="Primary">
          {TOP_LINKS.map((link) => (
            <a key={link.href} href={link.href}>
              {link.label}
            </a>
          ))}
        </nav>

        <div className="head-actions">
          <a
            className="head-gh"
            href={REPO}
            target="_blank"
            rel="noreferrer"
            aria-label="OpenVidia on GitHub"
          >
            <svg viewBox="0 0 16 16" aria-hidden="true" focusable="false">
              <path
                fill="currentColor"
                d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27s1.36.09 2 .27c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0016 8c0-4.42-3.58-8-8-8z"
              />
            </svg>
          </a>
          <ThemeToggle />
          <button
            ref={buttonRef}
            type="button"
            className="menu-btn"
            aria-expanded={open}
            aria-controls="site-menu"
            aria-label={open ? 'Close contents' : 'Open contents'}
            onClick={() => setOpen((value) => !value)}
          >
            <svg viewBox="0 0 20 20" aria-hidden="true" focusable="false">
              {open ? (
                <path d="M4 4l12 12M16 4L4 16" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
              ) : (
                <path d="M3 5h14M3 10h14M3 15h14" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
              )}
            </svg>
          </button>
        </div>
      </div>

      <div className="menu-panel" id="site-menu" hidden={!open}>
        <label className="rail-label" htmlFor="menu-search">
          Find a section
        </label>
        <input
          ref={inputRef}
          id="menu-search"
          className="rail-search"
          type="search"
          value={query}
          placeholder="Filter sections"
          autoComplete="off"
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key !== 'Enter') return
            const first = groups[0]?.items[0]
            if (!first) return
            close()
            document.getElementById(first.id)?.scrollIntoView({ block: 'start' })
          }}
        />

        {groups.length === 0 && elsewhere.length === 0 ? (
          <p className="empty-note">No section matches “{query.trim()}”.</p>
        ) : null}

        {groups.map((group) => (
          <div className="menu-group" key={group.title}>
            <p className="menu-title">{group.title}</p>
            {group.items.map((item) => (
              <a key={item.id} href={`#${item.id}`} onClick={close}>
                <span className="menu-num">{item.num}</span>{' '}
                <span>{item.label}</span>
              </a>
            ))}
          </div>
        ))}

        {elsewhere.length > 0 ? (
          <div className="menu-group menu-elsewhere">
            <p className="menu-title">Elsewhere</p>
            {elsewhere.map((link) => (
              <a key={link.href} href={link.href} target="_blank" rel="noreferrer">
                <span className="menu-num" aria-hidden="true">
                  ↗
                </span>
                <span>{link.label}</span>
              </a>
            ))}
          </div>
        ) : null}
      </div>
    </header>
  )
}

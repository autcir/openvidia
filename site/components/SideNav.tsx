'use client'

import { useEffect, useMemo, useRef, useState } from 'react'
import { links, nav } from '@/lib/nav'

const BRAND_MARK = ` ╱▔▔▔╲
 ▏ ● ▕
 ╲▁▁▁╱`

const SECTION_IDS = nav.flatMap((group) => group.items.map((item) => item.id))

export function SideNav() {
  const inputRef = useRef<HTMLInputElement>(null)
  const [query, setQuery] = useState('')
  const [active, setActive] = useState<string | null>(null)

  const needle = query.trim().toLowerCase()

  const matches = useMemo(() => {
    const visible = new Map<string, boolean>()
    for (const group of nav) {
      for (const item of group.items) {
        visible.set(item.id, needle.length === 0 || item.label.includes(needle))
      }
    }
    return visible
  }, [needle])

  const visibleLinks = useMemo(
    () => (needle.length === 0 ? links : links.filter((link) => link.label.includes(needle))),
    [needle],
  )

  const hasResults = useMemo(() => {
    if (needle.length === 0) return true
    if ([...matches.values()].some(Boolean)) return true
    return visibleLinks.length > 0
  }, [matches, needle, visibleLinks])

  // "/" focuses the index, escape clears it: the page is one screen tall,
  // so finding a section has to be fast.
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      const target = event.target as HTMLElement | null
      const typing =
        target instanceof HTMLInputElement ||
        target instanceof HTMLTextAreaElement ||
        target?.isContentEditable === true

      if (event.key === '/' && !typing) {
        event.preventDefault()
        inputRef.current?.focus()
        return
      }
      if (event.key === 'Escape' && document.activeElement === inputRef.current) {
        setQuery('')
        inputRef.current?.blur()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  // Highlight the section the reader is actually in. The observer alone never
  // fires while the reader sits still above the first section, so the reading
  // line is measured on scroll and on resize.
  useEffect(() => {
    const elements = SECTION_IDS.map((id) => document.getElementById(id)).filter(
      (element): element is HTMLElement => element !== null,
    )
    if (elements.length === 0) return

    let queued = 0
    function measure() {
      queued = 0
      const line = window.innerHeight * 0.15
      let current: string | null = null
      for (const element of elements) {
        if (element.getBoundingClientRect().top <= line) current = element.id
        else break
      }
      setActive(current)
    }
    function schedule() {
      if (queued) return
      queued = window.requestAnimationFrame(measure)
    }
    window.addEventListener('scroll', schedule, { passive: true })
    window.addEventListener('resize', schedule)
    measure()
    return () => {
      if (queued) window.cancelAnimationFrame(queued)
      window.removeEventListener('scroll', schedule)
      window.removeEventListener('resize', schedule)
    }
  }, [])

  return (
    <aside className="side" aria-label="Index and search">
      <div className="brand">
        <span className="brand-mark" aria-hidden="true">
          {BRAND_MARK}
        </span>
        <span className="brand-name">openvidia</span>
      </div>
      <p className="by">
        proxy for nvidia nim
        <br />
        rust · mit · local
      </p>

      <div className="side-block">
        <div className="side-title">index</div>
        <input
          ref={inputRef}
          className="search"
          type="search"
          value={query}
          placeholder={`filter sections`}
          aria-label={`Filter sections, or press / anywhere`}
          aria-keyshortcuts="/"
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key !== 'Enter') return
            const first = nav
              .flatMap((group) => group.items)
              .find((item) => matches.get(item.id))
            if (first) document.getElementById(first.id)?.scrollIntoView({ block: 'start' })
          }}
        />
        <p className="by" style={{ margin: 0 }}>
          press <span className="key">/</span> anywhere, <span className="key">esc</span> to clear
        </p>
      </div>

      {!hasResults && <p className="empty-note">no section matches “{query.trim()}”</p>}

      {nav.map((group) => (
        <SideGroup
          key={group.title}
          group={group}
          needle={needle}
          matches={matches}
          active={active}
        />
      ))}

      <div className="side-block" hidden={visibleLinks.length === 0}>
        <div className="side-title">elsewhere</div>
        <div className="side-links">
          {visibleLinks.map((link) => (
            <a key={link.href} className="brk" href={link.href} target="_blank" rel="noreferrer">
              {link.label}
            </a>
          ))}
        </div>
      </div>
    </aside>
  )
}

function SideGroup({
  group,
  needle,
  matches,
  active,
}: {
  group: (typeof nav)[number]
  needle: string
  matches: Map<string, boolean>
  active: string | null
}) {
  const visible = group.items.filter((item) => matches.get(item.id))
  if (visible.length === 0 && needle.length > 0) return null

  return (
    <div className="side-block">
      <div className="side-title">{group.title}</div>
      <nav className="toc">
        {group.items.map((item) => {
          const isVisible = matches.get(item.id) ?? false
          return (
            <a
              key={item.id}
              href={`#${item.id}`}
              hidden={!isVisible}
              aria-current={active === item.id ? 'true' : undefined}
            >
              <span className="n">{item.count}</span>
              <span>{item.label}</span>
            </a>
          )
        })}
      </nav>
    </div>
  )
}
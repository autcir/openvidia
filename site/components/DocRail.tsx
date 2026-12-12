'use client'

import { useEffect, useMemo, useRef, useState } from 'react'
import { nav } from '@/lib/nav'

const SECTION_IDS = nav.flatMap((group) => group.items.map((item) => item.id))

/**
 * The reference index, visible only where there is room for a column.
 * On narrower screens the same entries live in the header panel.
 */
export function DocRail() {
  const inputRef = useRef<HTMLInputElement>(null)
  const [query, setQuery] = useState('')
  const [active, setActive] = useState<string | null>(null)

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

  // "/" focuses the index, escape clears it.
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      const target = event.target as HTMLElement | null
      const typing =
        target instanceof HTMLInputElement ||
        target instanceof HTMLTextAreaElement ||
        target?.isContentEditable === true

      if (event.key === '/' && !typing) {
        const visible = inputRef.current && inputRef.current.offsetParent !== null
        if (!visible) return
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

  // Mark the section the reader is in. Measured on scroll and resize so the
  // rail is right while the reader sits still above the first section.
  useEffect(() => {
    const elements = SECTION_IDS.map((id) => document.getElementById(id)).filter(
      (element): element is HTMLElement => element !== null,
    )
    if (elements.length === 0) return

    let queued = 0
    function measure() {
      queued = 0
      const line = window.innerHeight * 0.2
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
    <aside className="rail" aria-label="On this page">
      <label className="rail-label" htmlFor="rail-search">
        On this page
      </label>
      <input
        ref={inputRef}
        id="rail-search"
        className="rail-search"
        type="search"
        value={query}
        placeholder="Filter sections"
        aria-keyshortcuts="/"
        autoComplete="off"
        onChange={(event) => setQuery(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== 'Enter') return
          const first = groups[0]?.items[0]
          if (first) document.getElementById(first.id)?.scrollIntoView({ block: 'start' })
        }}
      />
      <p className="rail-hint">
        Press <kbd>/</kbd> to filter, <kbd>esc</kbd> to clear.
      </p>

      {groups.length === 0 ? <p className="empty-note">No section matches “{query.trim()}”.</p> : null}

      {groups.map((group) => (
        <div className="rail-group" key={group.title}>
          <p className="rail-title">{group.title}</p>
          <nav aria-label={group.title}>
            {group.items.map((item) => (
              <a
                key={item.id}
                href={`#${item.id}`}
                aria-current={active === item.id ? 'true' : undefined}
              >
                <span className="rail-num">{item.num}</span>{' '}
                <span>{item.label}</span>
              </a>
            ))}
          </nav>
        </div>
      ))}
    </aside>
  )
}

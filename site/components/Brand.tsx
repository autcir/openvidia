/**
 * The mark is a lens: a green ring with a filled core inside a dark tile,
 * which is what the proxy is, one local point that gathers the keys. It is
 * drawn, not typed, so it stays sharp at every size and reads the same in
 * both themes.
 */
export function BrandMark({ className = '' }: { className?: string }) {
  return (
    <svg
      className={className}
      viewBox="0 0 32 32"
      role="img"
      aria-label="OpenVidia"
      focusable="false"
    >
      <rect width="32" height="32" rx="8" fill="#0a0f0b" />
      <circle cx="16" cy="16" r="8.5" fill="none" stroke="#9bdc2e" strokeWidth="2" />
      <circle cx="16" cy="16" r="3.1" fill="#9bdc2e" />
      <path d="M16 2.5v4.2M16 25.3v4.2M2.5 16h4.2M25.3 16h4.2" stroke="#9bdc2e" strokeWidth="1.6" strokeLinecap="round" opacity=".55" />
    </svg>
  )
}

export function Brand({ className = '' }: { className?: string }) {
  return (
    <span className={`brand ${className}`.trim()}>
      <BrandMark className="brand-mark" />
      <span className="brand-word">OpenVidia</span>
    </span>
  )
}

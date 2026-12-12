import localFont from 'next/font/local'

/**
 * IBM Plex Mono, self-hosted: one latin subset per weight plus the
 * symbols2 subset that carries the box-drawing characters used by the
 * ASCII scenes. No runtime request to any font service.
 */
export const plexMono = localFont({
  src: [
    { path: '../fonts/plex-mono-400.woff2', weight: '400', style: 'normal' },
    { path: '../fonts/plex-mono-600.woff2', weight: '600', style: 'normal' },
    { path: '../fonts/plex-mono-400-italic.woff2', weight: '400', style: 'italic' },
    { path: '../fonts/plex-mono-symbols2-0400.woff2', weight: '400', style: 'normal' },
  ],
  variable: '--font-plex',
  display: 'swap',
  preload: true,
  adjustFontFallback: false,
  fallback: ['ui-monospace', 'SFMono-Regular', 'Menlo', 'Consolas', 'monospace'],
})
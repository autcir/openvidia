import localFont from 'next/font/local'

/**
 * Three families, all self-hosted, no runtime request to any font service:
 * Funnel Display for headings, Inter for copy and UI, IBM Plex Mono for
 * code and terminal values. Inter and Funnel are variable latin files;
 * Plex keeps the symbols2 subset for the box-drawing glyphs in the
 * dashboard excerpts.
 */
export const inter = localFont({
  src: [{ path: '../fonts/inter-latin.woff2', weight: '400 600', style: 'normal' }],
  variable: '--font-inter',
  display: 'swap',
  preload: true,
  adjustFontFallback: false,
  fallback: ['ui-sans-serif', 'system-ui', 'Segoe UI', 'Helvetica Neue', 'Arial', 'sans-serif'],
})

export const funnelDisplay = localFont({
  src: [
    { path: '../fonts/funnel-display-latin.woff2', weight: '600 700', style: 'normal' },
  ],
  variable: '--font-funnel',
  display: 'swap',
  preload: true,
  adjustFontFallback: false,
  fallback: ['ui-sans-serif', 'system-ui', 'Segoe UI', 'Helvetica Neue', 'Arial', 'sans-serif'],
})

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

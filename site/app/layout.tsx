import type { Metadata, Viewport } from 'next'
import { funnelDisplay, inter, plexMono } from '@/lib/fonts'
import { SiteHeader } from '@/components/SiteHeader'
import './globals.css'

/*
  Runs before the first paint. It writes the one attribute the stylesheet
  keys off, data-theme on <html>, and keeps the browser chrome meta in
  step. The element it writes to already exists, so it never appends a
  second meta the cascade could get confused by.
*/
const themeBootstrap = `(function(){try{var r=document.documentElement;var v=window.localStorage.getItem('theme');if(v!=='light'&&v!=='dark'){v=window.matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light';}r.setAttribute('data-theme',v);var s=document.querySelector('meta[name="color-scheme"]');if(s){s.setAttribute('content',v);}var t=document.querySelector('meta[name="theme-color"]');if(t){t.setAttribute('content',v==='dark'?'#0b0f0c':'#f6f6f2');}}catch(e){}})();`

export const metadata: Metadata = {
  metadataBase: new URL('https://openvidia.studiocentos.com'),
  title: 'OpenVidia: one local endpoint, every free NVIDIA key',
  description:
    'OpenVidia is a small local proxy that pools the free NVIDIA NIM keys behind one OpenAI-compatible endpoint, with key rotation, an endpoint breaker and per-model timeouts. Open source, MIT, written in Rust.',
  applicationName: 'OpenVidia',
  authors: [{ name: 'autcir', url: 'https://github.com/autcir' }],
  creator: 'autcir',
  publisher: 'autcir',
  robots: { index: true, follow: true },
  openGraph: {
    type: 'website',
    url: 'https://openvidia.studiocentos.com',
    siteName: 'OpenVidia',
    title: 'OpenVidia: one local endpoint, every free NVIDIA key',
    description:
      'A small local proxy that pools the free NVIDIA NIM keys behind one OpenAI-compatible endpoint. Key rotation, endpoint breaker, per-model timeouts. Rust, MIT.',
  },
  twitter: {
    card: 'summary',
    title: 'OpenVidia',
    description: 'One local endpoint, every free NVIDIA key. Rust, MIT.',
  },
}

export const viewport: Viewport = {
  width: 'device-width',
  initialScale: 1,
  themeColor: '#f6f6f2',
}

export default function RootLayout({ children }: Readonly<{ children: React.ReactNode }>) {
  return (
    <html
      lang="en"
      className={`${inter.variable} ${funnelDisplay.variable} ${plexMono.variable}`}
      suppressHydrationWarning
    >
      <head>
        <meta name="color-scheme" content="light dark" />
        <script dangerouslySetInnerHTML={{ __html: themeBootstrap }} />
      </head>
      <body>
        <a className="skip" href="#main">
          Skip to content
        </a>

        <SiteHeader />

        <main id="main">{children}</main>
      </body>
    </html>
  )
}

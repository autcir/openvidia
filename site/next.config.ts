import type { NextConfig } from 'next'

const nextConfig: NextConfig = {
  // The site is a single static page, hosted anywhere a static file can live.
  // The site is one static page and a handful of text files: no image pipeline.
  output: 'export',
}

export default nextConfig
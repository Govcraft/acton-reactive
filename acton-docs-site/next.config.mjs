import { fileURLToPath } from 'node:url'

import withMarkdoc from '@markdoc/next.js'

import withSearch from './src/markdoc/search.mjs'

const basePath = process.env.GITHUB_ACTIONS ? '/acton-reactive' : ''

/** @type {import('next').NextConfig} */
const nextConfig = {
  pageExtensions: ['js', 'jsx', 'md', 'ts', 'tsx'],
  output: 'export',
  outputFileTracingRoot: fileURLToPath(new URL('.', import.meta.url)),
  images: {
    unoptimized: true,
  },
  // Base path for GitHub Pages (repo name)
  basePath,
  env: { NEXT_PUBLIC_BASE_PATH: basePath },
  // Asset prefix for GitHub Pages
  assetPrefix: basePath,
}

export default withSearch(
  withMarkdoc({ schemaPath: './src/markdoc' })(nextConfig),
)

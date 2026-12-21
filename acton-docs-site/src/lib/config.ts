/**
 * Centralized configuration for site-wide constants
 * This ensures DRY principle by having a single source of truth
 */

export const siteConfig = {
  // A static export serves the root at index.html. A client-side prefetch
  // for the bare base path would request a file outside the Pages project.
  homeUrl: (process.env.NEXT_PUBLIC_BASE_PATH || '') + '/',

  /**
   * GitHub repository URL
   * Used in: header links, hero CTA buttons, documentation links
   */
  repositoryUrl: 'https://github.com/govcraft/acton-reactive',

  /**
   * Repository name (derived from URL)
   */
  repositoryName: 'govcraft/acton-reactive',
} as const

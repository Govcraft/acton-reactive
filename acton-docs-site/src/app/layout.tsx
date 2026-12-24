import { type Metadata } from 'next'
import { Inter } from 'next/font/google'
import localFont from 'next/font/local'
import Script from 'next/script'
import clsx from 'clsx'

import { Providers } from '@/app/providers'
import { Layout } from '@/components/Layout'
import pulse from '@/lib/pulse.json'

import '@/styles/tailwind.css'

const inter = Inter({
  subsets: ['latin'],
  display: 'swap',
  variable: '--font-inter',
})

// Use local version of Lexend so that we can use OpenType features
const lexend = localFont({
  src: '../fonts/lexend.woff2',
  display: 'swap',
  variable: '--font-lexend',
})

export const metadata: Metadata = {
  title: {
    template: '%s | Acton Reactive',
    default: 'Acton Reactive | Rust actor framework',
  },
  description:
    'Run actors and Rust futures on the Acton scheduler, connect trusted nodes and recover replicated state.',
}

export default function RootLayout({
  children,
}: {
  children: React.ReactNode
}) {
  return (
    <html
      lang="en"
      className={clsx('h-full antialiased', inter.variable, lexend.variable)}
      suppressHydrationWarning
    >
      <body className="flex min-h-full bg-white dark:bg-zinc-900">
        <Providers>
          <Layout>{children}</Layout>
        </Providers>
        {/* Counts visits in Govcraft Pulse, without cookies. */}
        <Script {...pulse} />
      </body>
    </html>
  )
}

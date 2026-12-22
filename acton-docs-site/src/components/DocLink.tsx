import Link from 'next/link'

import { DemoLink } from '@/components/DemoLink'

export function DocLink({
  href,
  children,
  ...props
}: React.ComponentPropsWithoutRef<'a'>) {
  if (href?.startsWith('/demos/')) {
    return (
      <DemoLink href={href} {...props}>
        {children}
      </DemoLink>
    )
  }
  // Internal links must go through next/link so the production basePath
  // (/acton-reactive on GitHub Pages) is applied; a raw <a> escapes it and 404s.
  if (href?.startsWith('/')) {
    return (
      <Link href={href} {...props}>
        {children}
      </Link>
    )
  }
  return (
    <a href={href} {...props}>
      {children}
    </a>
  )
}

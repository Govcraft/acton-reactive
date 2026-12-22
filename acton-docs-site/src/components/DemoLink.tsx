import { buttonStyles } from '@/components/Button'

const basePath = process.env.NEXT_PUBLIC_BASE_PATH ?? ''

/**
 * A link to a demo. Each demo is a document of its own in `public/demos`, so
 * the browser has to load it. `next/link` only knows the pages of this site.
 */
export function DemoLink({
  href,
  ...props
}: React.ComponentPropsWithoutRef<'a'> & { href: string }) {
  return <a href={basePath + href} {...props} />
}

/** A picture of a demo that opens it in the whole window. */
export function Demo({
  name,
  title,
  alt,
}: {
  name: string
  title: string
  alt: string
}) {
  let href = `/demos/${name}/index.html`

  return (
    <figure className="not-prose my-8">
      <DemoLink
        href={href}
        tabIndex={-1}
        className="block overflow-hidden rounded-xl bg-black"
      >
        {/* eslint-disable-next-line @next/next/no-img-element */}
        <img
          src={`${basePath}/images/${name}.webp`}
          alt={alt}
          width={1440}
          height={900}
          className="h-auto w-full"
        />
      </DemoLink>
      <figcaption className="mt-5">
        <DemoLink href={href} className={buttonStyles.primary}>
          Open {title}
        </DemoLink>
      </figcaption>
    </figure>
  )
}

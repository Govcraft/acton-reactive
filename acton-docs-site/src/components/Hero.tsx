'use client'

import { Fragment, useState } from 'react'
import Image from 'next/image'
import clsx from 'clsx'
import { Highlight } from 'prism-react-renderer'

import { VERSION } from '@/lib/version'
import { Button } from '@/components/Button'
import { HeroBackground } from '@/components/HeroBackground'
import blurPinkImage from '@/images/blur-cyan.png'
import blurPurpleImage from '@/images/blur-indigo.png'

const example = `use acton_reactive::prelude::*;

#[acton_actor]
struct Counter { count: u32 }

#[acton_message]
struct Increment(u32);

#[acton_main]
async fn main() {
    let mut app = ActonApp::launch_async().await;
    let mut actor = app.new_actor::<Counter>();
    actor.mutate_on_sync::<Increment>(|actor, ctx| {
        actor.model.count += ctx.message().0;
        println!("{}", actor.model.count);
    });
    let handle = actor.start().await;
    handle.send(Increment(1)).await;
    app.shutdown_all().await.unwrap();
}`

const files = [
  { name: 'main.rs', language: 'rust', code: example },
  {
    name: 'Cargo.toml',
    language: 'toml',
    code: `[dependencies]
acton-reactive = "${VERSION}"`,
  },
]

function TrafficLightsIcon(props: React.ComponentPropsWithoutRef<'svg'>) {
  return (
    <svg aria-hidden="true" viewBox="0 0 42 10" fill="none" {...props}>
      <circle cx="5" cy="5" r="4.5" />
      <circle cx="21" cy="5" r="4.5" />
      <circle cx="37" cy="5" r="4.5" />
    </svg>
  )
}

export function Hero() {
  const [selected, setSelected] = useState(0)
  const { language, code } = files[selected]

  return (
    <div className="overflow-hidden bg-zinc-900 dark:-mt-19 dark:-mb-32 dark:pt-19 dark:pb-32">
      <div className="py-16 sm:px-2 lg:relative lg:px-0 lg:py-20">
        <div className="mx-auto grid max-w-2xl grid-cols-1 items-center gap-x-8 gap-y-16 px-4 lg:max-w-8xl lg:grid-cols-2 lg:px-8 xl:gap-x-16 xl:px-12">
          <div className="relative z-10 md:text-center lg:text-left">
            <Image
              className="absolute right-full bottom-full -mr-72 -mb-56 opacity-50 hue-rotate-[20deg] saturate-150"
              src={blurPinkImage}
              alt=""
              width={530}
              height={530}
              unoptimized
              priority
            />
            <div className="relative">
              <p className="inline bg-linear-to-r from-orange-200 via-amber-400 to-orange-200 bg-clip-text font-display text-5xl tracking-tight text-transparent">
                Reactive actors for Rust.
              </p>
              <p className="mt-3 text-2xl tracking-tight text-zinc-400">
                Run typed actors and Rust futures on Acton’s scheduler.
                Start on one machine, connect nodes, or use fixed storage on a device.
              </p>
              <div className="mt-8 flex gap-4 md:justify-center lg:justify-start">
                <Button href="/docs/quick-start/installation">Get started</Button>
                <Button
                  href="https://github.com/GovCraft/acton-reactive"
                  variant="secondary"
                >
                  View on GitHub
                </Button>
              </div>
            </div>
          </div>
          <div className="relative lg:static xl:pl-10">
            <div className="absolute inset-x-[-50vw] -top-32 -bottom-48 mask-[linear-gradient(transparent,white,white)] lg:-top-32 lg:right-0 lg:-bottom-32 lg:left-[calc(50%+14rem)] lg:mask-none dark:mask-[linear-gradient(transparent,white,transparent)] lg:dark:mask-[linear-gradient(white,white,transparent)]">
              <HeroBackground className="absolute top-1/2 left-1/2 -tranzinc-x-1/2 -tranzinc-y-1/2 lg:left-0 lg:tranzinc-x-0 lg:tranzinc-y-[-60%]" />
            </div>
            <div className="relative">
              <Image
                className="absolute -top-64 -right-64 hue-rotate-[20deg] saturate-150"
                src={blurPinkImage}
                alt=""
                width={530}
                height={530}
                unoptimized
                priority
              />
              <Image
                className="absolute -right-44 -bottom-40 hue-rotate-[20deg] saturate-150"
                src={blurPurpleImage}
                alt=""
                width={567}
                height={567}
                unoptimized
                priority
              />
              <div className="absolute inset-0 rounded-2xl bg-linear-to-tr from-amber-300 via-amber-300/70 to-yellow-300 opacity-10 blur-lg" />
              <div className="absolute inset-0 rounded-2xl bg-linear-to-tr from-amber-300 via-amber-300/70 to-yellow-300 opacity-10" />
              <div className="relative rounded-2xl bg-[#18181B]/80 ring-1 ring-white/10 backdrop-blur-sm">
                <div className="absolute -top-px right-11 left-20 h-px bg-linear-to-r from-amber-300/0 via-amber-300/70 to-amber-300/0" />
                <div className="absolute right-20 -bottom-px left-11 h-px bg-linear-to-r from-yellow-400/0 via-yellow-400 to-yellow-400/0" />
                <div className="pt-4 pl-4">
                  <TrafficLightsIcon className="h-2.5 w-auto stroke-zinc-500/30" />
                  <div className="mt-4 flex space-x-2 text-xs">
                    {files.map((file, index) => (
                      <button
                        key={file.name}
                        type="button"
                        aria-pressed={selected === index}
                        onClick={() => setSelected(index)}
                        className={clsx(
                          'flex h-7 cursor-pointer rounded-full focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-amber-300',
                          selected === index
                            ? 'bg-linear-to-r from-amber-400/30 via-amber-400 to-amber-400/30 p-px font-medium text-amber-300'
                            : 'text-zinc-400 hover:text-white',
                        )}
                      >
                        <span
                          className={clsx(
                            'flex items-center rounded-full px-2.5',
                            selected === index && 'bg-zinc-800',
                          )}
                        >
                          {file.name}
                        </span>
                      </button>
                    ))}
                  </div>
                  <div className="mt-6 flex min-h-[27rem] items-start px-1 text-sm">
                    <div
                      aria-hidden="true"
                      className="border-r border-zinc-300/5 pr-4 font-mono text-zinc-600 select-none"
                    >
                      {Array.from({
                        length: code.split('\n').length,
                      }).map((_, index) => (
                        <Fragment key={index}>
                          {(index + 1).toString().padStart(2, '0')}
                          <br />
                        </Fragment>
                      ))}
                    </div>
                    <Highlight
                      code={code}
                      language={language}
                      theme={{ plain: {}, styles: [] }}
                    >
                      {({
                        className,
                        style,
                        tokens,
                        getLineProps,
                        getTokenProps,
                      }) => (
                        <pre
                          className={clsx(
                            className,
                            'flex overflow-x-auto pb-6',
                          )}
                          style={style}
                        >
                          <code className="px-4">
                            {tokens.map((line, lineIndex) => (
                              <div key={lineIndex} {...getLineProps({ line })}>
                                {line.map((token, tokenIndex) => (
                                  <span
                                    key={tokenIndex}
                                    {...getTokenProps({ token })}
                                  />
                                ))}
                              </div>
                            ))}
                          </code>
                        </pre>
                      )}
                    </Highlight>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}

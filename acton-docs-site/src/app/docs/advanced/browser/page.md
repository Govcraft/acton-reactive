---
title: Browser and Node
nextjs:
  metadata:
    title: Browser and Node
    description: Run managed actors on wasm32-unknown-unknown, driven by the JavaScript event loop.
---

Run managed actors inside a browser page or a Node process. The
`acton-web` crate drives Acton's runtime from the JavaScript event loop in
short turns, so the page's one thread never waits.

This page is about Acton running *inside* WebAssembly. To deploy a Wasm
module *to* native Acton workers, see [Wasm actors](/docs/distributed/wasm-actors).

## Add the dependencies

Build for `wasm32-unknown-unknown`. The `web` feature takes the monotonic
clock and the randomness for actor identifiers from JavaScript. It changes
nothing on other targets.

```toml
[dependencies]
acton-reactive = { version = "11.1.0", default-features = false, features = ["web"] }
acton-web = "11.1.0"
wasm-bindgen = "0.2"
```

## Start the application

Pass the async entry point to `acton_web::spawn`. It connects the runtime
to the event loop and returns at once.

```rust
use acton_reactive::prelude::*;
use std::time::Duration;
use wasm_bindgen::prelude::*;

#[acton_actor]
struct Counter {
    count: u32,
}

#[acton_message]
struct Increment;

#[wasm_bindgen(start)]
fn main() {
    drop(acton_web::spawn(async {
        let mut app = ActonApp::launch_async().await;
        let mut counter = app.new_actor::<Counter>();
        counter.mutate_on::<Increment>(|actor, _| {
            actor.model.count += 1;
            Reply::ready()
        });
        let counter = counter.start().await;

        counter.send(Increment).await;
        let later = counter.send_after(Increment, Duration::from_millis(250));
        later.outcome().await;
        app.shutdown_all().await.expect("actors stop cleanly");
    }));
}
```

Supervision, the broker, requests, `send_after`, `send_every` and
timeouts behave as they do natively. Do not use `#[acton_main]` or
`runtime::block_on` for work that has to wait. They block the calling
thread, and `block_on` panics with a message that says so.

## Talk to actors from JavaScript callbacks

Every Acton task must be `Send`, and a `JsValue` is not. Keep DOM and
`fetch` work in an event listener or in a future run by
`wasm_bindgen_futures::spawn_local`. Exchange messages with the actors
through their handles. Sends, requests and Acton timers work there, and
each one wakes the runtime.

```rust
use acton_reactive::prelude::*;
use acton_reactive::runtime::time::sleep;
use std::time::Duration;

#[acton_message]
struct Clicked;

async fn on_click(counter: ActorHandle) {
    counter.send(Clicked).await;
    sleep(Duration::from_millis(100)).await;
}
```

Call `acton_web::start()` once before such a future runs if the
application never calls `acton_web::spawn`.

## How turns are scheduled

| Event | What the adapter does |
| --- | --- |
| A message, spawn or wake arrives between turns | Queues one turn with `queueMicrotask`. |
| Tasks are still ready after 8 ms of turns | Yields with `setTimeout(0)`, then continues. |
| Nothing is ready and a timer is armed | Sets one `setTimeout` for the earliest deadline. |
| A callback arms an earlier timer | Queues a turn, which moves the timeout forward. |
| Nothing is ready and no timer is armed | Schedules nothing until the next wake. |

The adapter drives the process-wide runtime. To host a runtime of your
own on another event loop, call `Runtime::turn` from the loop and
schedule the next call from `Runtime::on_wake`.

## Know the limits

| Limit | What to do |
| --- | --- |
| A panic aborts the whole module, because WebAssembly builds do not unwind. A supervisor never sees it. | Return errors from handlers. |
| Tasks, messages and actor state must be `Send`. | Keep `JsValue` in JavaScript-owned futures. |
| The standard `Instant::now()` panics on this target. | Use `acton_reactive::runtime::time::Instant`. |
| `ipc`, `distributed`, `ordered`, `crdt`, `fleet` and `wasm` need sockets and do not build. | Bridge to a native node from JavaScript. |
| Browsers clamp nested `setTimeout` calls to about 4 ms. | Expect a busy runtime to run in 8 ms slices with short gaps. |

## Watch a system run

Three demos run in this site, with every actor in your browser:

- In [Starburst](/docs/demos/starburst) every star of a night sky is an
  actor. Up to 500,000 of them share as many as twelve Web Workers, each
  with a runtime of its own.
- In [Noctiluca](/docs/demos/noctiluca) every speck of a glowing sea is an
  actor. A million of them drift for as long as the page is open, and hear
  only of what changes their way.
- In [Regrowth](/docs/demos/regrowth) every cell of a living tissue is an
  actor. Hurt one to see which others its supervisor restarts.

## Test in Node

`wasm-pack` installs a test runner that matches the `wasm-bindgen`
version in the lockfile.

```shell
wasm-pack test --node acton-web
```

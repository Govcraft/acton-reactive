# acton-web

Run Acton actors in a browser page or in Node. This crate drives Acton's
runtime from the JavaScript event loop in short turns, so the page's one
thread never waits. Native applications do not need it.

## Start an application

Build for `wasm32-unknown-unknown`. Enable the `web` feature of
`acton-reactive`, which takes the clock and the randomness for actor
identifiers from JavaScript.

```toml
[dependencies]
acton-reactive = { version = "12.0.1", default-features = false, features = ["web"] }
acton-web = "12.0.1"
wasm-bindgen = "0.2"
```

Pass the application's async entry point to `acton_web::spawn`. It
connects the runtime to the event loop and returns at once.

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
        // Timers fire from turns scheduled with `setTimeout`.
        let later = counter.send_after(Increment, Duration::from_millis(250));
        later.outcome().await;
        app.shutdown_all().await.expect("actors stop cleanly");
    }));
}
```

Do not use `#[acton_main]`, `ActonApp::launch` or `runtime::block_on`
for work that has to wait. They block the calling thread, which a page
does not allow. `block_on` panics with a message that says so.

## Talk to actors from JavaScript callbacks

Every Acton task must be `Send`, and a `JsValue` is not. Keep DOM and
`fetch` work in a future run by `wasm_bindgen_futures::spawn_local`, or
in an event listener, and exchange messages with the actors through
their handles. Handles, requests and Acton timers work there too.

```rust
use acton_reactive::prelude::*;
use acton_reactive::runtime::time::sleep;
use std::time::Duration;

#[acton_message]
struct Clicked;

async fn on_click(counter: ActorHandle) {
    // This future belongs to JavaScript. Sending still wakes the actor.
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
| Tasks are still ready after 8 ms of turns | Yields with a `MessageChannel`, or with `setImmediate` in Node, then continues. |
| Nothing is ready and a timer is armed | Sets one `setTimeout` for the earliest deadline. |
| A callback arms an earlier timer | Queues a turn, which moves the timeout forward. |
| Nothing is ready and no timer is armed | Schedules nothing until the next wake. |

The adapter drives the process-wide runtime, which is the one
`runtime::spawn` and actor handles use outside a turn. A runtime built
with `runtime::Builder` is not driven. Call its `turn` and `on_wake`
yourself to host one.

## Limits

- A panic aborts the whole module. WebAssembly builds do not unwind, so
  `catch-handler-panics` cannot isolate a handler and a supervisor never
  sees the failure. Return errors from handlers instead.
- Tasks, messages and actor state must be `Send`.
- Use `acton_reactive::runtime::time::Instant` for deadlines. The
  standard `Instant::now()` panics on this target.
- The `ipc`, `distributed`, `ordered`, `crdt`, `fleet` and `wasm`
  features need sockets and do not build for this target.
- A workload that never goes idle runs in 8 ms slices, and rendering and
  input run between them. It leaves little room for heavy drawing on the
  same thread. Start the actors in a Web Worker then: the adapter works
  the same there.

## See it in a browser

[Starburst](../demos/starburst/README.md) is a night sky in which every
star is a supervised actor. The stars pull on each other with messages,
gather into clusters that supervise them, and start again after a
supernova.

```shell
make starburst
```

[Noctiluca](../demos/noctiluca/README.md) is a glowing sea in which every
speck is an actor. A million of them stay in one tab and handle millions
of messages a second.

```shell
make noctiluca
```

[Regrowth](../demos/regrowth/README.md) shows the three supervision
strategies as living tissue. Hurt a cell and see whether it alone, the
whole group, or everything beyond it is started again.

```shell
make regrowth
```

## Test in Node

The tests run the actors on Node's event loop. `wasm-pack` installs the
matching test runner.

```shell
wasm-pack test --node acton-web
cargo nextest run --locked -p acton-web
```

The second command checks the scheduling decisions natively.

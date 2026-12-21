# Acton Reactive

Run `cargo add acton-reactive@11` to get started. For tests, run
`cargo add --dev acton_test@11`. Upgrading from v10? Read the
[migration guide](https://govcraft.github.io/acton-reactive/docs/reference/migration-guide).

Acton 11 runs managed actors and ordinary Rust futures on its own scheduler.
The prelude provides `#[acton_main]`, `runtime`, actor types and message macros.

```rust
use acton_reactive::prelude::*;

#[acton_actor]
struct Counter { count: u32 }

#[acton_message]
struct Increment;

#[acton_main]
async fn main() {
    let mut app = ActonApp::launch_async().await;
    let mut actor = app.new_actor::<Counter>();
    actor.mutate_on_sync::<Increment>(|actor, _| actor.model.count += 1);
    let handle = actor.start().await;
    handle.send(Increment).await;
    app.shutdown_all().await.unwrap();
}
```

The default pool uses the available parallelism. Use
`#[acton_main(flavor = "current_thread")]` for a single driver or
`#[acton_main(worker_threads = 4)]` to choose a pool size.
The [supervised thermometer](https://github.com/Govcraft/acton-reactive/blob/main/acton-reactive/examples/standalone_managed/main.rs)
shows typed requests, timers, supervision and shutdown in one application.

## Features

- `catch-handler-panics` isolates panicking handlers by default.
- `ipc` adds Unix socket messaging, subscriptions and streaming.
  `ipc-messagepack` also enables MessagePack.
- `distributed` adds authenticated nodes, peer discovery, explicit
  `agent://` exports and typed remote sends and requests.
- `ordered` adds majority commits, deterministic replay, durable client
  inboxes and replicated outboxes. `crdt` lets actors accept and merge
  offline writes. `durable` enables both. Built-in journals require Unix.
- `fleet` adds distributed supervision, placement and native checkpoints.
  `wasm` also supports deploying and recovering a Wasm module.
- `web` runs managed actors on `wasm32-unknown-unknown` in a browser or
  Node. It reads the clock and the randomness for actor identifiers from
  JavaScript. Add the `acton-web` crate to drive the runtime from the
  event loop. Take `Instant` from `acton_reactive::runtime::time` there.
- `portable` exposes typed actors under `acton_reactive::portable`.
  With `distributed`, `DeviceGateway` grants a device specific operations
  by agent URI. With `ordered`, register durable delivery to recover
  committed replies across primary and gateway changes.

Managed actors also run in a WebAssembly module built for `wasm32-wasip1`,
with the default features or `portable`. The module has no threads, so
the caller of `#[acton_main]` or `block_on` polls every actor and timer.
A handler panic stops the whole module there. `ipc`, `distributed` and
the features built on them need a native host.

Managed actors require `std`. Use `acton-core` directly for `no_std`
applications. Applications using Tokio-specific I/O can install
`acton_tokio::TokioContext` on an Acton runtime builder. See the
[architecture and release checks](https://github.com/Govcraft/acton-reactive/blob/main/acton-executor/ARCHITECTURE.md)
for storage, scheduler and integration choices.

See the [distributed examples](https://github.com/Govcraft/acton-reactive/tree/main/acton-reactive/examples)
and [ESP32 monitor](https://github.com/Govcraft/acton-reactive/tree/main/devices/monitor).
The [Acton skill](https://github.com/Govcraft/acton-reactive/tree/main/skills/acton-reactive)
ships in this crate under `skills/acton-reactive`.

Licensed under Apache-2.0 or MIT.

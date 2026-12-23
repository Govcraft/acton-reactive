# Acton Reactive

[![Crates.io](https://img.shields.io/crates/v/acton-reactive.svg)](https://crates.io/crates/acton-reactive)
[![Documentation](https://img.shields.io/badge/docs.rs-acton--reactive-blue)](https://docs.rs/acton-reactive)
[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue)](LICENSE-MIT)

Acton runs actors and ordinary Rust futures on its own scheduler. Give an
actor a message handler and send work through a handle. Each actor owns
its state and can supervise other actors.

```rust
use acton_reactive::prelude::*;

#[acton_actor]
struct Counter { count: u32 }

#[acton_message]
struct Increment;

#[acton_main]
async fn main() {
    let mut app = ActonApp::launch_async().await;
    let mut counter = app.new_actor::<Counter>();
    counter.mutate_on_sync::<Increment>(|actor, _| {
        actor.model.count += 1;
        println!("Count: {}", actor.model.count);
    });
    let handle = counter.start().await;
    handle.send(Increment).await;
    app.shutdown_all().await.unwrap();
}
```

## Try Acton 12

Run `cargo add acton-reactive@12` in your project. For actor tests, add
`cargo add --dev acton_test@12`.

Run these examples from the Acton workspace root.
The first supervises a sensor, schedules a reading and asks for the peak.
The second runs two actors and a client twice with the same fixed storage.

```sh
cargo run --locked -p acton-reactive --example standalone_managed
cargo run --locked -p acton-core --no-default-features --example standalone
```

Upgrading an application? See the [migration guide](https://govcraft.github.io/acton-reactive/docs/reference/migration-guide)
for each version. Version 12 changes supervisors and actor handles.

The [Acton skill](skills/acton-reactive/SKILL.md) ships in the crate under
`skills/acton-reactive`. You can also [download the 12.0.0 skill](https://github.com/Govcraft/acton-reactive/releases/download/acton-reactive-v12.0.0/acton-reactive-12.0.0.skill)
from the GitHub release.

## Choose a scheduler

| Application | Crate | Execution |
| --- | --- | --- |
| Managed actors | [acton-reactive](acton-reactive/README.md) | `#[acton_main]` runs a worker pool. Use `flavor = "current_thread"` for one thread. |
| Portable actors | [acton-core](acton-core/README.md) | Typed mailboxes, lifecycle hooks and request/reply work without `std` or an allocator. |
| Independent futures | [acton-executor](acton-executor/README.md) | `Scheduler<N>` runs borrowed tasks in fixed storage. The `std` feature adds owned tasks, clocks and a worker pool. |

The prelude exposes `runtime` for starting tasks, waiting on deadlines and
communicating over channels. Managed actors support concurrent reads,
sequential writes, supervision, subscriptions and scheduled messages. An
actor yields after 64 consecutive ready turns by default. Adjust this with
`ActorConfig::with_turn_budget` and measure the result with
`cargo run --release -p acton-reactive --example turn_budget`.

Enable `ipc` for Unix domain sockets and `ipc-messagepack` for MessagePack.
The `portable` feature exposes the [portable API](acton-reactive/tests/portable_tests.rs)
to managed applications. The [addressing example](acton-core/examples/addressed/main.rs)
maps a public agent URI and a local ERN to a live portable mailbox.

## Call a host actor from a microcontroller

Since 11.1, a device can use `acton_core::routing::ActorRef` to ask the same
question through a local mailbox or an authenticated gateway. The
[ESP32 monitor](devices/monitor/README.md) moves a temperature check to
the gateway when connected and keeps checking locally during an outage.
Build the matching firmware and gateway together.

For a mutation, save the command with `DurableRef` before sending it.
An ordered actor can recover the committed reply even if both the gateway
and the primary change. See the [device delivery test](acton-reactive/tests/device_durable_tests.rs)
and [outbox guide](acton-docs-site/src/app/docs/distributed/transactions/page.md).

## Connect actors on different machines

Give an actor an explicit `agent://` address, authenticate the peers and
grant access to its typed operations. A remote actor handle can send a
message or ask for a reply inside a local handler. Start with the
[two-host counter](acton-docs-site/src/app/docs/distributed/connecting-nodes/page.md).
The examples below run on loopback from the repository root.

```sh
cargo run --locked -p acton-reactive --features distributed --example distributed_counter
cargo run --locked -p acton-reactive --features ordered --example ordered_failover
cargo run --locked -p acton-reactive --features crdt --example offline_counter
cargo run --locked -p acton-reactive --features wasm --example mobile_counter
```

| Requirement | Feature and guide |
| --- | --- |
| Discover peers and authorize operations | [`distributed`](acton-docs-site/src/app/docs/distributed/connecting-nodes/page.md) |
| Agree on ordered updates or merge offline writes | [`ordered` or `crdt`](acton-docs-site/src/app/docs/distributed/durable-actors/page.md), or `durable` for both |
| Recover queued requests and outgoing commands | [`ordered` inbox and outbox](acton-docs-site/src/app/docs/distributed/transactions/page.md) |
| Move an actor and its checkpoint to another worker | [`fleet`](acton-docs-site/src/app/docs/distributed/placement/page.md) |
| Deploy and recover Wasm behavior with state | [`wasm`](acton-docs-site/src/app/docs/distributed/wasm-actors/page.md) |
| Control a device through a gateway | [Device links](acton-docs-site/src/app/docs/distributed/device-links/page.md) and the [ESP32 monitor](devices/monitor/README.md) |

Built-in journals require Unix. Run `make check-distributed` for the
replication and placement tests. `make check-edge` exercises the monitor
on the host. `make emulate-esp32c6` boots the firmware in esp-emu.

## Run inside a WASI module

Managed actors, timers and supervision also run on `wasm32-wasip1` with
no source changes. The module has no threads, so the thread that enters
`#[acton_main]` or `block_on` polls every actor. See the
[installation guide](acton-docs-site/src/app/docs/quick-start/installation/page.md)
for the limits. `make check-wasi` runs the supervised thermometer in
wasmtime. For a browser page, which must never block its thread, see
[Browser and Node](acton-docs-site/src/app/docs/advanced/browser/page.md).

## Integrate with an existing application

Portable actor futures run on any executor that can poll them. Only add an
adapter when you need its specific integration.

- [acton-tokio](acton-tokio/README.md) accepts a Tokio bounded receiver or
  enters an existing Tokio I/O context on Acton workers.
- [acton-embassy](acton-embassy/README.md) borrows a fixed-capacity
  `embassy-sync` channel without allocating.
- [acton-web](acton-web/README.md) drives managed actors from the
  JavaScript event loop in a browser or Node. Enable the `web` feature
  of `acton-reactive` with it. To watch thousands of supervised actors
  run in one tab, start the [sky of stars](demos/starburst/README.md)
  with `make starburst`. For a million that stay busy, start the
  [glowing sea](demos/noctiluca/README.md) with `make noctiluca`. To see
  what each supervision strategy restarts, start the
  [three tissues](demos/regrowth/README.md) with `make regrowth`.

No adapter is a dependency of the three crates above, even with all
features enabled. See the [execution architecture](acton-executor/ARCHITECTURE.md)
for the ownership and shutdown rules. Run `make check-scheduler` to verify
both schedulers and a fresh application with only `acton-reactive`.

## Measure completed work

Run `cargo bench --locked -p acton-reactive --bench scheduler` for the
current checkout. The [Criterion comparison](scripts/criterion/README.md)
runs the same workloads on v10 with Tokio and the checkout with Acton. It reports
time per completed operation on a single thread and a four-worker pool.
Use `--min-improvement 10` to check for at least 10% lower median time on
each workload and flag any slower pair.

## Getting Started

This greeter handles two writes before it reads the total.

```rust
use acton_reactive::prelude::*;

// Define actor state with the macro
#[acton_actor]
struct Greeter {
    greet_count: usize,
}

// Define messages with the macro
#[acton_message]
struct Greet { name: String }

#[acton_message]
struct GetCount;

#[acton_main]
async fn main() {
    // Launch the runtime
    let mut app = ActonApp::launch_async().await;

    // Create and configure the actor
    let mut greeter = app.new_actor::<Greeter>();

    greeter
        // mutate_on: for handlers that modify state (runs sequentially)
        .mutate_on::<Greet>(|actor, envelope| {
            actor.model.greet_count += 1;
            println!("Hello, {}! (greeting #{})",
                envelope.message().name,
                actor.model.greet_count);
            Reply::ready()
        })
        // act_on: for read-only handlers (can run concurrently)
        .act_on::<GetCount>(|actor, _| {
            println!("Total greetings: {}", actor.model.greet_count);
            Reply::ready()
        });

    // Start the actor and get a handle for sending messages
    let handle = greeter.start().await;

    // Send messages
    handle.send(Greet { name: "World".into() }).await;
    handle.send(Greet { name: "Rust".into() }).await;
    handle.send(GetCount).await;

    // Clean shutdown
    app.shutdown_all().await.expect("shutdown failed");
}
```

The program prints the following lines.

```text
Hello, World! (greeting #1)
Hello, Rust! (greeting #2)
Total greetings: 2
```

---

## Core Concepts

| Concept | Description |
|---------|-------------|
| **Actor** | A struct decorated with `#[acton_actor]` that holds state (`model`) and responds to messages |
| **Message** | A struct decorated with `#[acton_message]` that actors send to communicate |
| **Handler** | Code that runs when an actor receives a specific message type |
| **Handle** | A lightweight, cloneable reference used to send messages to an actor |
| **Actor system** | `ActonApp::launch_async()` starts the broker and creates the actor registry. |
| **Runtime** | `runtime::Runtime` schedules tasks and drives actor futures. |

### Handler Types

- `mutate_on<M>` gives the handler mutable access to `actor.model`. The actor waits for the handler's future before taking the next message.
- `act_on<M>` gives shared access. The actor can poll several read-only futures concurrently. It drains them before the next mutation.

---

## When to Use Acton

**Good fit:**
- Stateful services with complex internal logic
- Event-driven systems with clear component boundaries
- Applications modeling entities (users, sessions, devices, game objects)
- Systems needing fault isolation between components

**Consider alternatives:**
- Pure computation without state → async functions
- Simple shared counters → `Arc<AtomicUsize>`
- Request-response without state → direct function calls

---

## Learn More

- [Read the documentation](https://govcraft.github.io/acton-reactive/)
- [Browse the API reference](https://docs.rs/acton-reactive)
- [Run the examples](acton-reactive/examples/)
- [Configure timeouts, limits and tracing](https://govcraft.github.io/acton-reactive/docs/configuration)

---

## Contributing

Open an issue to discuss changes, then submit a pull request.
Maintainers can follow the [release guide](RELEASING.md) for package checks,
signed tags and trusted publishing.

---

## Sponsor

I run Govcraft on my own, without corporate backing or investors. If this project helps you, [sponsoring](https://github.com/sponsors/Govcraft) keeps the work going.

[![Sponsor on GitHub](https://img.shields.io/badge/Sponsor-%E2%9D%A4-%23db61a2?logo=GitHub)](https://github.com/sponsors/Govcraft)

---

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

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

## Try Acton 11

This checkout targets v11. Run these examples from the workspace root.
The first supervises a sensor, schedules a reading and asks for the peak.
The second runs two actors and a client twice with the same fixed storage.

```sh
cargo run --locked -p acton-reactive --example standalone_managed
cargo run --locked -p acton-core --no-default-features --example standalone
```

To try the unreleased code in another project, run
`cargo add --path /path/to/acton-reactive/acton-reactive` from that project.
See the [v10 to v11 migration guide](acton-docs-site/src/app/docs/reference/migration-guide/page.md)
for changes to the runtime, test harness and IPC.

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

## Integrate with an existing application

Portable actor futures run on any executor that can poll them. Only add an
adapter when you need its specific integration.

- [acton-tokio](acton-tokio/README.md) accepts a Tokio bounded receiver or
  enters an existing Tokio I/O context on Acton workers.
- [acton-embassy](acton-embassy/README.md) borrows a fixed-capacity
  `embassy-sync` channel without allocating.

Neither adapter is a dependency of the three crates above, even with all
features enabled. See the [execution architecture](acton-executor/ARCHITECTURE.md)
for the ownership and shutdown rules. Run `make check-scheduler` to verify
both schedulers and a fresh application with only `acton-reactive`.

## Getting Started

Here's a complete example showing the core patterns:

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

- **`mutate_on<M>`** — Use when the handler needs to modify `actor.model`. Runs sequentially to ensure state consistency.
- **`act_on<M>`** — Use for read-only operations on `actor.model`. Can run concurrently for better performance.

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

- **[Documentation Site](https://govcraft.github.io/acton-reactive/)** — Guides, tutorials, and reference
- **[API Documentation](https://docs.rs/acton-reactive)** — Complete reference
- **[Examples](acton-reactive/examples/)** — Working code for common patterns
- **[Configuration Guide](https://govcraft.github.io/acton-reactive/docs/configuration)** — Customize timeouts, limits, and tracing

---

## Contributing

Contributions welcome! Open an issue to discuss changes, then submit a pull request.

---

## Sponsor

Govcraft is a one-person shop—no corporate backing, no investors, just me building useful tools. If this project helps you, [sponsoring](https://github.com/sponsors/Govcraft) keeps the work going.

[![Sponsor on GitHub](https://img.shields.io/badge/Sponsor-%E2%9D%A4-%23db61a2?logo=GitHub)](https://github.com/sponsors/Govcraft)

---

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

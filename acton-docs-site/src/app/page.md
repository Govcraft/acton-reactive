---
title: Getting started
nextjs:
  metadata:
    title: Acton Reactive | Actors and futures in Rust
    description: Run typed actors on Acton's scheduler, connect trusted peers, and replicate state or work offline.
---

Acton 11 runs actors and ordinary Rust futures on its own scheduler. {% .lead %}

Each actor owns its state and communicates through messages. Run managed
actors on a worker pool or a single thread. Use `acton-core` and the
fixed-capacity scheduler on devices without a heap.

Start with the [execution model](/docs/core-concepts/the-actor-system).
[Connect nodes](/docs/distributed/connecting-nodes) to send typed messages
between machines. Choose a [durability policy](/docs/distributed/durable-actors)
for replicated state and [commit outgoing messages](/docs/distributed/transactions)
with the state change.

[Place an actor](/docs/distributed/placement) on an eligible worker,
[deploy a Wasm module](/docs/distributed/wasm-actors), or run the
[ESP32 Wi-Fi monitor](/docs/distributed/esp32-monitor) through a gateway.

See it work before you install it. Hurt a cell in
[Regrowth](/docs/demos/regrowth) to watch supervisors restart actors. Fill a
sky with up to 500,000 of them in [Starburst](/docs/demos/starburst), or stir a
sea of a million in [Noctiluca](/docs/demos/noctiluca). All three run in your
browser.

{% quick-links %}

{% quick-link title="Quick Start" icon="installation" href="/docs/quick-start/installation" description="Get running in 5 minutes." /%}

{% quick-link title="Core Concepts" icon="presets" href="/docs/core-concepts/what-are-actors" description="Understand actors, messages, and handlers." /%}

{% quick-link title="Building Apps" icon="plugins" href="/docs/building-apps/parent-child-actors" description="Practical patterns for real applications." /%}

{% quick-link title="API Reference" icon="theming" href="/docs/reference/api-overview" description="Quick reference for types and traits." /%}

{% /quick-links %}

---

## Choose your path

{% callout type="note" title="New to concurrent programming?" %}
Start with [What are Actors?](/docs/core-concepts/what-are-actors) to understand the concepts, then work through the [Quick Start](/docs/quick-start/installation).
{% /callout %}

{% callout type="note" title="Experienced with actors?" %}
Jump straight to [Installation](/docs/quick-start/installation) and [Your First Actor](/docs/quick-start/your-first-actor). Check the [Cheatsheet](/docs/reference/cheatsheet) for quick patterns.
{% /callout %}

---

## Let one actor own each piece of state

A handler gets access to the actor’s model for one turn. Other actors send
messages through a handle. Serializing mutations keeps two requests from
updating the same counter at once. Read-only handlers can overlap when
their work is independent.

## Run a counter

```rust
use acton_reactive::prelude::*;

#[acton_actor]
struct Counter { count: i32 }

#[acton_message]
struct Increment;

#[acton_main]
async fn main() {
    let mut app = ActonApp::launch_async().await;

    let mut counter = app.new_actor::<Counter>();
    counter.mutate_on::<Increment>(|actor, _| {
        actor.model.count += 1;
        println!("Count: {}", actor.model.count);
        Reply::ready()
    });
    let handle = counter.start().await;

    handle.send(Increment).await;
    handle.send(Increment).await;
    handle.send(Increment).await;

    app.shutdown_all().await.unwrap();
}
```

**Output:**
```text
Count: 1
Count: 2
Count: 3
```

Each message is processed in order. The actor's state is never accessed concurrently. Ready to build? Start with [Installation](/docs/quick-start/installation).

---

## Choose a handler

| If you need to... | Use this | Why |
|-------------------|----------|-----|
| **Modify** the actor's data | `mutate_on` / `mutate_on_sync` | Exclusive access, one message at a time |
| **Read** the actor's data | `act_on` / `act_on_sync` | Multiple reads can run concurrently |

Choose a `_sync` variant when a handler finishes immediately. It avoids boxing a future for each call.

```rust
// For mutations - one at a time, exclusive access
builder.mutate_on::<Increment>(|actor, _| {
    actor.model.count += 1;
    Reply::ready()
});

// For queries - can run concurrently with other reads
builder.act_on::<GetCount>(|actor, _| {
    println!("Count: {}", actor.model.count);
    Reply::ready()
});
```

{% callout type="note" title="When in doubt, use mutate_on" %}
It's safer because it processes one message at a time. Optimize to `act_on` when you're sure the handler only reads.
{% /callout %}

See [Messages & Handlers](/docs/core-concepts/messages-and-handlers) for the complete picture.

---

## Moving to Acton 11

Start a managed program with `#[acton_main]`. The runtime drives actor
turns, timers and ordinary futures. For an existing service, follow the
[migration guide](/docs/reference/migration-guide) and check your
[client libraries](/docs/advanced/integration) for runtime requirements.

## Start building now

- **[Installation](/docs/quick-start/installation)** — Add acton-reactive to your project
- **[Your First Actor](/docs/quick-start/your-first-actor)** — Hands-on tutorial with working code
- **[What are Actors?](/docs/core-concepts/what-are-actors)** — Understand the actor model
- **[Cheatsheet](/docs/reference/cheatsheet)** — Copy-paste patterns for common tasks

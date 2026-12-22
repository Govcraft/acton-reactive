---
title: FAQ
nextjs:
  metadata:
    title: FAQ
    description: Frequently asked questions about acton-reactive.
---

Frequently asked questions about `acton-reactive`.

---

## Frequently Asked Questions

### Which crate should I start with?

Use `acton-reactive` for managed actors, supervision, the broker and the
hosted scheduler. Local messages implement `Clone + Debug + Send + Sync + 'static`.
`#[acton_message]` adds the first two derives.

Use `acton-core` for typed mailboxes on devices. Add `acton-executor`
directly if you only need a scheduler for ordinary futures. See
[the actor system](/docs/core-concepts/the-actor-system) for the runtime choices.

---

### How do I send a reply back to the sender?

Use the `reply_envelope` from the message context:

```rust
actor.mutate_on::<RequestMessage>(|actor, ctx| {
    let reply = ctx.reply_envelope();
    let data = actor.model.some_data.clone();

    Reply::pending(async move {
        reply.send(ResponseMessage { data }).await;
    })
});
```

---

### How do I wait for that reply?

Use `ask`, after declaring which reply the request expects:

```rust
impl Request for RequestMessage {
    type Response = ResponseMessage;
}

let response = handle.ask(RequestMessage).await?;
```

The handler answers through its reply envelope. To wait for earlier
handler futures on this actor, send a `mutate_on` query. Two read-only
handlers can reply out of order.

A mutable handler can ask a peer that can answer independently. Asking
its own handle or waiting on a peer that needs a response from this
actor creates a circular wait. See [Request-Response](/docs/building-apps/request-response).

---

### How do I wait for a broadcast to be delivered?

`broadcast` completes when the broker has the message, not when subscribers do, and a broadcast carries no reply address for a subscriber to answer. Ask the broker:

```rust
broker.ask(FlushBroadcasts).await?;
```

That is delivery. For completion at a particular subscriber, `ask` that subscriber afterwards. `shutdown_all` flushes the broker for you before signalling anything.

---

### How do I create child actors?

Register the child with a **blueprint**, which is what lets the framework restart it:

```rust
let parent = runtime.new_supervisor::<ParentState>(SupervisionStrategy::OneForOne);
let parent_handle = parent.start().await;

let config = ActorConfig::for_supervised_child("worker", parent_handle.clone(), None)?;

let mut child = parent_handle
    .supervise_with::<ChildState, _>(&runtime, config, |actor| {
        actor.mutate_on::<Task>(handle_task);
    })
    .await?;

// Wait for a running incarnation.
child.wait_running().await?.send(Task).await;

// When parent stops, child stops automatically
```

From inside a handler, use `supervise_deferred`, which queues the start instead of awaiting it.

Any actor can start a child with `start_child(child)`. The child stops with its parent, but there is no blueprint, so **it is never restarted**.

---

### Can actors communicate across processes?

Yes! Enable the `ipc` feature and use Unix Domain Sockets:

```toml
[dependencies]
{% $dep.ipc %}
```

See [IPC setup](/docs/ipc-setup) for local processes. Across machines,
enable `distributed` and [register a peer-scoped export](/docs/distributed/connecting-nodes).
A direct export still runs on its host. To recover the actor on another
machine, use [distributed supervision](/docs/distributed/placement) with
a checkpoint and offers from eligible workers. A [Wasm deployment](/docs/distributed/wasm-actors)
also makes the binary available to a replacement worker.

### What happens to state after a crash?

A supervised blueprint starts a new incarnation. Its setup code determines
what state it loads. Use an [ordered actor](/docs/distributed/durable-actors)
for a majority-backed history or a `MergeActor` for independently
persisted changes that can converge later. Neither policy persists an
ordinary managed mailbox or guarantees an external effect happens once.
For queued requests and outgoing messages between ordered actors, see
[transactional delivery](/docs/distributed/transactions).

### Does a temporary actor stay registered forever?

A v11 root leaves the runtime when its task exits. Await `handle.stop().await?`
from outside the actor when the work is finished. Dropping a live handle
alone leaves the actor running. Idle builders unregister on drop. Use
`actor_count()` on a runtime clone to check that a series of temporary
roots returns to the starting count. See [actor lifetime](/docs/actor-lifecycle#graceful-shutdown).

---

### How should I upgrade an existing application?

Keep the Acton crates on the same major version. Read the
[migration guide](/docs/reference/migration-guide), test shutdown and
supervision under load, and check whether any client libraries need
their own I/O drivers.

---

### How do I debug message flow?

Enable tracing to see what's happening:

```rust
use tracing_subscriber;

#[acton_main]
async fn main() {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .init();

    // Your code here
}
```

You'll see messages like:
```text
DEBUG acton_reactive: Actor actor_1 received message: Increment
DEBUG acton_reactive: Handler for Increment completed
```

---

### How fast is acton-reactive?

Measure latency and throughput with your own message sizes and handler
costs. The [performance guide](/docs/advanced/performance) explains how
to measure the effect of a turn budget, concurrency limit or synchronous
handler. Include storage and network latency when testing remote operations.

---

### Can I use acton-reactive with async database clients?

Yes. Check the client's runtime requirements first. For a Tokio-based SQLx pool, install the [I/O context](/docs/advanced/integration) before connecting.

```rust
actor.mutate_on::<SaveUser>(|actor, ctx| {
    let user = ctx.message().user.clone();
    let db = actor.model.db_pool.clone();

    Reply::pending(async move {
        sqlx::query("INSERT INTO users ...")
            .bind(&user.name)
            .execute(&db)
            .await
            .expect("DB error");
    })
});
```

---

### How do I handle errors in handlers?

Use fallible handlers with `Reply::try_*` helpers:

```rust
// Immediate result (sync)
actor.try_mutate_on::<RiskyOperation>(|actor, ctx| {
    if something_bad() {
        Reply::try_err(MyError::new("something went wrong"))
    } else {
        Reply::try_ok(SuccessResult)
    }
});

// Or with async operations
actor.try_mutate_on::<RiskyOperation>(|actor, ctx| {
    Reply::try_pending(async move {
        let result = do_risky_thing().await?;
        Ok(SuccessResult { data: result })
    })
});

// Register error handler
actor.on_error::<RiskyOperation, MyError>(|actor, ctx, error| {
    println!("Error: {}", error);
    Reply::ready()
});
```

---

## Common Gotchas

### Gotcha: Borrowing `actor` in async blocks

**Problem:**

```rust
actor.mutate_on::<MyMessage>(|actor, ctx| {
    Reply::pending(async move {
        // ERROR: actor.model is borrowed in async block
        println!("{}", actor.model.value);
    })
});
```

**Solution:** Clone what you need before the async block:

```rust
actor.mutate_on::<MyMessage>(|actor, ctx| {
    let value = actor.model.value; // Clone before async

    Reply::pending(async move {
        println!("{}", value);  // Use the clone
    })
});
```

---

### Gotcha: Forgetting to await shutdown

**Problem:**

```rust
fn main() {
    let runtime = runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut app = ActonApp::launch_async().await;
        // ... do stuff
    }); // Runtime drops, actors may not finish!
}
```

**Solution:** Always await `shutdown_all`:

```rust
#[acton_main]
async fn main() {
    let mut app = ActonApp::launch_async().await;
    // ... do stuff
    app.shutdown_all().await.expect("Shutdown failed");
}
```

---

### Gotcha: Using the wrong handler type

**Problem:** Using `act_on` (read-only) when you need to mutate state:

```rust
// This won't compile!
actor.act_on::<Increment>(|actor, ctx| {
    actor.model.count += 1;  // ERROR: actor.model is immutable
    Reply::ready()
});
```

**Solution:** Use `mutate_on` for mutations:

```rust
actor.mutate_on::<Increment>(|actor, ctx| {
    actor.model.count += 1;  // Works!
    Reply::ready()
});
```

---

### Gotcha: Subscription order matters

**Problem:** Subscribing after messages are sent means you miss them:

```rust
broker.broadcast(ImportantEvent).await;  // Sent before subscription!
actor.handle().subscribe::<ImportantEvent>().await;  // Too late
```

**Solution:** Subscribe before starting, or before any broadcasts:

```rust
actor.handle().subscribe::<ImportantEvent>().await;  // Subscribe first
let handle = actor.start().await;
// Now safe to broadcast
```

---

### When does a send finish?

`send_sync` schedules a broker request on Acton. A successful return from
that helper does not prove mailbox admission. For ordinary messages, use
`handle.send(message).await`. A full mailbox can suspend the sender until
space becomes available. For confirmation from the destination, implement
`Request` and await `handle.ask(query)`.

Avoid a handler waiting on its own mailbox, directly or through a cycle of
other actors. A mutable handler must finish before the actor can take the
next message.

---

### Gotcha: Message type confusion

**Problem:** Two message types with the same name in different modules:

```rust
mod a {
    use acton_reactive::prelude::*;
    #[acton_message]
    pub struct Event { pub value: i32 }
}

mod b {
    use acton_reactive::prelude::*;
    #[acton_message]
    pub struct Event { pub data: String }  // Different type!
}

// Handler registered for a::Event
actor.mutate_on::<a::Event>(|actor, ctx| { ... });

// But sending b::Event - handler won't fire!
handle.send(b::Event { data: "test".into() }).await;
```

**Solution:** Be explicit about types, and consider unique naming:

```rust
use acton_reactive::prelude::*;

#[acton_message]
pub struct SensorEvent { pub value: i32 }

#[acton_message]
pub struct UserEvent { pub data: String }
```

---

## Performance Tips

### Tip: Use `act_on` for read-heavy workloads

If a handler only reads state and doesn't modify it, use `act_on` instead of `mutate_on`. Multiple `act_on` handlers can run concurrently:

```rust
// These can run in parallel
actor.act_on::<Query1>(|actor, ctx| { /* read-only */ });
actor.act_on::<Query2>(|actor, ctx| { /* read-only */ });
actor.act_on::<Query3>(|actor, ctx| { /* read-only */ });
```

---

### Tip: Clone data, not the whole actor

When you need data in an async block, clone just what you need:

```rust
// Good - clone only what's needed
let value = actor.model.expensive_data.clone();

Reply::pending(async move {
    use_value(value).await;
})

// Bad - cloning entire model when you only need one field
let model = actor.model.clone();

Reply::pending(async move {
    use_value(model.expensive_data).await;
})
```

---

### Tip: Adjust inbox capacity for your workload

High-throughput actors might benefit from larger inbox buffers:

```toml
# ~/.config/acton/config.toml
[limits]
actor_inbox_capacity = 1000  # Default is 512
```

---

### Tip: Use MessagePack for IPC

Enable MessagePack alongside JSON and compare the encoded size and throughput with your own messages.

```toml
[dependencies]
{% $dep.ipcMessagepack %}
```

---

## Still Stuck?

If you can't find the answer here:

1. **Check the [Examples](/docs/examples)** - They cover most common patterns
2. **Read the [API Reference](/docs/reference/api-overview)** - Every type is documented
3. **Look at the tests** in the `acton-reactive` repository - They're essentially documentation
4. **Open an issue** on [GitHub](https://github.com/govcraft/acton-reactive) - We're happy to help

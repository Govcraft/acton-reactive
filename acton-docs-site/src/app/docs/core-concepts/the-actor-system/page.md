---
title: The Actor System
nextjs:
  metadata:
    title: The Actor System
    description: How the runtime manages your actors — spawning, handles, and the broker.
---

The **scheduler** polls futures and decides when each task gets a turn.
The **actor system** owns its broker, actor registry and shutdown policy.
Several actor systems can share the same scheduler.

## Creating the Runtime

```rust
use acton_reactive::prelude::*;

#[acton_main]
async fn main() {
    let mut app = ActonApp::launch_async().await;
    let calculation = runtime::spawn(async { 21 * 2 });
    assert_eq!(calculation.await.unwrap(), 42);
    app.shutdown_all().await.unwrap();
}
```

The attribute starts an Acton worker pool. `launch_async` creates an
`ActorRuntime` on the current Acton scheduler. Actors you build through
it stay on that scheduler even when another thread starts the builder.

| Choice | When work runs |
| --- | --- |
| `#[acton_main]` | In a pool sized to available parallelism |
| `#[acton_main(worker_threads = 4)]` | In a pool with a specific worker count |
| `#[acton_main(flavor = "current_thread")]` | On the thread driving the root future |
| `ActonApp::launch()` from synchronous code | On the shared worker pool, including between calls to `runtime::block_on` |
| `ActonApp::launch_async()` on a foreign executor | On Acton's shared pool unless an Acton scheduler is already active |

A pool can make progress while the caller does other work. A current-thread
runtime only drives tasks inside `block_on`. Await task handles you depend
on. Dropping a handle detaches the task. Dropping its runtime cancels
unfinished work, so shut the actor system down first.

Managed actors use `std`. See [portable actors](/docs/configuration)
for heap-free scheduling and [integration](/docs/advanced/integration)
for applications with existing I/O drivers.

---

## Creating Actors

Once you have a runtime, create actors:

```rust
let mut counter = runtime.new_actor::<Counter>();

counter
    .mutate_on::<Increment>(handle_increment)
    .act_on::<GetCount>(handle_get);

let handle = counter.start().await;
```

`new_actor()` creates the actor instance and its message queue. The `start()` method then:
1. Runs the `before_start` hook
2. Spawns the actor's task on the async runtime
3. Returns a handle for sending messages

### Named Actors

Give actors meaningful names for easier debugging:

```rust
let mut counter = runtime.new_actor_with_name::<Counter>("user-counter".to_string());
```

---

## Working with Handles

A handle is your interface to an actor:

```rust
let handle = counter.start().await;

// Fire and forget
handle.send(Increment).await;
```

Handles are cheap to clone:

```rust
let handle_for_web = handle.clone();
let handle_for_background = handle.clone();
```

---

## The Broker: Pub/Sub

Not all communication is point-to-point. The Broker provides publish/subscribe messaging.

### Getting the Broker

```rust
let broker = runtime.broker();
```

### Publishing Events

```rust
#[acton_message]
struct UserLoggedIn { user_id: u64 }

broker.broadcast(UserLoggedIn { user_id: 123 }).await;
```

### Subscribing to Events

Subscribe actors **before** starting them:

```rust
let mut listener = runtime.new_actor::<EventListener>();

listener.mutate_on::<UserLoggedIn>(|actor, envelope| {
    let msg = envelope.message();
    println!("User {} logged in", msg.user_id);
    Reply::ready()
});

// Subscribe before starting
listener.handle().subscribe::<UserLoggedIn>().await;

let handle = listener.start().await;
```

Now the actor receives all `UserLoggedIn` events broadcast through the broker.

{% callout type="note" title="Broker vs Direct Messaging" %}
**Use handles when:**
- You know exactly which actor should receive the message
- You're doing point-to-point communication

**Use the broker when:**
- Multiple actors should react to an event
- The sender doesn't know (or care) who receives it
{% /callout %}

---

## Shutdown

Proper shutdown ensures messages aren't lost:

```rust
runtime.shutdown_all().await.ok();
```

For Ctrl+C in a command-line application, add `ctrlc` and install a
single process-wide signal handler. `SetOnce` keeps the signal even if
it arrives before the application starts waiting.

```rust
use acton_reactive::runtime::sync::SetOnce;
use std::sync::Arc;

let interrupted = Arc::new(SetOnce::new());
let signal = Arc::clone(&interrupted);
ctrlc::set_handler(move || { let _ = signal.set(()); })?;
interrupted.wait().await;
runtime.shutdown_all().await?;
```

---

## Next

[Supervision Basics](/docs/core-concepts/supervision-basics) — Handling failures gracefully

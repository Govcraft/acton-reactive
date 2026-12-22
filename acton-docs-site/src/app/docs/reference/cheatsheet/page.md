---
title: Cheatsheet
nextjs:
  metadata:
    title: Cheatsheet
    description: Copy-paste patterns for common actor tasks.
---

Quick reference for common patterns. Copy, paste, and adapt.

## Basic Actor Setup

```rust
use acton_reactive::prelude::*;

#[acton_actor]
struct MyActor {
    // your state here
}

#[acton_message]
struct MyMessage;

#[acton_main]
async fn main() {
    let mut runtime = ActonApp::launch_async().await;

    let mut builder = runtime.new_actor::<MyActor>();
    builder.mutate_on::<MyMessage>(|_actor, _envelope| {
        // handle message
        Reply::ready()
    });

    let handle = builder.start().await;

    handle.send(MyMessage).await;
    runtime.shutdown_all().await.ok();
}
```

---

## Message Patterns

### Fire-and-Forget

```rust
handle.send(DoSomething).await;
```

### Request-Response (ask)

```rust
// Declare the reply type once
impl Request for GetValue {
    type Response = ValueResponse;
}

// Server actor — unchanged; it answers through the reply envelope
builder.act_on::<GetValue>(|actor, envelope| {
    let value = actor.model.value;
    let reply = envelope.reply_envelope();
    Reply::pending(async move {
        reply.send(ValueResponse(value)).await;
    })
});

// Caller waits for the answer
let value = handle.ask(GetValue).await?;

// With an explicit deadline instead of DEFAULT_ASK_TIMEOUT (30s)
let value = handle.ask_with_timeout(GetValue, Duration::from_millis(250)).await?;
```

A mutable query waits for preceding handler futures on the same mailbox.
Read-only futures can finish in any order. A mutable handler that asks
a peer pauses its mailbox until the call finishes. Avoid self-requests
and circular waits.

### Request-Response (Reply Envelope, actor to actor)

Use a return address when your actor needs to keep working or expects several replies.

```rust
// Requester sends, and handles the answer as an ordinary message
client.mutate_on::<ValueResponse>(|actor, envelope| {
    let value = envelope.message().0;
    println!("Got: {}", value);
    Reply::ready()
});
```

### Broadcast

```rust
// Publisher
let broker = runtime.broker();
broker.broadcast(Event { data: "hello".into() }).await;

// Subscriber (before starting)
builder.mutate_on::<Event>(|actor, envelope| {
    println!("Got: {}", envelope.message().data);
    Reply::ready()
});
builder.handle().subscribe::<Event>().await;
let handle = builder.start().await;

// Stop receiving Event broadcasts (automatic on actor stop);
// use unsubscribe_async::<Event>().await to await delivery to the broker
handle.unsubscribe::<Event>();
```

### Wait for a Broadcast to Land

```rust
broker.broadcast(Event { data: "hello".into() }).await;

// Delivery: every earlier broadcast is now in every subscriber's inbox
broker.ask(FlushBroadcasts).await?;

// Completion for one subscriber: the broadcast is ahead of this in its inbox
let seen = subscriber_handle.ask(GetSeen).await?;
```

`shutdown_all` flushes the broker for you, so broadcasting and then shutting down is not a race.

---

## Handler Patterns

### Mutate State

```rust
builder.mutate_on::<Increment>(|actor, _envelope| {
    actor.model.count += 1;
    Reply::ready()
});
```

### Mutate State (Sync — No Future Allocation)

```rust
builder.mutate_on_sync::<Increment>(|actor, _envelope| {
    actor.model.count += 1;
});
```

### Read State with Reply

```rust
builder.act_on::<GetCount>(|actor, envelope| {
    let count = actor.model.count;
    let reply = envelope.reply_envelope();
    Reply::pending(async move {
        reply.send(CountResponse(count)).await;
    })
});
```

### Async Handler

```rust
builder.act_on::<Compute>(|actor, envelope| {
    let input = envelope.message().input;
    let reply = envelope.reply_envelope();
    Reply::pending(async move {
        let result = compute(input).await;
        reply.send(ComputeResponse { result }).await;
    })
});
```

{% callout type="note" title="Handler futures require Send" %}
The async block passed to `Reply::pending` must be `Send + 'static`. A future can be `Send` without being `Sync`. Check which [I/O drivers](/docs/advanced/integration) your client needs.
{% /callout %}

### Async HTTP Handler

Return the I/O future and send its result back for a state update:

```rust
builder.act_on::<FetchData>(|actor, envelope| {
    let handle = actor.handle().clone();
    let url = envelope.message().url.clone();
    Reply::pending(async move {
        let resp = reqwest::get(&url).await.unwrap();
        let body = resp.text().await.unwrap();
        handle.send(FetchResponse { body }).await;
    })
});

builder.mutate_on::<FetchResponse>(|actor, envelope| {
    actor.model.last_body = envelope.message().body.clone();
    Reply::ready()
});
```

### Read-Only Handler (Sync — No Future Allocation)

```rust
builder.act_on_sync::<LogCount>(|actor, _envelope| {
    tracing::info!("count = {}", actor.model.count);
});
```

---

## Fallible Handlers

Return a `Result` from a handler and handle the error separately.

```rust
builder
    .try_mutate_on::<Withdraw, Receipt, BankError>(|actor, ctx| {
        let amount = ctx.message().amount;
        let balance = actor.model.balance;
        Reply::try_pending(async move {
            if balance < amount {
                Err(BankError::InsufficientFunds { balance, amount })
            } else {
                Ok(Receipt { remaining: balance - amount })
            }
        })
    })
    .on_error::<Withdraw, BankError>(|actor, ctx, err| {
        tracing::error!("Withdrawal failed: {}", err);
        Reply::ready()
    });
```

Immediate results skip the async block entirely:

```rust
builder.try_act_on::<GetBalance, Balance, BankError>(|actor, _ctx| {
    Reply::try_ok(Balance(actor.model.balance))
});
```

---

## Child Actors

### Create and Supervise Child

Name the child and its parent, then register it with a **blueprint** the framework replays on every restart:

```rust
// Start the parent
let parent = runtime.new_supervisor::<ParentState>(SupervisionStrategy::OneForOne);
let parent_handle = parent.start().await;

let config = ActorConfig::for_supervised_child("worker", parent_handle.clone(), None)?
    .with_restart_policy(RestartPolicy::Permanent);

let mut child = parent_handle
    .supervise_with::<WorkerState, _>(&runtime, config, |actor| {
        actor.mutate_on::<Task>(handle_task);
    })
    .await?;

// Wait for a running incarnation.
child.wait_running().await?.send(Task).await;
```

From inside a handler use `supervise_deferred(config, blueprint)`, which queues the start instead of awaiting it.

{% callout type="warning" title="Don't store an ActorHandle for a supervised child" %}
A handle names one incarnation and goes stale when the child restarts, silently. Hold the `SupervisedChild` and call `current()` at the point of use.
{% /callout %}

{% callout type="note" title="create_child() is Idle-only" %}
`create_child()` exists only on a builder (`ManagedActor<Idle, _>`), not on a running actor — so you can't call it from inside a handler, and it returns an actor with the *same* state type as its parent. To spawn a differently-typed worker, use `runtime.new_actor_with_config()` as above.
{% /callout %}

### Access Children

`children()` lives on the **handle**, not on the actor:

```rust
for child in actor.handle().children().iter() {
    child.value().send(Ping).await;
}
```

---

## Lifecycle Hooks

### Before Start

```rust
builder.before_start(|actor| async move {
    println!("Actor starting!");
});
```

### After Stop

```rust
builder.after_stop(|actor| async move {
    println!("Actor stopped");
});
```

---

## Common State Patterns

### With Default

```rust
#[acton_actor]
struct Counter {
    count: i32,  // defaults to 0
}
```

### With Custom Default

Use `no_default` to stop the macro deriving `Default`, then write your own. (Adding `#[derive(Default)]` *and* a manual `impl Default` collides — you'd get "conflicting implementations".)

```rust
#[acton_actor(no_default)]
struct Config {
    timeout: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self { timeout: Duration::from_secs(30) }
    }
}
```

`no_default` is also how you hold a field whose type has no `Default` (a `Stdout`, a client handle, and so on).

### With External Resources

```rust
#[acton_actor]
struct DbActor {
    pool: Option<PgPool>,
}

// Initialize via message or before_start
```

---

## Error Handling

### In Handlers

```rust
builder.mutate_on::<RiskyOp>(|actor, envelope| {
    match do_risky_thing() {
        Ok(result) => {
            actor.model.data = result;
            Reply::ready()
        }
        Err(e) => {
            tracing::error!("Failed: {}", e);
            Reply::ready()  // Actor continues
        }
    }
});
```

### Signal Errors to Other Actors

```rust
builder.mutate_on::<Query>(|actor, envelope| {
    let reply = envelope.reply_envelope();
    match do_query() {
        Ok(data) => Reply::pending(async move {
            reply.send(QuerySuccess(data)).await;
        }),
        Err(e) => Reply::pending(async move {
            reply.send(QueryFailed(e.to_string())).await;
        }),
    }
});
```

---

## Testing

### Basic Test

```rust
use acton_test::prelude::acton_test;

#[acton_test]
async fn test_actor() {
    let mut runtime = ActonApp::launch_async().await;

    let mut counter = runtime.new_actor::<Counter>();
    counter
        .mutate_on::<Increment>(|actor, _env| {
            actor.model.count += 1;
            Reply::ready()
        });

    let handle = counter.start().await;
    handle.send(Increment).await;

    // Wait on a reply, never on a sleep.
    assert_eq!(handle.ask(GetCount).await?.0, 1);

    runtime.shutdown_all().await?;
}
```

---

## IPC

### Expose an Actor (Server)

```rust
let mut runtime = ActonApp::launch_async().await;

// Register the message type so it can be deserialized from the wire
runtime.ipc_registry().register::<GetPrice>("GetPrice");
runtime.ipc_registry().register::<Price>("Price");

let mut service = runtime.new_actor_with_name::<PriceService>("prices".to_string());
service
    .act_on::<GetPrice>(|actor, ctx| {
        let price = actor.model.lookup(&ctx.message().symbol);
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(price).await })
    })
    .expose_for_ipc();          // reachable as "prices"
let handle = service.start().await;

let mut config = IpcConfig::default();
config.socket.app_name = Some("prices".into());
let listener = runtime.start_ipc_listener_with_config(config).await?;
```

### Connect and Send (Client)

`IpcClient` is the channel-based client — connect once, then send, request, or subscribe:

```rust
use acton_reactive::ipc::{IpcClient, IpcConfig, IpcEnvelope};

let mut config = IpcConfig::default();
config.socket.app_name = Some("prices".into());
let client = IpcClient::connect(config.socket_path()).await?;

// Request-response — new_request() sets expects_reply and generates a correlation ID
let response = client.request(IpcEnvelope::new_request(
    "prices",
    "GetPrice",
    serde_json::json!({ "symbol": "ACTON" }),
)).await?;

if response.success {
    println!("{:?}", response.payload);
}

// Fire-and-forget — IpcEnvelope::new() instead
client.send(IpcEnvelope::new(
    "prices",
    "RefreshCache",
    serde_json::json!({}),
)).await?;

client.disconnect().await?;
```

### Subscribe to Broadcasts (Client)

```rust
client.subscribe(vec!["PriceUpdate".to_string()]).await?;
let mut pushes = client.take_push_receiver().expect("already taken");

while let Some(note) = pushes.recv().await {
    println!("push: {:?}", note.payload);
}
```

See [IPC Setup](/docs/ipc-setup) and [IPC Patterns](/docs/ipc-patterns) for the full picture.

---

## Remote operations

For calls across machines, [authenticate both peers](/docs/distributed/connecting-nodes)
and register each operation on a URI. Use `#[acton_message(wire)]` with
`RemoteMessage` for sends or `Request` and `RemoteRequest` for asks.
The table assumes the caller has a grant and the types match the export.

| Goal | Entry point | Completion |
| --- | --- | --- |
| Send to a specific peer | `node.actor_at(peer, &uri).send(message).await?` | The managed mailbox admitted the message. |
| Ask a routed actor | `node.actor(&uri).ask(request).await?` | The caller decoded the reply. |
| [Queue a request](/docs/distributed/transactions) | `inbox.enqueue(&request).await?` | The client journal has the request. |
| [Recover a reply](/docs/distributed/transactions) | `inbox.next(timeout).await?` | Consume a saved reply and then acknowledge its sequence. |
| [Follow a worker move](/docs/distributed/placement) | `node.placed_actor(&plan)?` | Reuse this reference and wait for availability before calling. |
| [Deploy a Wasm actor](/docs/distributed/wasm-actors) | `node.deployment(&plan)?.deploy(bytes).await?` | Wait for the deployment to reach `Running`. |

An interrupted remote call can leave the outcome unknown. Preserve
the caller, sequence, command and recorded input when retrying an
[ordered write](/docs/distributed/durable-actors).

## Quick Imports

```rust
// Everything you need
use acton_reactive::prelude::*;

// For IPC clients
use acton_reactive::ipc::{IpcClient, IpcConfig, IpcEnvelope};

// Only if you're speaking the wire protocol by hand
use acton_reactive::ipc::protocol::{write_envelope, read_response};
```

---

## Common Mistakes

| Wrong | Right |
|-------|-------|
| `ActonApp::launch()` **from an async context** (panics) | `ActonApp::launch_async().await`. `launch()` is fine from `fn main()`. |
| `ctx.message` | `ctx.message()` — it's an accessor, not a field |
| `actor.children()` | `actor.handle().children()` |
| `actor.create_child(..)` inside a handler | `create_child` is `Idle`-only; on a supervisor use `supervise_deferred(config, blueprint)` from a handler |
| `#[acton_actor]` + `#[derive(Default)]` + manual `impl Default` | `#[acton_actor(no_default)]` + manual `impl Default` |
| `runtime.new_actor::<T>().mutate_on::<M>(h).start()` | Configure via `&mut` first, *then* `builder.start().await` |
| Waiting for your own actor or a peer that needs your actor to reply | The mailbox cannot advance. Read local state or handle a reply in another turn. |
| `ActorConfig::new(id, Some(parent), broker)?` | `ActorConfig::for_supervised_child(name, parent, broker)?` |
| `ActorConfig::new(id, None, broker)?` | `ActorConfig::new(id, broker)` — infallible, no parent argument |
| Storing an `ActorHandle` for a supervised child | Store the `SupervisedChild`; call `current()` at the point of use |
| Restarting a child from your own `ChildTerminated` handler | The framework restarts children with blueprints. Yours would restart it twice |
| `unsupervise` to stop supervising but keep the child running | `unsupervise` **stops** the child; use `release` to keep it running |
| `runtime.ipc_expose(name, handle);` | It returns `Result<(), IpcNameInUse>` — handle it |
| `runtime::time::sleep` to wait for a message | `handle.ask(..)`, or `broker.ask(FlushBroadcasts)` for a broadcast |
| `Reply::with(value)` | Use `Reply::pending` + reply envelope |
| Forgetting `.await` on `start()` | `builder.start().await` |
| Mutating in `act_on` | Use `mutate_on` for state changes |
| Expecting a panic to kill an actor | Panics are caught by default; use `try_mutate_on` + `on_error` |

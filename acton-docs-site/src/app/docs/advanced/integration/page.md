---
title: Integration
nextjs:
  metadata:
    title: Integration
    description: Working with databases, HTTP, and the async Rust ecosystem.
---

Acton drives handler futures on its own scheduler. A client that works on any
executor needs only a `Send + 'static` future. Check for runtime-specific
I/O requirements separately from Rust's trait bounds.

## When to add an adapter

| Application | Integration |
| --- | --- |
| Managed actors, timers, supervision and Unix IPC | `acton-reactive` alone |
| An existing runtime that can poll a portable actor future | `acton-core` |
| HTTP, database or network clients that require Tokio drivers inside Acton workers | `acton_tokio::TokioContext` and the application's Tokio runtime |
| A handler consuming an existing bounded Tokio channel | `acton_tokio::TokioInbox` |
| Firmware with an existing static Embassy channel | `acton_embassy::EmbassyInbox` |

For a service that uses a Tokio-based client, add `acton-tokio` and
`tokio` directly. Enable the Tokio features required by that client.
For this example, enable `rt-multi-thread`, `net` and `time`. Add
`signal` if you use the shutdown example below.

```rust
use acton_reactive::prelude::*;
use acton_tokio::TokioContext;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let io = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let acton = runtime::Builder::new_multi_thread()
        .thread_context(TokioContext::new(io.handle().clone()))
        .build()?;

    acton.block_on(async {
        let mut app = ActonApp::launch_async().await;
        let task = runtime::spawn(async {
            tokio::net::TcpListener::bind(("127.0.0.1", 0)).await
        });
        let listener = task.await??;
        println!("Listening on {}", listener.local_addr()?);
        app.shutdown_all().await?;
        Ok(())
    })
}
```

The I/O runtime must stay alive and drive its services until Acton shuts
down. Create clients inside `block_on` or Acton tasks. The context enters
Tokio on the root and worker threads. `runtime::spawn` schedules on Acton,
while `tokio::spawn` schedules on Tokio. Starting an application with
`#[tokio::main]` alone leaves Acton's workers outside that context.

For Embassy, a borrowed receiver has no sender-disconnect event. Have the
handler return `ControlFlow::Break` to stop it. Any unread messages remain
in the shared channel.

## Await I/O in the Handler

Use `act_on` for read-only work that may run concurrently. Use `mutate_on` when each message must finish before the next begins. Both support `Send` futures without a `Sync` requirement.

```rust
#[acton_message]
struct FetchData { url: String }

#[acton_message]
struct FetchDone { url: String, body: String }

builder.act_on::<FetchData>(|actor, ctx| {
    let handle = actor.handle().clone();
    let url = ctx.message().url.clone();
    Reply::pending(async move {
        match reqwest::get(&url).await {
            Ok(resp) => match resp.text().await {
                Ok(body) => handle.send(FetchDone { url, body }).await,
                Err(e) => tracing::error!("read failed for {url}: {e}"),
            },
            Err(e) => tracing::error!("fetch failed for {url}: {e}"),
        }
    })
});

builder.mutate_on::<FetchDone>(|actor, ctx| {
    let msg = ctx.message();
    actor.model.cache.insert(msg.url.clone(), msg.body.clone());
    Reply::ready()
});
```

The runtime tracks the returned future for concurrency limits and shutdown. Clone owned inputs before the async block because handler futures are `'static`. Actor state, messages, and the reusable callback closure still require `Sync`.

When migrating a named callback with an explicit `Pin<Box<dyn Future<Output = ()> + Send + Sync>>` return type, remove `Sync` from that signature. Inline closures normally infer this automatically.

---

## Database Connections

Store the connection pool in actor state. The pool is cheap to clone (it's an `Arc` internally), so handlers clone it out and await queries in a returned future.

Connecting is async, and you can't assign to `actor.model` from inside a `'static` async block — so return a read-only handler future that connects and sends the pool back to be stored.

```rust
use sqlx::PgPool;

#[acton_actor]
struct DatabaseActor {
    pool: Option<PgPool>,
}

#[acton_message]
struct Connect { database_url: String }

#[acton_message]
struct Connected { pool: PgPool }

#[acton_message]
struct Query { sql: String }

#[acton_message]
struct QueryResult { rows: Vec<Row> }

// 1. Connect, then hand the pool back
builder.act_on::<Connect>(|actor, ctx| {
    let handle = actor.handle().clone();
    let url = ctx.message().database_url.clone();

    Reply::pending(async move {
        match PgPool::connect(&url).await {
            Ok(pool) => handle.send(Connected { pool }).await,
            Err(e) => tracing::error!("DB connect failed: {e}"),
        }
    })
});

// 2. Store it — a plain sync handler, no future needed
builder.mutate_on_sync::<Connected>(|actor, ctx| {
    actor.model.pool = Some(ctx.message().pool.clone());
    tracing::info!("Database connected");
});

// 3. Query using the stored pool
builder.act_on::<Query>(|actor, ctx| {
    let Some(pool) = actor.model.pool.clone() else {
        tracing::warn!("Query before pool was ready");
        return Reply::ready();
    };
    let sql = ctx.message().sql.clone();
    let reply = ctx.reply_envelope();

    Reply::pending(async move {
        match sqlx::query(&sql).fetch_all(&pool).await {
            Ok(rows) => reply.send(QueryResult { rows }).await,
            Err(e) => tracing::error!("query failed: {e}"),
        }
    })
});
```

{% callout type="note" title="Choose concurrency explicitly" %}
Read-only `act_on` queries run concurrently within the actor's limit. A `mutate_on` future is awaited before processing the next message, which preserves ordering when a write or transaction must complete first.
{% /callout %}

{% callout type="warning" title="`#[acton_message]` requires Clone + Debug" %}
`Connected { pool: PgPool }` works because `PgPool` is both. A type that isn't (a raw connection, say) can't ride in a message — put it behind an `Arc`, or hand the actor a factory instead.
{% /callout %}

---

## HTTP Servers

For Axum, pass actor handles to the router and call `serve().await`
inside the `block_on` with Tokio context above.

```rust
use axum::{Router, routing::get, extract::State};

async fn get_count(
    State(counter): State<ActorHandle>,
) -> String {
    // Send increment and let client poll for result
    counter.send(Increment).await;
    "Incremented".to_string()
}

async fn serve() {
    let mut runtime = ActonApp::launch_async().await;

    // Set up actor
    let counter = setup_counter(&mut runtime).await;

    // Set up HTTP server with actor handle
    let router = Router::new()
        .route("/increment", get(get_count))
        .with_state(counter);

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    axum::serve(listener, router)
        .with_graceful_shutdown(async { let _ = tokio::signal::ctrl_c().await; })
        .await.unwrap();
    runtime.shutdown_all().await.unwrap();
}
```

Enable Tokio's `signal` feature for this example. To collect a typed response, use `handle.ask(request).await`.

---

## Message Queues

Actors can consume from external queues:

```rust
#[acton_actor]
struct QueueConsumer;

#[acton_message]
struct StartConsuming;

#[acton_message]
struct ProcessMessage { data: String }

builder.mutate_on::<StartConsuming>(|actor, _envelope| {
    let handle = actor.handle().clone();

    runtime::spawn(async move {
        loop {
            // Fetch from external queue
            if let Some(msg) = fetch_from_queue().await {
                handle.send(ProcessMessage { data: msg }).await;
            }
        }
    });

    Reply::ready()
});
```

---

## Background Tasks

Return a `Reply::pending` future when actor shutdown must wait for
completion. The following detached task can outlive the actor. Retain and
cancel its handle if the work should stop with the actor.

```rust
#[acton_message]
struct StartBackgroundTask { id: u32 }

#[acton_message]
struct TaskComplete { id: u32, result: String }

builder.mutate_on::<StartBackgroundTask>(|actor, envelope| {
    let handle = actor.handle().clone();
    let task_id = envelope.message().id;

    runtime::spawn(async move {
        // Long-running work
        let result = perform_work().await;

        // Report completion back to actor
        handle.send(TaskComplete { id: task_id, result }).await;
    });

    Reply::ready()
});
```

---

## Talking to Actors From Other Processes

Everything above keeps the integration inside one process. When the other side is a *separate* process — a Python script, a Node service, a CLI, another Rust binary — use Acton's IPC layer instead of building your own socket protocol.

Enable the feature:

```toml
[dependencies]
{% $dep.ipc %}
```

**Server side** — register the message types that can arrive over the wire, mark actors as reachable, and start the listener:

```rust
let mut runtime = ActonApp::launch_async().await;

runtime.ipc_registry().register::<GetPrice>("GetPrice");
runtime.ipc_registry().register::<Price>("Price");

let mut service = runtime.new_actor_with_name::<PriceService>("prices".to_string());
service
    .act_on::<GetPrice>(|actor, ctx| {
        let price = actor.model.lookup(&ctx.message().symbol);
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(price).await })
    })
    .expose_for_ipc();              // reachable as "prices"
service.start().await;

let mut config = IpcConfig::default();
config.socket.app_name = Some("prices".into());
let listener = runtime.start_ipc_listener_with_config(config).await?;
```

**Client side** — `IpcClient` connects over a Unix domain socket and gives you fire-and-forget, request-response, and subscriptions:

```rust
use acton_reactive::ipc::{IpcClient, IpcConfig, IpcEnvelope};

let mut config = IpcConfig::default();
config.socket.app_name = Some("prices".into());
let client = IpcClient::connect(config.socket_path()).await?;

let response = client.request(IpcEnvelope::new_request(
    "prices",
    "GetPrice",
    serde_json::json!({ "symbol": "ACTON" }),
)).await?;

client.disconnect().await?;
```

Define `PriceService::lookup` to return a `Price` and register both wire types. Add `serde` with its `derive` feature and use `#[acton_message(ipc)]` on both messages.

See [IPC Setup](/docs/ipc-setup) to get a socket running, [IPC Patterns](/docs/ipc-patterns) for request-response, streaming, and push subscriptions, and [Advanced IPC](/docs/advanced/ipc) for the wire protocol.

---

## Graceful Shutdown

In a service using the Tokio context above, stop actors before closing
their database pool. Call this function from the configured runtime.

```rust
async fn run_service() {
    let mut runtime = ActonApp::launch_async().await;
    let database_pool = setup_database().await;

    let actors = setup_actors(&mut runtime, &database_pool).await;

    // Wait for shutdown signal
    tokio::signal::ctrl_c().await.expect("signal handler failed");

    // Shutdown actors first
    runtime.shutdown_all().await.ok();

    // Then cleanup external resources
    database_pool.close().await;
}
```

---

## Best Practices

1. **Choose ordering**: Use `mutate_on` for sequential work and `act_on` for concurrent reads
2. **Return I/O futures**: Await `Send` futures directly in `Reply::pending` or `Reply::try_pending`
3. **Share pools** — Use connection pools, not per-actor connections
4. **Handle timeouts** — External calls can fail or hang
5. **Propagate shutdowns** — Shut actors down before the resources they depend on
6. **Log errors** — External integrations often fail, and a spawned task has nowhere else to report

---

## Reference

Continue to [Reference](/docs/reference/api-overview) for API documentation and cheatsheets.

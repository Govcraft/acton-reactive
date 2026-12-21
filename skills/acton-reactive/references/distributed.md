# Typed network calls in Acton Reactive 11

Use `acton-reactive` 11 with `distributed`. The example uses `anyhow` 1
and a direct `serde` 1 dependency with `derive`. Choose [Unix IPC](ipc.md)
for local socket clients. For the runnable two-node workspace example use
`cargo run --locked -p acton-reactive --features distributed --example distributed_counter`.

## Establish the connection

1. Provision a separate TLS identity per node. `Identity::new` takes a
   leaf-first certificate chain, private key and trust roots. A node that
   both dials and listens needs both certificate usages. Pin the expected
   leaf fingerprint with `PeerId::from_certificate` or `PeerId::from_bytes`.
   The listener authorizes a peer with `NodeConfig::allow`. A seed also
   authorizes the pinned peer and dials it with the specified server name.
2. Use `app.start_node(config)?` inside an Acton runtime. Allow direct
   connections as needed. Only authorized exports on connected peers are
   discoverable. A peer connection alone gives no access to an actor.
3. Select a stable `agent://` address. Canonicalization omits query and
   fragment, so neither can distinguish resources. A local `Ern` and a
   network URI have distinct roles.
4. Grant callers on the export and register every wire operation by type.
   Give each operation a stable versioned name. Register `RemoteMessage`
   for one-way messages and `Request` plus `RemoteRequest` for queries.

## Send and query

Call `exchange` with two provisioned identities, a loopback address on
port zero and a server name covered by the host certificate. Each node
gets a separate listener. The enclosing function shuts down both nodes.

```rust
use acton_reactive::{
    distributed::{AgentUri, Export, Identity, NodeConfig, RemoteMessage, ServerName},
    prelude::*,
};
use std::{net::SocketAddr, time::Duration};

#[acton_actor]
struct Counter {
    total: u64,
}

#[acton_message(wire)]
struct Add(u64);

impl RemoteMessage for Add {
    const MESSAGE_TYPE: &'static str = "demo.counter.add.v1";
}

#[acton_message(wire)]
struct Read;

impl Request for Read {
    type Response = u64;
}

impl RemoteRequest for Read {
    const MESSAGE_TYPE: &'static str = "demo.counter.read.v1";
}

async fn exchange(
    server: Identity,
    reader: Identity,
    bind: SocketAddr,
    name: ServerName<'static>,
) -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let host = app.start_node(NodeConfig::new(bind, server).allow(reader.id()))?;
    let client =
        app.start_node(NodeConfig::new(bind, reader).seed(host.id(), host.local_addr(), name))?;
    let uri = AgentUri::parse("agent://lab.example/counters/count_01h455vb4pex5vsknk084sn02q")?;
    let mut counter = app.new_actor::<Counter>();
    counter
        .mutate_on_sync::<Add>(|actor, ctx| {
            actor.model.total = actor.model.total.saturating_add(ctx.message().0);
        })
        .act_on::<Read>(|actor, ctx| {
            let reply = ctx.reply_envelope();
            let total = actor.model.total;
            Reply::pending(async move { reply.send(total).await })
        });

    let export = Export::actor(&uri, counter.start().await)
        .allow(client.id())
        .message::<Add>()?
        .request::<Read>()?;
    host.export(export)?;

    let remote = client.actor(&uri);
    remote.wait_available(Duration::from_secs(5)).await?;
    remote.send(Add(42)).await?;
    let total = remote.ask(Read).await?;
    assert_eq!(total, 42);
    println!("The remote counter returned {total}.");
    app.shutdown_all().await
}
```

## Review failure handling

- `wait_connected` observes a session. `wait_available` observes an
  unambiguous route. `actor_at(peer, &uri)` selects one peer explicitly.
  Matching errors include `DeliveryError::NoRoute` and `Ambiguous`.
- `Export::actor` targets one incarnation. Use `Export::supervised`
  with a `SupervisedChild` for replacements. Handle `Unavailable` during
  a restart. Withdrawing a manual export fences its registration. A stale
  call may fail with `StaleRoute`. Already admitted work may finish.
- A successful one-way send to a managed actor confirms admission.
  An ask returns a decoded reply. An ordinary call makes one attempt.
  A timeout or disconnect can leave the result unknown. Use an idempotency
  key or an [ordered actor](durability.md) before retrying mutations.
- `send` and `ask` default to five seconds. The `*_with_timeout` variants
  cap each attempt at 60 seconds. `NodeConfig::with_clock` controls node
  timers. TLS certificate validity uses wall time.
- Allow for 128 export slots per node, 32 concurrent calls per direction
  per session and a 256 KiB JSON frame including its envelope. Apply
  backpressure on `Busy`. Keep JSON values finite and shallow.
- Await `node.shutdown()` or `app.shutdown_all()` during shutdown.
  [Device gateways](portable.md) translate authorized calls onto a
  separate bounded stream.

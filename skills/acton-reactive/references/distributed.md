# Typed network calls in Acton Reactive 12

Use `acton-reactive` 12 with `distributed`. The example uses `anyhow` 1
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

## Send and query from another actor

Call `exchange` with two provisioned identities, a loopback address on
port zero and a server name covered by the host certificate. Each node
gets a separate listener. The enclosing function shuts down both nodes.

```rust
use acton_reactive::{
    distributed::{
        AgentUri, DeliveryError, Export, Identity, Node, NodeConfig, PeerId, RemoteActor,
        RemoteMessage, ServerName,
    },
    prelude::*,
};
use std::{net::SocketAddr, time::Duration};

const ADDRESS: &str = "agent://lab.example/counters/count_01h455vb4pex5vsknk084sn02q";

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

async fn publish(
    app: &mut ActorRuntime,
    host: &Node,
    caller: PeerId,
    uri: &AgentUri,
) -> anyhow::Result<()> {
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

    let export = Export::actor(uri, counter.start().await)
        .allow(caller)
        .message::<Add>()?
        .request::<Read>()?;
    host.export(export)?;
    Ok(())
}

#[acton_actor]
struct Reporter;

#[acton_message]
struct Record(u64);

impl Request for Record {
    type Response = Result<u64, DeliveryError>;
}

async fn start_reporter(app: &mut ActorRuntime, remote: RemoteActor) -> ActorHandle {
    let mut reporter = app.new_actor::<Reporter>();
    reporter.mutate_on::<Record>(move |_, ctx| {
        let remote = remote.clone();
        let amount = ctx.message().0;
        let reply = ctx.reply_envelope();
        Reply::pending(async move {
            let result = match remote.send(Add(amount)).await {
                Ok(()) => remote.ask(Read).await,
                Err(error) => Err(error),
            };
            reply.send(result).await;
        })
    });
    reporter.start().await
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
    let uri = AgentUri::parse(ADDRESS)?;
    publish(&mut app, &host, client.id(), &uri).await?;
    let remote = client.actor(&uri);
    remote.wait_available(Duration::from_secs(5)).await?;
    let reporter = start_reporter(&mut app, remote).await;
    let total = reporter.ask(Record(42)).await??;
    assert_eq!(total, 42);
    println!("The remote counter returned {total}.");
    app.shutdown_all().await
}
```

The local `Record` request never leaves the reporter. The first `?` in
`.await??` checks the local request and the second checks the remote
delivery result. `mutate_on` waits for the network work, so this reporter
processes one request at a time. The remote read and addition are separate
operations. Use one mutating request if concurrent writers need the value
produced by their own update.

To run on two hosts, append `-- serve BIND DIR` on the counter machine
and `-- report ADDRESS SERVER_NAME DIR AMOUNT` on the reporter machine
to the workspace example command. Use a reachable TCP socket and a name
on the host certificate. Each private directory contains `ca.der`, its
own `cert.der` and `key.der`, and a trusted copy of the other leaf in
`peer.der`. The example expects leaves signed directly by the root.

## Discover a changing address

Use `NodeConfig::seed` for a known address. A seed wins over learned
addresses. To learn a new endpoint for a pinned peer, select it with
`discover(peer_id, server_name)` and choose a discovery mechanism.

- With a hub, both workers seed the hub and call `introduce(hub_id)`.
  The hub calls `introduce(worker_id)` for each participating worker,
  up to 256. Each worker chooses which peers to discover.
- On the same IPv4 LAN, use `multicast(group, interface)`. Choose a
  group in `239.0.0.0/8` with a nonzero port. This exposes the leaf
  fingerprint and listener port to that link.

Treat hints as addresses only. Direct connections still verify the pinned
leaf and server name and apply the receiving peer's grants. Both endpoints
must be reachable. A hub introduces peers without relaying traffic. When
the actor itself must move, use [distributed supervision](placement.md).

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
- Use [device links](portable.md) for a controller without the hosted
  runtime. `DeviceLink` forwards a host call to a trusted device stream.
  `DeviceGateway` authorizes calls in the other direction. For a routed
  actor, bind `register_remote` to the logical `RemoteActor` and set a
  timeout. `register_message` returns a mailbox admission receipt only.

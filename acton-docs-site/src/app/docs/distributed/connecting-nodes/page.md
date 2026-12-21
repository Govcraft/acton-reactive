---
title: Connecting nodes
nextjs:
  metadata:
    title: Connecting nodes
    description: Connect two Acton runtimes with mutual TLS and expose a typed actor at a stable agent URI.
---

An actor on one machine can send typed messages to an actor on another
machine. Enable `distributed` on both hosts. The receiving node exposes
specific operations at an `agent://` URI. The sending actor uses a
`RemoteActor` to call them. All other actors stay private.

```toml
[dependencies]
{% $dep.distributed %}
serde = { version = "1", features = ["derive"] }
anyhow = "1"
```

Try the complete example from the workspace root. It opens two local TCP
listeners and generates temporary certificates. A `Reporter` actor
sends `Add(42)` to a `Counter` actor, asks it for the current total and
forwards the reply to its own caller.

```shell
cargo run --locked -p acton-reactive --no-default-features --features distributed --example distributed_counter
```

## Establish peer identity

Give each node its own leaf certificate and private key. A node that both
dials and accepts connections needs a certificate suitable for both client
and server authentication. Pass the chain leaf first and provision trust
anchors independently. The following helper accepts DER bytes for a leaf
signed directly by the supplied root.

```rust
use acton_reactive::distributed::{CertificateDer, PrivateKeyDer, RootCertStore};

fn identity(
    leaf: Vec<u8>,
    key: Vec<u8>,
    root: Vec<u8>,
) -> anyhow::Result<acton_reactive::distributed::Identity> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(root))?;
    let key = PrivateKeyDer::try_from(key).map_err(anyhow::Error::msg)?;
    Ok(acton_reactive::distributed::Identity::new(
        vec![CertificateDer::from(leaf)],
        key,
        roots,
    )?)
}
```

The transport authenticates both ends using TLS 1.3. A `PeerId` is the
SHA-256 fingerprint of the leaf certificate. Pin the expected peer with
`PeerId::from_certificate` or `PeerId::from_bytes` using a trusted copy of
the certificate or fingerprint. A replacement certificate changes that ID.
Keep private keys and journals in application-owned storage.

- `allow(id)` permits a trusted peer to connect.
- `seed(id, socket, name)` also dials that peer, checks its server name
  and reconnects when the connection fails.
- `Export::allow(id)` authorizes that peer for one export. An authenticated
  session alone gives no access to actors.

## Discover a peer when its address changes

A fixed `seed` is enough when the listener address is known. For a moving
endpoint, declare `discover(peer_id, server_name)` on the dialing node and
choose where it receives address hints. Configure the other end to allow
the dialer. A seed takes precedence over discovered addresses.

| How peers meet | What to configure |
| --- | --- |
| Shared rendezvous node | Each worker seeds the rendezvous node and calls `introduce(hub_id)`. On the hub, call `introduce(worker_id)` for each consenting worker. Select the intended remote workers with `discover`. |
| Same IPv4 LAN | Use `multicast(group, interface)` on participating nodes. Pick one IPv4 group in `239.0.0.0/8` and a nonzero UDP port. Select peers with `discover`. |

For example, to connect west to east through a hub, west can chain
`.seed(hub_id, hub_addr, hub_name).introduce(hub_id).discover(east_id, east_name)`.
East connects to the hub the same way, allows west and can opt into
discovery of west. The hub calls `.introduce(west_id).introduce(east_id)`.
Workers need mutually reachable listener addresses. A hub may introduce
up to 256 peers.

Multicast announces the certificate fingerprint and listening port to
other devices on that link. Treat announcements and introductions as
hints. Direct connections still verify the expected leaf and server name.
Peers exchange only exports the caller is allowed to use. A rendezvous
node never relays the actor's traffic. Keep a `Node` or a remote handle
alive for as long as you need its listener.

## Run the actors on separate machines

The same example has two command modes. On each machine, prepare a private
directory with four DER files. The example expects each leaf to be signed
directly by the trusted root.

| File | Contents |
| --- | --- |
| `ca.der` | The trusted root certificate |
| `cert.der` | This machine’s leaf certificate |
| `key.der` | This machine’s private key, kept on this machine |
| `peer.der` | A trusted copy of the other machine’s public leaf certificate |

Replace `192.0.2.1:7400` with a reachable address on the counter host.
Replace `counter.example` with a name on the server certificate. Keep
the first terminal open. Press Enter to stop the server.

```shell
# On the counter host
cargo run --locked -p acton-reactive --features distributed --example distributed_counter -- serve 192.0.2.1:7400 ./counter
```

```shell
# On the reporter host
cargo run --locked -p acton-reactive --features distributed --example distributed_counter -- report 192.0.2.1:7400 counter.example ./sender 21
```

Run the reporter twice against a fresh counter. The first process prints
`The remote counter returned 21.` and the second prints
`The remote counter returned 42.` The managed counter holds its state in
memory. For recovery across server restarts see [Durable actors](/docs/distributed/durable-actors).

## Send from an actor handler

In `examples/distributed_counter/main.rs`, `publish` grants two operations
on the receiving actor. The `Reporter` handler clones the remote handle
before starting its asynchronous work. It forwards the result, including a
possible `DeliveryError`, to its local caller.

The local `exchange` demonstration runs both nodes on the same scheduler
using an ephemeral port for each listener. The separate commands use
the same `publish` and `start_reporter` functions on different runtimes.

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

`reporter.ask(Record(42)).await??` first handles a local `AskError` and
then the network result. `Record` stays local. Only `Add` and `Read` cross
the connection. They are two separate operations, so other writers may
change the total between them. Use a single request with a mutating handler
when you need the total produced by one specific addition.

This reporter handles one measurement at a time. Its mutable handler
waits for both network exchanges. Avoid cyclic requests when the remote
handler needs another turn of the sending actor to make progress.

`#[acton_message(wire)]` derives serialization. `RemoteMessage` identifies
a one-way operation. A query implements both `Request` and `RemoteRequest`.
Keep each wire name stable across Rust module renames and version it when
the payload or expected reply changes.

The URI identifies the logical actor. Its canonical form excludes query and
fragment. Do not use either to distinguish tenants or grant access. A local
`Ern` still identifies an actor within a runtime. The application chooses
the mapping between these names.

## Resolve restarts and failures

| Operation | What success means |
| --- | --- |
| `client.wait_connected(id, timeout)` | The peer has an authenticated session. |
| `remote.wait_available(timeout)` | One peer currently advertises this URI. |
| `remote.send(message)` | The remote inbox accepted the message. Processing can still fail. |
| `remote.ask(request)` | A matching reply decoded successfully. |
| `host.withdraw(&uri)` | A manual export stopped admitting new calls. Earlier calls can finish. |

An `Export::actor` names one incarnation. Use `Export::supervised` with a
`SupervisedChild` to follow replacements and expect `Unavailable` during
restart. Each registration gets a fresh grant, so a delayed call for an
old registration cannot silently reach its replacement.

To restart on an eligible machine, use [distributed supervision](/docs/distributed/placement).
Call `client.placed_actor(&plan)?` for a reference restricted to the
placement voters.

A stored `RemoteActor` resolves the address on each call. `NoRoute` means
no authorized offer is available. `Ambiguous` means multiple peers offer it.
Choose `client.actor_at(peer, &uri)` when the destination is known.
`Busy` means a bounded queue or in-flight limit filled. Use backoff or
apply pressure at the producer.

A timeout or disconnect leaves the outcome uncertain. Ordinary remote
calls never automatically replay. Use an application idempotency key or
[an ordered actor](/docs/distributed/durable-actors) for mutations that
must survive a lost reply.

## Size and lifecycle limits

A node has 128 export slots, including reservations for durable actors.
Each session allows 32 simultaneous calls in each direction. The JSON
frame limit is 256 KiB including the protocol envelope. Use finite numbers
and bounded payloads. `send` and `ask` default to five seconds. The
`*_with_timeout` variants cap an attempt at sixty seconds.

`NodeConfig::with_clock` accepts a monotonic clock for timeouts and reconnects.
Certificate validity still uses wall time. `node.shutdown().await` stops the
node. `app.shutdown_all().await` joins the runtime’s nodes and stops its actors.
For a device behind a trusted gateway, see [Device links](/docs/distributed/device-links).

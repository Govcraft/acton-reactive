//! An authenticated send and request over two separate loopback listeners.
//! Run with `cargo run -p acton-reactive --features distributed --example distributed_counter`.

#[path = "../support/peers.rs"]
mod peers;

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

#[acton_main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let [server, reader] = peers::identities();
    exchange(server, reader, peers::loopback(), peers::name()).await
}

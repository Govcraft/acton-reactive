//! A Reporter actor sends to a Counter actor over mutually authenticated TCP.
//! Without arguments, both live on loopback. Use `serve` and `report` for two hosts.

#[path = "../support/peers.rs"]
mod peers;
mod roles;
#[cfg(test)]
mod tests;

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

#[acton_main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        let [server, reader] = peers::identities();
        return exchange(server, reader, peers::loopback(), peers::name()).await;
    }

    let mut app = ActonApp::launch_async().await;
    let result = roles::run(&mut app, &args).await;
    app.shutdown_all().await?;
    result
}

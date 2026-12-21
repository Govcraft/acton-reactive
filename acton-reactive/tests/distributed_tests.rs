//! Real loopback TLS, discovery, dispatch and lifecycle contracts.
#![cfg(feature = "distributed")]

#[path = "support/peers.rs"]
mod peers;

use std::{net::TcpListener, time::Duration};

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Export, NodeConfig, RemoteMessage},
    prelude::*,
};
use acton_test::prelude::*;
use peers::{identities, loopback, name};

const WAIT: Duration = Duration::from_secs(5);
const ADDRESS: &str = "agent://lab.example/counters/count_01h455vb4pex5vsknk084sn02q";

fn uri() -> AgentUri {
    AgentUri::parse(ADDRESS).unwrap()
}

#[acton_actor]
struct Counter {
    count: u64,
}

#[acton_message(wire)]
struct Increment(u64);

impl RemoteMessage for Increment {
    const MESSAGE_TYPE: &'static str = "test.increment.v1";
}

#[acton_message(wire)]
struct Read;

impl Request for Read {
    type Response = u64;
}

impl RemoteRequest for Read {
    const MESSAGE_TYPE: &'static str = "test.read.v1";
}

#[acton_message(wire)]
struct Silent;

impl Request for Silent {
    type Response = u64;
}

impl RemoteRequest for Silent {
    const MESSAGE_TYPE: &'static str = "test.silent.v1";
}

async fn start_counter(runtime: &mut ActorRuntime) -> ActorHandle {
    let mut actor = runtime.new_actor::<Counter>();
    actor
        .mutate_on::<Increment>(|actor, ctx| {
            actor.model.count += ctx.message().0;
            Reply::ready()
        })
        .mutate_on::<Read>(|actor, ctx| {
            let reply = ctx.reply_envelope();
            let value = actor.model.count;
            Reply::pending(async move {
                reply.send(value).await;
            })
        })
        .mutate_on::<Silent>(|_, _| Reply::ready());
    actor.start().await
}

#[acton_test]
async fn remote_send_and_ask_follow_the_authenticated_address_until_shutdown() -> anyhow::Result<()>
{
    let [first, second] = identities();
    let mut server = ActonApp::launch_async().await;
    let mut client = ActonApp::launch_async().await;
    let counter = start_counter(&mut server).await;
    let host = server.start_node(NodeConfig::new(loopback(), first).allow(second.id()))?;
    let peer = client.start_node(NodeConfig::new(loopback(), second).seed(
        host.id(),
        host.local_addr(),
        name(),
    ))?;
    let annotated = AgentUri::parse(&format!("{ADDRESS}?version=2#read"))?;
    let remote = peer.actor(&annotated);
    assert_eq!(remote.address(), ADDRESS);
    assert_eq!(remote.peer(), Err(DeliveryError::NoRoute));
    host.export(
        Export::actor(&uri(), counter.clone())
            .allow(peer.id())
            .message::<Increment>()?
            .request::<Read>()?
            .request::<Silent>()?,
    )?;
    assert_eq!(remote.wait_available(WAIT).await?, host.id());
    assert_eq!(peer.peers(), [host.id()]);
    assert_eq!(host.peers(), [peer.id()]);
    assert_eq!(remote.ask(Read).await?, 0);
    remote.send(Increment(42)).await?;
    assert_eq!(remote.ask(Read).await?, 42);
    assert_eq!(remote.ask(Silent).await, Err(DeliveryError::NoReply));
    let wrong = AgentUri::parse(&ADDRESS.replace("lab.example", "elsewhere.example"))?;
    assert_eq!(
        peer.actor(&wrong).ask(Read).await,
        Err(DeliveryError::NoRoute)
    );
    counter.stop().await?;
    assert_eq!(remote.ask(Read).await, Err(DeliveryError::Unavailable));
    let addr = host.local_addr();
    server.shutdown_all().await?;
    assert_eq!(host.peers(), []);
    drop(TcpListener::bind(addr)?);
    client.shutdown_all().await?;
    assert_eq!(remote.peer(), Err(DeliveryError::Shutdown));
    Ok(())
}

#[acton_test]
async fn registration_is_explicit_scoped_and_revocable() -> anyhow::Result<()> {
    let [first, second, third] = identities();
    let mut app = ActonApp::launch_async().await;
    let host = app.start_node(
        NodeConfig::new(loopback(), first)
            .allow(second.id())
            .allow(third.id()),
    )?;
    let connect = |id| {
        app.start_node(NodeConfig::new(loopback(), id).seed(host.id(), host.local_addr(), name()))
    };
    let reader = connect(second)?;
    let other = connect(third)?;
    let route = || {
        Export::gateway(&uri())
            .allow(reader.id())
            .forward::<Read, _, _>(|_, _| async { Ok(21) })
    };
    assert_eq!(
        host.export(Export::gateway(&uri()).allow(reader.id())),
        Err(DeliveryError::Denied)
    );
    assert!(matches!(
        route()?.forward::<Read, _, _>(|_, _| async { Ok(9) }),
        Err(DeliveryError::Duplicate)
    ));
    host.export(route()?)?;
    assert_eq!(host.export(route()?), Err(DeliveryError::Duplicate));
    let remote = reader.actor(&uri());
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Read).await?, 21);
    assert_eq!(remote.ask(Silent).await, Err(DeliveryError::Denied));
    assert_eq!(remote.send(Increment(2)).await, Err(DeliveryError::Denied));
    let marker = AgentUri::parse(&ADDRESS.replace("counters", "public"))?;
    host.export(
        Export::gateway(&marker)
            .allow(other.id())
            .forward::<Read, _, _>(|peer, _| async move { Ok(u64::from(peer.as_bytes()[0])) })?,
    )?;
    other.actor(&marker).wait_available(WAIT).await?;
    assert_eq!(
        other.actor(&marker).ask(Read).await?,
        u64::from(other.id().as_bytes()[0])
    );
    assert_eq!(other.actor(&uri()).peer(), Err(DeliveryError::NoRoute));
    assert!(host.withdraw(&uri()));
    assert!(!host.withdraw(&uri()));
    assert!(matches!(
        remote.ask(Read).await,
        Err(DeliveryError::StaleRoute | DeliveryError::NoRoute)
    ));
    app.shutdown_all().await
}

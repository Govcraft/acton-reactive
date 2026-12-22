//! Real loopback TLS, discovery, dispatch and lifecycle contracts.
#![cfg(feature = "distributed")]

#[path = "../examples/support/peers.rs"]
mod peers;

use std::{net::TcpListener, sync::Arc, time::Duration};

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Export, NodeConfig, RemoteMessage, ServerName},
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

#[acton_message(wire)]
struct Echo(u64);

impl Request for Echo {
    type Response = u64;
}

impl RemoteRequest for Echo {
    const MESSAGE_TYPE: &'static str = "test.echo.v1";
}

#[acton_test]
async fn calls_are_correlated_across_reverse_completion_cancellation_and_timeout(
) -> anyhow::Result<()> {
    let [first, second] = identities();
    let mut app = ActonApp::launch_async().await;
    let host = app.start_node(NodeConfig::new(loopback(), first).allow(second.id()))?;
    let clock = Arc::new(ManualClock::new());
    let peer = app.start_node(
        NodeConfig::new(loopback(), second)
            .seed(host.id(), host.local_addr(), name())
            .with_clock(clock.clone()),
    )?;
    let (requests, mut observed) = runtime::mpsc::channel(8);
    host.export(
        Export::gateway(&uri())
            .allow(peer.id())
            .forward::<Echo, _, _>(move |_, Echo(value)| {
                let requests = requests.clone();
                async move {
                    let (release, answer) = futures_channel::oneshot::channel();
                    requests.send((value, release)).await.unwrap();
                    answer.await.map_err(|_| DeliveryError::NoReply)
                }
            })?,
    )?;
    let remote = peer.actor(&uri());
    runtime::time::timeout(WAIT, remote.wait_available(WAIT)).await??;
    let issue = |value| {
        let remote = remote.clone();
        runtime::spawn(async move {
            remote
                .ask_with_timeout(Echo(value), Duration::from_secs(1))
                .await
        })
    };
    let first_call = issue(1);
    let Some((1, finish_first)) = runtime::time::timeout(WAIT, observed.recv()).await? else {
        panic!("missing first request")
    };
    let second_call = issue(2);
    let Some((2, finish_second)) = runtime::time::timeout(WAIT, observed.recv()).await? else {
        panic!("missing second request")
    };
    finish_second.send(222).unwrap();
    assert_eq!(runtime::time::timeout(WAIT, second_call).await??, Ok(222));
    assert!(!first_call.is_finished());
    finish_first.send(111).unwrap();
    assert_eq!(runtime::time::timeout(WAIT, first_call).await??, Ok(111));

    let waiting = issue(3);
    let Some((3, late)) = runtime::time::timeout(WAIT, observed.recv()).await? else {
        panic!("missing third request")
    };
    clock.advance(Duration::from_secs(1));
    assert_eq!(
        runtime::time::timeout(WAIT, waiting).await??,
        Err(DeliveryError::Timeout)
    );
    late.send(333).unwrap();
    let cancelled = issue(4);
    let Some((4, ignored)) = runtime::time::timeout(WAIT, observed.recv()).await? else {
        panic!("missing fourth request")
    };
    cancelled.abort();
    assert!(runtime::time::timeout(WAIT, cancelled)
        .await?
        .unwrap_err()
        .is_cancelled());
    ignored.send(444).unwrap();
    let after = issue(5);
    let Some((5, finish_after)) = runtime::time::timeout(WAIT, observed.recv()).await? else {
        panic!("missing final request")
    };
    finish_after.send(555).unwrap();
    assert_eq!(runtime::time::timeout(WAIT, after).await??, Ok(555));
    app.shutdown_all().await
}

#[acton_test]
async fn one_logical_handle_reconnects_without_replaying_an_interrupted_call() -> anyhow::Result<()>
{
    let [first, second] = identities();
    let mut app = ActonApp::launch_async().await;
    let host = app.start_node(NodeConfig::new(loopback(), first.clone()).allow(second.id()))?;
    let peer = app.start_node(NodeConfig::new(loopback(), second).seed(
        host.id(),
        host.local_addr(),
        name(),
    ))?;
    let received = Arc::new(runtime::sync::SetOnce::new());
    let mark = received.clone();
    host.export(
        Export::gateway(&uri())
            .allow(peer.id())
            .forward::<Read, _, _>(move |_, _| {
                let mark = mark.clone();
                async move {
                    mark.set(()).unwrap();
                    std::future::pending().await
                }
            })?,
    )?;
    let remote = peer.actor(&uri());
    remote.wait_available(WAIT).await?;
    let copy = remote.clone();
    let pending = runtime::spawn(async move { copy.ask(Read).await });
    runtime::time::timeout(WAIT, received.wait()).await?;
    host.shutdown().await;
    assert_eq!(
        runtime::time::timeout(WAIT, pending).await??,
        Err(DeliveryError::Disconnected)
    );
    peer.wait_disconnected(host.id(), WAIT).await?;
    assert_eq!(remote.ask(Read).await, Err(DeliveryError::NoRoute));
    let restarted = app.start_node(NodeConfig::new(host.local_addr(), first).allow(peer.id()))?;
    let attempts = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let count = attempts.clone();
    restarted.export(
        Export::gateway(&uri())
            .allow(peer.id())
            .forward::<Read, _, _>(move |_, _| {
                let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move { Ok(n) }
            })?,
    )?;
    assert_eq!(remote.wait_available(WAIT).await?, restarted.id());
    assert_eq!(remote.ask(Read).await?, 0);
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
    app.shutdown_all().await
}

#[acton_test]
async fn misconfigured_pins_dns_and_untrusted_clients_cannot_obtain_grants() -> anyhow::Result<()> {
    let [host, wrong, bad_pin, bad_name, unlisted, valid] = identities();
    let [foreign] = identities();
    let mut app = ActonApp::launch_async().await;
    let node = app.start_node(
        NodeConfig::new(loopback(), host)
            .allow(bad_pin.id())
            .allow(bad_name.id())
            .allow(foreign.id())
            .allow(valid.id()),
    )?;
    let connect = |identity, expected, name| {
        app.start_node(NodeConfig::new(loopback(), identity).seed(
            expected,
            node.local_addr(),
            name,
        ))
    };
    node.export(
        Export::gateway(&uri())
            .allow(bad_pin.id())
            .allow(bad_name.id())
            .allow(foreign.id())
            .allow(valid.id())
            .forward::<Read, _, _>(|_, _| async { Ok(5) })?,
    )?;
    let clients = [
        connect(bad_pin, wrong.id(), name())?,
        connect(bad_name, node.id(), ServerName::try_from("wrong.example")?)?,
        connect(unlisted, node.id(), name())?,
        connect(foreign, node.id(), name())?,
    ];
    let allowed = connect(valid, node.id(), name())?;
    allowed.wait_connected(node.id(), WAIT).await?;
    allowed.actor(&uri()).wait_available(WAIT).await?;
    assert_eq!(allowed.actor(&uri()).ask(Read).await?, 5);
    let checks = clients.iter().map(|client| async {
        assert_eq!(
            client
                .actor(&uri())
                .wait_available(Duration::from_millis(250))
                .await,
            Err(DeliveryError::Timeout)
        );
    });
    futures_util::future::join_all(checks).await;
    app.shutdown_all().await
}

#[acton_test]
async fn duplicate_addresses_require_selection_and_disappear_on_disconnect() -> anyhow::Result<()> {
    let [first, second, third] = identities();
    let mut app = ActonApp::launch_async().await;
    let one = app.start_node(NodeConfig::new(loopback(), first).allow(third.id()))?;
    let two = app.start_node(NodeConfig::new(loopback(), second).allow(third.id()))?;
    let peer = app.start_node(
        NodeConfig::new(loopback(), third)
            .seed(one.id(), one.local_addr(), name())
            .seed(two.id(), two.local_addr(), name()),
    )?;
    for (index, host) in [(1, &one), (2, &two)] {
        host.export(
            Export::gateway(&uri())
                .allow(peer.id())
                .forward::<Read, _, _>(move |_, _| async move { Ok(index) })?,
        )?;
        let selected = peer.actor_at(host.id(), &uri());
        selected.wait_available(WAIT).await?;
        assert_eq!(selected.ask(Read).await?, index);
    }
    let remote = peer.actor(&uri());
    assert_eq!(remote.ask(Read).await, Err(DeliveryError::Ambiguous));
    one.shutdown().await;
    peer.wait_disconnected(one.id(), WAIT).await?;
    assert_eq!(remote.ask(Read).await?, 2);
    app.shutdown_all().await
}

#[acton_test]
async fn a_supervised_export_follows_replacements_and_a_fixed_export_does_not() -> anyhow::Result<()>
{
    let [first, second] = identities();
    let mut app = ActonApp::launch_async().await;
    let host = app.start_node(NodeConfig::new(loopback(), first).allow(second.id()))?;
    let peer = app.start_node(NodeConfig::new(loopback(), second).seed(
        host.id(),
        host.local_addr(),
        name(),
    ))?;
    let parent = app
        .new_supervisor::<Counter>(SupervisionStrategy::OneForOne)
        .start()
        .await;
    let config = ActorConfig::for_supervised_child("worker", parent.clone(), None)?
        .with_restart_policy(RestartPolicy::Permanent);
    let mut child = parent
        .supervise_with(&app, config, |actor: &mut ManagedActor<Idle, Counter>| {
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
                });
        })
        .await?;
    let original = runtime::time::timeout(WAIT, child.wait_running()).await??;
    let address = AgentUri::parse(&ADDRESS.replace("counters", "fixed"))?;
    host.export(
        Export::supervised(&uri(), child.clone())
            .allow(peer.id())
            .message::<Increment>()?
            .request::<Read>()?,
    )?;
    host.export(
        Export::actor(&address, original.clone())
            .allow(peer.id())
            .request::<Read>()?,
    )?;
    let tracked = peer.actor(&uri());
    let fixed = peer.actor(&address);
    tracked.wait_available(WAIT).await?;
    fixed.wait_available(WAIT).await?;
    tracked.send(Increment(9)).await?;
    assert_eq!(fixed.ask(Read).await?, 9);
    original.stop().await?;
    runtime::time::timeout(
        WAIT,
        child.wait_for(|status| {
            status.generation() != RestartGeneration::FIRST
                && status.state() == SupervisionState::Running
        }),
    )
    .await??;
    assert_eq!(tracked.ask(Read).await?, 0);
    assert_eq!(fixed.ask(Read).await, Err(DeliveryError::Unavailable));
    app.shutdown_all().await
}

#[acton_message(wire)]
struct TextEcho(String);

impl Request for TextEcho {
    type Response = String;
}

impl RemoteRequest for TextEcho {
    const MESSAGE_TYPE: &'static str = "test.text_echo.v1";
}

#[acton_test]
async fn oversized_requests_and_replies_fail_only_the_affected_call() -> anyhow::Result<()> {
    let [a, b] = identities();
    let mut app = ActonApp::launch_async().await;
    let host = app.start_node(NodeConfig::new(loopback(), a).allow(b.id()))?;
    let client =
        app.start_node(NodeConfig::new(loopback(), b).seed(host.id(), host.local_addr(), name()))?;
    host.export(
        Export::gateway(&uri())
            .allow(client.id())
            .forward::<TextEcho, _, _>(|_, message| async move {
                if message.0 == "expand" {
                    Ok("x".repeat(256 * 1024))
                } else {
                    Ok(message.0)
                }
            })?,
    )?;
    let remote = client.actor(&uri());
    remote.wait_available(WAIT).await?;
    for input in ["x".repeat(256 * 1024), "expand".to_owned()] {
        assert_eq!(
            remote.ask(TextEcho(input)).await,
            Err(DeliveryError::TooLarge)
        );
        assert_eq!(remote.ask(TextEcho("ok".into())).await?, "ok");
    }
    app.shutdown_all().await
}

#[acton_test]
async fn local_exports_require_explicit_grants_and_observe_ordinary_limits() -> anyhow::Result<()> {
    let [identity, other] = identities();
    let mut app = ActonApp::launch_async().await;
    let node = app.start_node(NodeConfig::new(loopback(), identity).allow(other.id()))?;
    let counter = start_counter(&mut app).await;
    let local = node.actor_at(node.id(), &uri());
    node.export(
        Export::actor(&uri(), counter.clone())
            .allow(other.id())
            .request::<Read>()?,
    )?;
    assert_eq!(local.ask(Read).await, Err(DeliveryError::NoRoute));
    assert!(node.withdraw(&uri()));
    let waiting = runtime::spawn({
        let local = local.clone();
        async move { local.wait_available(WAIT).await }
    });
    node.export(
        Export::actor(&uri(), counter)
            .allow(node.id())
            .message::<Increment>()?
            .request::<Read>()?,
    )?;
    assert_eq!(waiting.await??, node.id());
    assert_eq!(node.actor(&uri()).peer()?, node.id());
    local.send(Increment(23)).await?;
    assert_eq!(local.ask(Read).await?, 23);
    assert_eq!(local.ask(Silent).await, Err(DeliveryError::Denied));
    assert_eq!(
        local.ask(TextEcho("x".repeat(256 * 1024))).await,
        Err(DeliveryError::TooLarge)
    );
    assert!(node.withdraw(&uri()));
    assert_eq!(local.peer(), Err(DeliveryError::NoRoute));
    app.shutdown_all().await
}

#[acton_test]
async fn one_rendezvous_node_introduces_two_workers_without_relaying_actor_traffic(
) -> anyhow::Result<()> {
    let [hub, a, b, outsider] = identities();
    let mut app = ActonApp::launch_async().await;
    let directory = app.start_node(
        NodeConfig::new(loopback(), hub)
            .introduce(a.id())
            .introduce(b.id())
            .introduce(outsider.id()),
    )?;
    let via = |identity| {
        NodeConfig::new(loopback(), identity)
            .seed(directory.id(), directory.local_addr(), name())
            .introduce(directory.id())
    };
    let left = app.start_node(via(a).discover(b.id(), name()))?;
    let right = app.start_node(via(b).allow(left.id()))?;
    let stranger = app.start_node(via(outsider).allow(left.id()))?;
    stranger.wait_connected(directory.id(), WAIT).await?;
    left.wait_connected(right.id(), WAIT).await?;
    let remote = left.actor(&uri());
    right.export(
        Export::actor(&uri(), start_counter(&mut app).await)
            .allow(left.id())
            .message::<Increment>()?
            .request::<Read>()?,
    )?;
    assert_eq!(remote.wait_available(WAIT).await?, right.id());
    assert_eq!(directory.actor(&uri()).peer(), Err(DeliveryError::NoRoute));
    assert_eq!(stranger.peers(), [directory.id()]);
    assert!(!left.peers().contains(&stranger.id()));
    directory.shutdown().await;
    remote.send(Increment(42)).await?;
    assert_eq!(remote.ask(Read).await?, 42);
    app.shutdown_all().await
}

#[acton_test]
async fn introductions_follow_a_restarted_peer_on_a_new_port() -> anyhow::Result<()> {
    let [hub, a, b] = identities();
    let mut app = ActonApp::launch_async().await;
    let directory = app.start_node(
        NodeConfig::new(loopback(), hub)
            .introduce(a.id())
            .introduce(b.id()),
    )?;
    let via = |identity| {
        NodeConfig::new(loopback(), identity)
            .seed(directory.id(), directory.local_addr(), name())
            .introduce(directory.id())
    };
    let client = app.start_node(via(a).discover(b.id(), name()))?;
    let old = app.start_node(via(b.clone()).allow(client.id()))?;
    client.wait_connected(old.id(), WAIT).await?;
    let address = old.local_addr();
    let reserved = TcpListener::bind(loopback())?;
    let replacement = reserved.local_addr()?;
    old.shutdown().await;
    drop(reserved);
    let next = app.start_node(
        NodeConfig::new(replacement, b.clone())
            .seed(directory.id(), directory.local_addr(), name())
            .introduce(directory.id())
            .allow(client.id()),
    )?;
    assert_ne!(next.local_addr(), address);
    let remote = client.actor(&uri());
    next.export(
        Export::actor(&uri(), start_counter(&mut app).await)
            .allow(client.id())
            .request::<Read>()?,
    )?;
    assert_eq!(remote.wait_available(WAIT).await?, b.id());
    assert_eq!(remote.ask(Read).await?, 0);
    app.shutdown_all().await
}

#[acton_test]
async fn local_multicast_finds_only_allowed_endpoints_without_any_seed() -> anyhow::Result<()> {
    use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
    let [a, b, c, d] = identities();
    let mut app = ActonApp::launch_async().await;
    let interface = Ipv4Addr::LOCALHOST;
    let port = UdpSocket::bind(loopback())?.local_addr()?.port();
    let group = SocketAddrV4::new(Ipv4Addr::new(239, 192, 42, 11), port);
    assert!(app
        .start_node(
            NodeConfig::new(loopback(), a.clone())
                .multicast(SocketAddrV4::new(interface, port), interface)
        )
        .is_err());
    let config = |key| NodeConfig::new(loopback(), key).multicast(group, interface);
    let reader = app.start_node(config(a).discover(b.id(), name()).discover(d.id(), name()))?;
    let adjacent = app.start_node(
        config(d)
            .multicast(
                SocketAddrV4::new(Ipv4Addr::new(239, 192, 42, 12), port),
                interface,
            )
            .allow(reader.id()),
    )?;
    let other = app.start_node(config(c).allow(reader.id()))?;
    let host = app.start_node(config(b).allow(reader.id()))?;
    host.export(
        Export::actor(&uri(), start_counter(&mut app).await)
            .allow(reader.id())
            .message::<Increment>()?
            .request::<Read>()?,
    )?;
    let remote = reader.actor(&uri());
    assert_eq!(remote.wait_available(WAIT).await?, host.id());
    assert_eq!(other.peers(), []);
    assert_eq!(
        reader
            .wait_connected(adjacent.id(), Duration::from_millis(180))
            .await,
        Err(DeliveryError::Timeout)
    );
    assert_eq!(reader.peers(), [host.id()]);
    remote.send(Increment(11)).await?;
    assert_eq!(remote.ask(Read).await?, 11);
    app.shutdown_all().await
}

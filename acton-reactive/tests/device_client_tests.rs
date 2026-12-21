//! Device-initiated requests through per-peer grants and authenticated nodes.
#![cfg(all(feature = "distributed", feature = "portable"))]

#[path = "../examples/support/peers.rs"]
mod peers;

use std::{
    future::{pending, ready, Future},
    pin::pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Waker},
    time::Duration,
};

use acton_reactive::{
    distributed::{AgentUri, DeviceGateway, Export, NodeConfig, RemoteMessage},
    portable::{
        self,
        link::{Frame, Route, MAX_FRAME_LEN, MAX_PAYLOAD_LEN},
        routing::{
            wire::{Fragment, Part, CHUNK, DIRECTORY},
            ActorRef, Client, Error, Exchange, Payload, Rpc,
        },
    },
    prelude::*,
};
use acton_test::prelude::*;
use futures_util::lock::Mutex;
use peers::{identities, loopback, name};

const URI: &str = "agent://lab.example/counters/count_01h455vb4pex5vsknk084sn02q";
const OTHER: &str = "agent://lab.example/counters/count_01h455vb4pex5vsknk084sn02r";
const WAIT: Duration = Duration::from_secs(5);

struct Link<'a, const MAX: usize>(&'a Mutex<DeviceGateway<MAX>>);
impl<const MAX: usize> Exchange for Link<'_, MAX> {
    async fn exchange(
        &mut self,
        request: Frame<'_>,
        response: &mut [u8; MAX_FRAME_LEN],
    ) -> Result<usize, Error> {
        self.0.lock().await.exchange(request, response).await
    }
}

struct Echo([u8; 180]);

impl portable::Request for Echo {
    type Response = [u8; 180];
}
impl Rpc for Echo {
    const NAME: &'static str = "echo.v1";
}
impl Payload for Echo {
    fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        self.0.encode(out)
    }
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        Payload::decode(bytes).map(Self)
    }
}

#[acton_test]
async fn fragmented_requests_follow_grant_changes_and_reject_unregistered_uris(
) -> anyhow::Result<()> {
    let mut gateway = DeviceGateway::<256>::new();
    for uri in ["agent://bad", "bad", &format!("{URI}?v=1")] {
        assert_eq!(
            gateway.register::<Echo, _, _>(uri, |echo| ready(Ok(echo.0))),
            Err(Error::Invalid)
        );
    }
    gateway.register::<Echo, _, _>(URI, |echo| ready(Ok(echo.0)))?;
    assert_eq!(
        gateway.register::<Echo, _, _>(URI, |echo| ready(Ok(echo.0))),
        Err(Error::Conflict)
    );
    let gateway = Mutex::new(gateway);
    let client = Client::<_, 256>::new(Link(&gateway), 17)?;
    let mut actor = ActorRef::<Echo, _, 256>::remote(&client, URI)?;
    let bytes = std::array::from_fn(|i| u8::try_from(i).unwrap());
    assert_eq!(client.ask(OTHER, Echo(bytes)).await, Err(Error::Denied));
    assert_eq!(actor.ask(Echo(bytes)).await?, bytes);
    {
        let mut grants = gateway.lock().await;
        grants.withdraw::<Echo>(URI)?;
        grants.register::<Echo, _, _>(OTHER, |_| ready(Ok([5; 180])))?;
        grants.register::<Echo, _, _>(URI, |echo| ready(Ok(echo.0.map(|n| n + 1))))?;
    }
    assert_eq!(actor.ask(Echo(bytes)).await?, bytes.map(|n| n + 1));
    client.reconnect(18)?;
    assert_eq!(actor.ask(Echo(bytes)).await?, bytes.map(|n| n + 1));
    gateway.lock().await.withdraw::<Echo>(URI)?;
    assert_eq!(actor.ask(Echo(bytes)).await, Err(Error::Denied));
    Ok(())
}

#[acton_test]
async fn oversized_messages_fail_before_the_handler_runs() -> anyhow::Result<()> {
    let mut gateway = DeviceGateway::<128>::new();
    gateway.register::<Echo, _, _>(URI, |_| async { panic!("oversize reached a handler") })?;
    let gateway = Mutex::new(gateway);
    let client = Client::<_, 256>::new(Link(&gateway), 1)?;
    assert_eq!(client.ask(URI, Echo([0; 180])).await, Err(Error::TooLarge));
    Ok(())
}

async fn send<'a>(
    gateway: &mut DeviceGateway<256>,
    route: Route,
    id: u32,
    part: Part<'_>,
    buffer: &'a mut [u8; MAX_FRAME_LEN],
) -> Part<'a> {
    let mut body = [0; MAX_PAYLOAD_LEN];
    let frame = Frame::request(route, id, part.encode(&mut body)).unwrap();
    let len = gateway.exchange(frame, buffer).await.unwrap();
    let reply = Frame::decode(&buffer[..len]).unwrap();
    assert!(reply.is_response_to(frame));
    Part::decode(reply.payload()).unwrap()
}

async fn discover(gateway: &mut DeviceGateway<256>, session: u32) -> Route {
    let route = Route::new(session, DIRECTORY, 1).unwrap();
    let mut body = [0; 128];
    let n = portable::routing::wire::selector(URI, Echo::NAME, &mut body).unwrap();
    let mut offset = 0;
    let mut buf = [0; MAX_FRAME_LEN];
    loop {
        let bytes = Fragment::at(&body[..n], offset).unwrap();
        match send(gateway, route, 1, Part::Resolve(bytes), &mut buf).await {
            Part::Continue(n) => offset = n,
            Part::Output(f) => {
                let [alias, lo, hi] = *f.bytes() else {
                    panic!("invalid grant")
                };
                return Route::new(session, alias, u16::from_le_bytes([lo, hi])).unwrap();
            }
            part => panic!("unexpected {part:?}"),
        }
    }
}

#[acton_test]
async fn reordered_or_changed_fragments_cannot_mix_or_repeat_work() -> anyhow::Result<()> {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let mut gateway = DeviceGateway::<256>::new();
    gateway.register::<Echo, _, _>(URI, move |e| {
        calls.fetch_add(1, Ordering::SeqCst);
        ready(Ok(e.0))
    })?;
    let mut buf = [0; MAX_FRAME_LEN];
    let route = discover(&mut gateway, 3).await;
    let bytes = [9; 180];
    let step = u16::try_from(CHUNK)?;
    let part = |i| Part::Invoke(Fragment::at(&bytes, step * i).unwrap());
    assert_eq!(
        send(&mut gateway, route, 2, part(1), &mut buf).await,
        Part::Failed(Error::OutOfOrder)
    );
    for _ in 0..2 {
        assert_eq!(
            send(&mut gateway, route, 2, part(0), &mut buf).await,
            Part::Continue(step)
        );
    }
    let changed = Part::Invoke(Fragment::at(&[10; 180], 0)?);
    assert_eq!(
        send(&mut gateway, route, 2, changed, &mut buf).await,
        Part::Failed(Error::Conflict)
    );
    assert_eq!(
        send(&mut gateway, route, 2, part(2), &mut buf).await,
        Part::Failed(Error::OutOfOrder)
    );
    for i in [1, 2] {
        assert_eq!(
            send(&mut gateway, route, 2, part(i), &mut buf).await,
            Part::Continue(step * (i + 1))
        );
    }
    for _ in 0..2 {
        assert_eq!(
            send(&mut gateway, route, 2, part(3), &mut buf).await,
            Part::Output(Fragment::at(&bytes, 0)?)
        );
        assert_eq!(
            send(&mut gateway, route, 2, Part::Fetch(step), &mut buf).await,
            Part::Output(Fragment::at(&bytes, step)?)
        );
    }
    let other = Route::new(3, 2, 1)?;
    assert_eq!(
        send(&mut gateway, other, 2, Part::Fetch(step), &mut buf).await,
        Part::Failed(Error::Stale)
    );
    gateway.withdraw::<Echo>(URI)?;
    assert_eq!(
        send(&mut gateway, route, 2, Part::Fetch(step), &mut buf).await,
        Part::Failed(Error::Stale)
    );
    gateway.register::<Echo, _, _>(URI, |e| ready(Ok(e.0)))?;
    assert_ne!(
        discover(&mut gateway, 4).await.generation(),
        route.generation()
    );
    assert_eq!(
        send(&mut gateway, route, 9, part(0), &mut buf).await,
        Part::Failed(Error::Stale)
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
    Ok(())
}

#[acton_test]
async fn a_lost_expiration_notice_can_be_replayed_before_dispatch() -> anyhow::Result<()> {
    let mut gateway = DeviceGateway::<256>::new();
    gateway.register::<Echo, _, _>(URI, |e| ready(Ok(e.0)))?;
    let route = discover(&mut gateway, 1).await;
    gateway.withdraw::<Echo>(URI)?;
    gateway.register::<Echo, _, _>(URI, |_| async { panic!("expired grant dispatched") })?;

    let mut buf = [0; MAX_FRAME_LEN];
    let mut offset = 0;
    loop {
        let fragment = Fragment::at(&[1; 180], offset)?;
        let part = Part::Invoke(fragment);
        if fragment.is_last() {
            for _ in 0..2 {
                assert_eq!(
                    send(&mut gateway, route, 2, part, &mut buf).await,
                    Part::Expired
                );
            }
            break;
        }
        offset = fragment.end();
        assert_eq!(
            send(&mut gateway, route, 2, part, &mut buf).await,
            Part::Continue(offset)
        );
    }
    Ok(())
}

#[acton_test]
async fn cancellation_after_dispatch_preserves_an_uncertain_outcome() -> anyhow::Result<()> {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let mut gateway = DeviceGateway::<256>::new();
    gateway.register::<Echo, _, _>(URI, move |_| {
        calls.fetch_add(1, Ordering::SeqCst);
        pending()
    })?;
    let route = discover(&mut gateway, 1).await;
    let mut buf = [0; MAX_FRAME_LEN];
    let mut offset = 0;
    loop {
        let fragment = Fragment::at(&[1; 180], offset)?;
        let part = Part::Invoke(fragment);
        if fragment.is_last() {
            assert!(pin!(send(&mut gateway, route, 2, part, &mut buf))
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
            assert_eq!(
                send(&mut gateway, route, 2, part, &mut buf).await,
                Part::Failed(Error::Uncertain)
            );
            break;
        }
        offset = fragment.end();
        assert_eq!(
            send(&mut gateway, route, 2, part, &mut buf).await,
            Part::Continue(offset)
        );
    }
    assert_eq!(count.load(Ordering::SeqCst), 1);
    Ok(())
}

#[acton_actor]
struct Meter {
    value: u8,
}

#[acton_message(wire)]
struct Set(u8);
impl RemoteMessage for Set {
    const MESSAGE_TYPE: &'static str = "meter.set.v1";
}
impl portable::Request for Set {
    type Response = ();
}
impl Rpc for Set {
    const NAME: &'static str = Self::MESSAGE_TYPE;
}
impl Payload for Set {
    fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        self.0.encode(out)
    }
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        u8::decode(bytes).map(Self)
    }
}

#[acton_message(wire)]
struct Read;
impl Request for Read {
    type Response = u8;
}
impl RemoteRequest for Read {
    const MESSAGE_TYPE: &'static str = "meter.read.v1";
}
impl portable::Request for Read {
    type Response = u8;
}
impl Rpc for Read {
    const NAME: &'static str = Self::MESSAGE_TYPE;
}
impl Payload for Read {
    fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        ().encode(out)
    }
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        <()>::decode(bytes).map(|()| Self)
    }
}

async fn meter(app: &mut ActorRuntime) -> ActorHandle {
    let mut actor = app.new_actor::<Meter>();
    actor
        .mutate_on::<Set>(|actor, ctx| {
            actor.model.value = ctx.message().0;
            Reply::ready()
        })
        .mutate_on::<Read>(|actor, ctx| {
            let reply = ctx.reply_envelope();
            let value = actor.model.value;
            Reply::pending(async move {
                reply.send(value).await;
            })
        });
    actor.start().await
}

#[acton_test]
async fn one_device_reference_survives_a_change_of_authenticated_host() -> anyhow::Result<()> {
    let [edge, first, second] = identities();
    let mut app = ActonApp::launch_async().await;
    let hub = app.start_node(
        NodeConfig::new(loopback(), edge)
            .allow(first.id())
            .allow(second.id()),
    )?;
    let uri = AgentUri::parse(URI)?;
    let remote = hub.actor(&uri);
    let mut gateway = DeviceGateway::<8>::new();
    gateway.register_message::<Set>(remote.clone(), WAIT)?;
    gateway.register_remote::<Read>(remote.clone(), WAIT)?;
    let gateway = Mutex::new(gateway);
    let client = Client::<_, 8>::new(Link(&gateway), 1)?;
    let mut actor = ActorRef::<Read, _, 8>::remote(&client, URI)?;
    assert_eq!(actor.ask(Read).await, Err(Error::Unavailable));
    for (identity, level) in [(first, 42), (second, 77)] {
        let worker = app.start_node(NodeConfig::new(loopback(), identity).seed(
            hub.id(),
            hub.local_addr(),
            name(),
        ))?;
        worker.export(
            Export::actor(&uri, meter(&mut app).await)
                .allow(hub.id())
                .message::<Set>()?
                .request::<Read>()?,
        )?;
        assert_eq!(remote.wait_available(WAIT).await?, worker.id());
        client.ask(URI, Set(level)).await?;
        assert_eq!(actor.ask(Read).await?, level);
        worker.shutdown().await;
        hub.wait_disconnected(worker.id(), WAIT).await?;
        assert_eq!(actor.ask(Read).await, Err(Error::Unavailable));
    }
    app.shutdown_all().await
}

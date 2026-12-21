//! Full path from an authenticated actor URI to a bounded device mailbox.
#![cfg(all(feature = "distributed", feature = "portable"))]

#[path = "../examples/support/peers.rs"]
mod peers;

use std::{
    future::{ready, Future},
    net::{TcpListener, TcpStream},
    num::NonZeroU32,
    slice,
    time::Duration,
};

use acton_reactive::{
    distributed::{
        AgentUri, DeliveryError, DeviceLink, DevicePayload, DeviceRequest, Export, NodeConfig,
        RemoteMessage,
    },
    portable::{
        self,
        link::{Binding, Frame, Kind, Route, HEADER_LEN, MAX_FRAME_LEN, MAX_PAYLOAD_LEN},
        Actor, Call, Control, Mailbox, ReplySlot,
    },
    prelude::*,
};
use acton_test::prelude::*;
use async_io::Async;
use futures_util::{AsyncReadExt, AsyncWriteExt};
use peers::{identities, loopback, name};

const WAIT: Duration = Duration::from_secs(5);

fn address() -> AgentUri {
    AgentUri::parse("agent://lab.example/sensors/peak_01h455vb4pex5vsknk084sn02q").unwrap()
}

#[acton_message(wire)]
struct Sample(u8);

impl RemoteMessage for Sample {
    const MESSAGE_TYPE: &'static str = "test.sample";
}

impl Request for Sample {
    type Response = u8;
}

impl RemoteRequest for Sample {
    const MESSAGE_TYPE: &'static str = "test.sample";
}

impl DevicePayload for Sample {
    fn encode_payload(&self, output: &mut [u8; MAX_PAYLOAD_LEN]) -> Result<usize, DeliveryError> {
        output[0] = self.0;
        Ok(1)
    }
}

impl DeviceRequest for Sample {
    fn decode_reply(payload: &[u8]) -> Result<u8, DeliveryError> {
        match payload {
            [value] => Ok(*value),
            _ => Err(DeliveryError::UnexpectedReply),
        }
    }
}

impl portable::Request for Sample {
    type Response = u8;
}

enum Reading {
    Push(u8),
    Ask(Call<'static, Sample>),
}

impl From<Call<'static, Sample>> for Reading {
    fn from(call: Call<'static, Sample>) -> Self {
        Self::Ask(call)
    }
}

struct Peak(u8);

impl Actor for Peak {
    type Message = Reading;

    fn handle(&mut self, message: Reading) -> impl Future<Output = Control> {
        match message {
            Reading::Push(value) => self.0 = self.0.max(value),
            Reading::Ask(call) => {
                self.0 = self.0.max(call.request.0);
                call.responder.reply(self.0).unwrap();
            }
        }
        ready(Control::Continue)
    }
}

async fn device_stream() -> anyhow::Result<(DeviceLink, Async<TcpStream>, Route)> {
    let listener = Async::<TcpListener>::bind(loopback())?;
    let (connection, accepted) = futures_util::try_join!(
        Async::<TcpStream>::connect(listener.get_ref().local_addr()?),
        listener.accept()
    )?;
    let link = DeviceLink::new(NonZeroU32::new(7).unwrap(), connection);
    Ok((link, accepted.0, Route::new(7, 1, 1)?))
}

async fn run_device(mut stream: Async<TcpStream>, route: Route) -> anyhow::Result<()> {
    static REPLY: ReplySlot<u8> = ReplySlot::new();
    let mut actor = Peak(0);
    let mailbox = Mailbox::<Reading, 1>::new();
    let (handle, inbox) = mailbox.open()?;
    let binding = Binding::new(route, handle.clone())?;
    let driver = async {
        let mut input = [0; HEADER_LEN + 1];
        let mut output = [0; MAX_FRAME_LEN];
        let mut n = 0;
        for index in 0..3 {
            stream.read_exact(&mut input).await?;
            let request = Frame::decode(&input)?;
            assert_eq!(request.correlation(), index + 1);
            match index {
                0 => {
                    assert_eq!(request.kind(), Kind::Tell);
                    n = binding
                        .try_send(request, |payload| Some(Reading::Push(payload[0])))?
                        .encode(&mut output)?;
                }
                1 => {
                    let peak = binding
                        .ask_in(request, &REPLY, |payload| Some(Sample(payload[0])))
                        .await?;
                    n = request.reply(slice::from_ref(&peak))?.encode(&mut output)?;
                }
                // Return the previous valid response under its old ID.
                _ => (),
            }
            stream.write_all(&output[..n]).await?;
        }
        handle.close();
        Ok::<(), anyhow::Error>(())
    };
    let (result, _) = futures_util::join!(driver, inbox.run(&mut actor));
    result?;
    assert_eq!(actor.0, 41);
    Ok(())
}

#[acton_test]
async fn typed_send_and_ask_reach_the_device_and_a_stale_reply_retires_the_stream(
) -> anyhow::Result<()> {
    let [a, b] = identities();
    let mut app = ActonApp::launch_async().await;
    let host = app.start_node(NodeConfig::new(loopback(), a).allow(b.id()))?;
    let peer =
        app.start_node(NodeConfig::new(loopback(), b).seed(host.id(), host.local_addr(), name()))?;
    let (link, device, route) = device_stream().await?;
    assert!(matches!(
        Export::gateway(&address()).device_request::<Sample>(link.clone(), route.next_session(1)?),
        Err(DeliveryError::StaleRoute)
    ));
    host.export(
        Export::gateway(&address())
            .allow(peer.id())
            .device_message::<Sample>(link.clone(), route)?
            .device_request::<Sample>(link, route)?,
    )?;
    let remote = peer.actor(&address());
    remote.wait_available(WAIT).await?;
    let client = async {
        remote.send(Sample(41)).await?;
        assert_eq!(remote.ask(Sample(12)).await?, 41);
        assert_eq!(remote.ask(Sample(76)).await, Err(DeliveryError::Protocol));
        assert_eq!(
            remote.ask(Sample(6)).await,
            Err(DeliveryError::Disconnected)
        );
        Ok::<_, anyhow::Error>(())
    };
    let (result, actor) = runtime::time::timeout(WAIT, async {
        futures_util::join!(client, run_device(device, route))
    })
    .await?;
    result?;
    actor?;
    app.shutdown_all().await
}

#[acton_test]
async fn cancellation_during_a_device_read_does_not_reuse_the_byte_stream() -> anyhow::Result<()> {
    let [a, b] = identities();
    let mut app = ActonApp::launch_async().await;
    let host = app.start_node(NodeConfig::new(loopback(), a).allow(b.id()))?;
    let config = NodeConfig::new(loopback(), b).seed(host.id(), host.local_addr(), name());
    let peer = app.start_node(config.clone())?;
    let (link, mut stream, route) = device_stream().await?;
    host.export(
        Export::gateway(&address())
            .allow(peer.id())
            .device_request::<Sample>(link, route)?,
    )?;
    let remote = peer.actor(&address());
    remote.wait_available(WAIT).await?;
    let pending = runtime::spawn(async move { remote.ask(Sample(2)).await });
    let mut packet = [0; HEADER_LEN + 1];
    runtime::time::timeout(WAIT, stream.read_exact(&mut packet)).await??;
    stream.write_all(&[1, 3, 1]).await?;
    assert_eq!(
        peer.actor(&address()).ask(Sample(8)).await,
        Err(DeliveryError::Busy)
    );
    peer.shutdown().await;
    assert_eq!(pending.await?, Err(DeliveryError::Disconnected));
    host.wait_disconnected(peer.id(), WAIT).await?;
    let next = app.start_node(config)?.actor(&address());
    next.wait_available(WAIT).await?;
    assert_eq!(next.ask(Sample(5)).await, Err(DeliveryError::Disconnected));
    app.shutdown_all().await
}

//! Each authenticated socket has one reader, one writer and bounded
//! independent sets of local and inbound requests.

use std::{
    collections::BTreeMap,
    io,
    net::{IpAddr, TcpListener, TcpStream},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_io::Async;
use futures_channel::oneshot;
use futures_util::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite},
    stream::{FuturesUnordered, StreamExt},
    FutureExt,
};

use super::{
    export::{valid_name, Invocation, Response},
    identity::Socket,
    node::Shared,
    wire::{self, Frame, Packet, MAX_IN_FLIGHT, MAX_WAIT},
    DeliveryError, PeerId,
};
use crate::runtime::{
    mpsc::{self, error::TrySendError},
    sync::CancellationToken,
};

const HANDSHAKE: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(2);
const IO_LIMIT: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_millis(50);

pub(super) async fn listen(node: Arc<Shared>, listener: Async<TcpListener>) {
    // At most one dialer and one live inbound socket per peer plus a
    // small allowance for handshakes, reconnects and the listener itself.
    let limit = 2 * node.config.peers.len() + 9;
    loop {
        match listener.accept().await {
            Ok((stream, _)) if node.tasks.len() < limit => {
                let current = node.clone();
                node.spawn(async move {
                    let accept = authenticate(&current, async {
                        stream.get_ref().set_nodelay(true)?;
                        current.config.identity.accept(stream).await
                    });
                    if let Ok((peer, socket)) = accept.await {
                        if current.config.peers.contains_key(&peer) {
                            run(&current, peer, socket, false).await;
                        }
                    }
                });
            }
            Ok(_) => (),
            Err(err) => {
                tracing::debug!(%err, "Acton node accept failed");
                node.clock().timer(node.clock().now() + RETRY).await;
            }
        }
    }
}

async fn authenticate<T>(
    node: &Shared,
    operation: impl std::future::Future<Output = io::Result<T>>,
) -> Result<T, DeliveryError> {
    wire::within(node.clock(), HANDSHAKE, async {
        operation.await.map_err(|err| {
            tracing::debug!(%err, "Acton node handshake failed");
            DeliveryError::Disconnected
        })
    })
    .await
}

pub(super) async fn dial(node: Arc<Shared>, peer: PeerId) {
    let mut backoff = RETRY;
    loop {
        let seed = loop {
            let changed = node.changed.listen();
            if !node.connected(peer) {
                if let Some(seed) = node.endpoint(peer) {
                    break seed;
                }
            }
            changed.await;
        };
        let connected = authenticate(&node, async {
            let stream = Async::<TcpStream>::connect(seed.address).await?;
            stream.get_ref().set_nodelay(true)?;
            node.config
                .identity
                .connect(stream, seed.name.clone(), peer)
                .await
        })
        .await;
        if let Ok(socket) = connected {
            let start = node.clock().now();
            run(&node, peer, socket, true).await;
            if node.clock().now().saturating_duration_since(start) >= HEARTBEAT {
                backoff = RETRY;
            }
        }
        node.clock().timer(node.clock().now() + backoff).await;
        backoff = (backoff * 2).min(HEARTBEAT);
    }
}

#[derive(Default)]
struct Pending {
    sequence: u64,
    replies: BTreeMap<u64, oneshot::Sender<Response>>,
}

pub(super) struct Session {
    out: mpsc::Sender<Packet>,
    pending: Mutex<Pending>,
    stop: CancellationToken,
}

impl Session {
    fn new() -> (Arc<Self>, mpsc::Receiver<Packet>) {
        let (out, rx) = mpsc::channel(2 * MAX_IN_FLIGHT);
        (
            Arc::new(Self {
                out,
                pending: Mutex::default(),
                stop: CancellationToken::new(),
            }),
            rx,
        )
    }

    pub fn close(&self) {
        self.out.close();
        self.stop.cancel();
        let pending = std::mem::take(&mut self.pending.lock().expect("pending calls lock").replies);
        drop(pending);
    }

    fn enqueue(&self, packet: Packet) -> Result<(), DeliveryError> {
        self.out.try_send(packet).map_err(|error| match error {
            TrySendError::Closed(_) => DeliveryError::Disconnected,
            TrySendError::Full(_) => DeliveryError::Busy,
        })
    }

    // Assign IDs and enqueue under the same lock so the receiver can
    // reject repeated or decreasing identifiers without a replay table.
    fn begin(
        &self,
        call: Invocation,
        timeout: Duration,
    ) -> Result<(Ticket<'_>, oneshot::Receiver<Response>), DeliveryError> {
        let timeout_ms = u64::try_from(timeout.as_millis())
            .map_err(|_| DeliveryError::Timeout)?
            .max(1);
        let mut pending = self.pending.lock().expect("pending calls lock");
        if pending.replies.len() >= MAX_IN_FLIGHT {
            return Err(DeliveryError::Busy);
        }
        let id = pending
            .sequence
            .checked_add(1)
            .ok_or(DeliveryError::Protocol)?;
        let packet = Packet::encode(&Frame::Call {
            id,
            timeout_ms,
            call,
        })?;
        self.enqueue(packet)?;
        let (reply, rx) = oneshot::channel();
        pending.sequence = id;
        pending.replies.insert(id, reply);
        drop(pending);
        Ok((Ticket { session: self, id }, rx))
    }

    pub async fn call(&self, call: Invocation, timeout: Duration) -> Response {
        let (_ticket, reply) = self.begin(call, timeout)?;
        reply.await.unwrap_or(Err(DeliveryError::Disconnected))
    }

    fn finish(&self, id: u64, result: Response) -> Result<(), DeliveryError> {
        let reply = {
            let mut pending = self.pending.lock().expect("pending calls lock");
            if id == 0 || id > pending.sequence {
                return Err(DeliveryError::Protocol);
            }
            pending.replies.remove(&id)
        };
        // A late reply to a cancelled call has no recipient.
        if let Some(reply) = reply {
            let _ = reply.send(result);
        }
        Ok(())
    }

    fn answer(&self, id: u64, result: Response) -> Result<(), DeliveryError> {
        let packet = Packet::encode(&Frame::Answer { id, result }).or_else(|error| {
            Packet::encode(&Frame::Answer {
                id,
                result: Err(error),
            })
        })?;
        self.enqueue(packet)
    }
}

struct Ticket<'a> {
    session: &'a Session,
    id: u64,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.session
            .pending
            .lock()
            .expect("pending calls lock")
            .replies
            .remove(&self.id);
    }
}

struct Link<'a> {
    node: &'a Shared,
    peer: PeerId,
    remote: IpAddr,
    session: Arc<Session>,
}

impl Drop for Link<'_> {
    fn drop(&mut self) {
        self.session.close();
        self.node.detach(self.peer, &self.session);
    }
}

async fn run(node: &Shared, peer: PeerId, socket: Socket, outbound: bool) {
    let Ok(remote) = socket.get_ref().0.get_ref().peer_addr() else {
        return;
    };
    let (session, output) = Session::new();
    if !node.attach(peer, session.clone(), outbound) {
        return;
    }
    let link = Link {
        node,
        remote: remote.ip(),
        peer,
        session,
    };
    let (reader, writer) = socket.split();
    let outcome = futures_util::select_biased! {
        () = link.session.stop.cancelled().fuse() => Ok(()),
        result = link.write(writer, output).fuse() => result,
        result = link.read(reader).fuse() => result,
    };
    if let Err(reason) = outcome {
        tracing::debug!(%peer, %reason, "Acton peer session closed");
    }
}

impl Link<'_> {
    fn directory(&self) -> Result<Packet, DeliveryError> {
        Packet::encode(&self.node.directory(self.peer))
    }

    async fn write(
        &self,
        mut stream: impl AsyncWrite + Unpin,
        mut rx: mpsc::Receiver<Packet>,
    ) -> Result<(), DeliveryError> {
        let clock = self.node.clock();
        let mut updates = self.node.catalogue.subscribe();
        let mut packet = self.directory()?;
        loop {
            wire::within(clock, IO_LIMIT, packet.write(&mut stream)).await?;
            packet = futures_util::select! {
                _ = updates.changed().fuse() => self.directory()?,
                item = rx.recv().fuse() => item.ok_or(DeliveryError::Disconnected)?,
                () = clock.timer(clock.now() + HEARTBEAT).fuse() => Packet::encode(&Frame::Heartbeat)?,
            };
        }
    }

    async fn read(&self, mut stream: impl AsyncRead + Unpin) -> Result<(), DeliveryError> {
        let mut active = FuturesUnordered::new();
        let mut last_id = 0;
        loop {
            // Keep the same read alive while replies become ready. Dropping
            // a partial length prefix or body would desynchronize the socket.
            let incoming =
                wire::within(self.node.clock(), IO_LIMIT, wire::read(&mut stream)).fuse();
            futures_util::pin_mut!(incoming);
            let frame = loop {
                if active.is_empty() {
                    break incoming.await?;
                }
                futures_util::select_biased! {
                    done = active.next().fuse() => {
                        if let Some((id, result)) = done {
                            self.session.answer(id, result)?;
                        }
                    },
                    next = incoming => break next?,
                }
            };
            match frame {
                Frame::Directory(offers) => self.node.discover(self.peer, &self.session, offers)?,
                Frame::Introductions {
                    offers,
                    port,
                    peers,
                } => {
                    self.node.discover(self.peer, &self.session, offers)?;
                    self.node
                        .introduced(self.peer, &self.session, self.remote, port, peers)?;
                }
                Frame::Answer { id, result } => self.session.finish(id, result)?,
                Frame::Call {
                    id,
                    timeout_ms,
                    call,
                } => {
                    let timeout = Duration::from_millis(timeout_ms);
                    if id <= last_id
                        || timeout.is_zero()
                        || timeout > MAX_WAIT
                        || !valid_name(&call.name)
                    {
                        return Err(DeliveryError::Protocol);
                    }
                    last_id = id;
                    if active.len() >= MAX_IN_FLIGHT {
                        self.session.answer(id, Err(DeliveryError::Busy))?;
                    } else {
                        active.push(self.dispatch(id, call, timeout));
                    }
                }
                Frame::Heartbeat => (),
            }
        }
    }

    async fn dispatch(&self, id: u64, call: Invocation, timeout: Duration) -> (u64, Response) {
        let invoke = async {
            let export = self.node.lookup(&call.address)?;
            export.invoke(self.peer, call, timeout).await
        };
        let operation = wire::within(self.node.clock(), timeout, invoke);
        let result = AssertUnwindSafe(operation)
            .catch_unwind()
            .await
            .unwrap_or(Err(DeliveryError::Unavailable));
        (id, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::distributed::export::Operation;
    use serde_json::Value;

    fn call() -> Invocation {
        Invocation {
            address: "agent://lab.example/meters/meter_01h455vb4pex5vsknk084sn02q".to_owned(),
            grant: "test".to_owned(),
            op: Operation::Ask,
            name: "test.read.v1".to_owned(),
            payload: Value::Null,
        }
    }

    #[test]
    fn a_late_reply_cannot_take_a_reused_slot_or_resolve_a_future_call() {
        let (session, _rx) = Session::new();
        let mut calls: Vec<_> = (0..MAX_IN_FLIGHT)
            .map(|_| session.begin(call(), MAX_WAIT).unwrap())
            .collect();
        assert!(matches!(
            session.begin(call(), MAX_WAIT),
            Err(DeliveryError::Busy)
        ));
        let (cancelled, mut original) = calls.pop().unwrap();
        let old = cancelled.id;
        drop(cancelled);
        assert!(original.try_recv().is_err());
        let (replacement, mut answer) = session.begin(call(), MAX_WAIT).unwrap();
        assert!(replacement.id > old);
        session.finish(old, Ok(Value::Null)).unwrap();
        assert_eq!(
            session.finish(0, Ok(Value::Null)),
            Err(DeliveryError::Protocol)
        );
        assert_eq!(
            session.finish(replacement.id + 1, Ok(Value::Null)),
            Err(DeliveryError::Protocol)
        );
        assert_eq!(answer.try_recv().unwrap(), None);
        session.finish(replacement.id, Ok(Value::from(17))).unwrap();
        assert_eq!(answer.try_recv().unwrap(), Some(Ok(Value::from(17))));
        session.close();
        for (_, mut pending) in calls {
            assert!(pending.try_recv().is_err());
        }
        assert!(matches!(
            session.begin(call(), MAX_WAIT),
            Err(DeliveryError::Disconnected)
        ));
    }

    #[test]
    fn backpressure_does_not_consume_request_ids_or_leave_dangling_calls() {
        let (session, mut rx) = Session::new();
        // A caller can cancel faster than the transport can drain its output.
        for _ in 0..2 * MAX_IN_FLIGHT {
            drop(session.begin(call(), MAX_WAIT).unwrap());
        }
        assert!(matches!(
            session.begin(call(), MAX_WAIT),
            Err(DeliveryError::Busy)
        ));
        assert!(rx.try_recv().is_ok());
        let (ticket, _answer) = session.begin(call(), MAX_WAIT).unwrap();
        assert_eq!(ticket.id, (2 * MAX_IN_FLIGHT) as u64 + 1);
        assert_eq!(session.pending.lock().unwrap().replies.len(), 1);
    }
}

//! Optional one-hop listener discovery. A beacon cannot create a session,
//! change trust, name another host or disclose an actor's address.

use super::{NodeConfig, PeerId, Shared};
use async_io::Async;
use socket2::{Domain, Socket, Type};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::Arc,
    time::Duration,
};

const MAGIC: &[u8; 8] = b"ACTONv1\0";
const SIZE: usize = MAGIC.len() + 32 + 2 + 4;
const INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug)]
pub(super) struct Lan {
    group: SocketAddrV4,
    interface: Ipv4Addr,
}

impl NodeConfig {
    /// Exchange IPv4 multicast hints on a specific LAN. Use the same group
    /// in 239.0.0.0/8 and port on each node. Beacons expose the certificate
    /// fingerprint and TCP listener port on that link. Select peers to dial
    /// using [`discover`](Self::discover). All calls still require mutual TLS.
    #[must_use]
    pub const fn multicast(mut self, group: SocketAddrV4, interface: Ipv4Addr) -> Self {
        self.lan = Some(Lan { group, interface });
        self
    }
}

pub(super) struct Beacons {
    group: SocketAddrV4,
    socket: Async<UdpSocket>,
}

impl Lan {
    pub(super) fn bind(self) -> io::Result<Beacons> {
        let ip = self.group.ip();
        if ip.octets()[0] != 239
            || self.group.port() == 0
            || self.interface.is_multicast()
            || self.interface.is_broadcast()
            || self.interface.is_unspecified()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "choose a multicast group in 239/8, nonzero port and local interface",
            ));
        }
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
        socket.set_reuse_address(true)?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, self.group.port()).into())?;
        socket.set_multicast_if_v4(&self.interface)?;
        socket.set_multicast_ttl_v4(1)?;
        socket.set_multicast_loop_v4(true)?;
        socket.join_multicast_v4(ip, &self.interface)?;
        Ok(Beacons {
            group: self.group,
            socket: Async::new(socket.into())?,
        })
    }
}

fn encode(group: Ipv4Addr, id: PeerId, port: u16) -> [u8; SIZE] {
    let mut data = [0; SIZE];
    data[..8].copy_from_slice(MAGIC);
    data[8..40].copy_from_slice(id.as_bytes());
    data[40..42].copy_from_slice(&port.to_be_bytes());
    data[42..].copy_from_slice(&group.octets());
    data
}

fn decode(group: Ipv4Addr, data: &[u8], sender: SocketAddr) -> Option<(PeerId, SocketAddr)> {
    if data.len() != SIZE || !data.starts_with(MAGIC) || data[42..] != group.octets() {
        return None;
    }
    let id = PeerId::from_bytes(data[8..40].try_into().ok()?);
    let port = u16::from_be_bytes(data[40..42].try_into().ok()?);
    Some((id, SocketAddr::new(sender.ip(), port)))
}

impl Beacons {
    pub(super) fn start(self, node: &Arc<Shared>) {
        let shared = Arc::new(self);
        node.spawn(shared.clone().broadcast(node.clone()));
        node.spawn(shared.receive(node.clone()));
    }

    async fn broadcast(self: Arc<Self>, node: Arc<Shared>) {
        let beacon = encode(
            *self.group.ip(),
            node.config.identity.id(),
            node.address.port(),
        );
        loop {
            if let Err(error) = self
                .socket
                .send_to(&beacon, SocketAddr::V4(self.group))
                .await
            {
                tracing::debug!(%error,"Acton discovery beacon failed");
            }
            node.clock().timer(node.clock().now() + INTERVAL).await;
        }
    }

    async fn receive(self: Arc<Self>, node: Arc<Shared>) {
        let mut data = [0; SIZE + 1];
        loop {
            for _ in 0..32 {
                match self.socket.recv_from(&mut data).await {
                    Ok((length, source)) if source.port() == self.group.port() => {
                        if let Some((peer, address)) =
                            decode(*self.group.ip(), &data[..length], source)
                        {
                            node.learn(peer, address);
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::debug!(%error,"Acton LAN discovery receive failed");
                        node.clock().timer(node.clock().now() + INTERVAL).await;
                    }
                }
            }
            crate::runtime::task::yield_now().await;
        }
    }
}

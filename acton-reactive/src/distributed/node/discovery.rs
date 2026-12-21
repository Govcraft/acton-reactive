//! An address is a dial hint. Only the TLS handshake can authenticate it.
//! Re-advertise only the observed endpoints of consenting direct peers.

use super::{wire::Frame, DeliveryError, NodeConfig, PeerId, Seed, ServerName, Session, Shared};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

const MAX_CONTACTS: usize = 256;

impl NodeConfig {
    /// Trust the peer and follow its discovered listener address. A configured
    /// seed takes precedence. The expected server name and fingerprint apply
    /// to every connection, including after a change of address.
    #[must_use]
    pub fn discover(mut self, peer: PeerId, name: ServerName<'static>) -> Self {
        self.peers.entry(peer).or_default();
        self.follow.insert(peer, name);
        self
    }

    /// Trust this peer to exchange listener endpoints with other participating
    /// peers. Enable on both ends of a rendezvous link. A node only dials
    /// introduced peers explicitly selected with [`discover`](Self::discover).
    /// Introductions never grant access to an actor or relay an actor call.
    #[must_use]
    pub fn introduce(mut self, peer: PeerId) -> Self {
        self.peers.entry(peer).or_default();
        self.contacts.insert(peer);
        self
    }

    pub(super) fn check_discovery(&self) -> io::Result<()> {
        if self.contacts.len() > MAX_CONTACTS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "more than 256 rendezvous peers",
            ));
        }
        Ok(())
    }
}

impl Shared {
    pub(in crate::distributed) fn endpoint(&self, peer: PeerId) -> Option<Seed> {
        if let Some(fixed) = self.config.peers.get(&peer)?.as_ref() {
            return Some(fixed.clone());
        }
        let name = self.config.follow.get(&peer)?.clone();
        let address = *self.state().hints.get(&peer)?;
        Some(Seed { address, name })
    }

    pub(in crate::distributed) fn directory(&self, peer: PeerId) -> Frame {
        let offers = self.advertise(peer);
        if !self.config.contacts.contains(&peer) {
            return Frame::Directory(offers);
        }
        let state = self.state();
        // Require the other end to opt in before sharing any third-party addresses.
        let peers = if state
            .connected
            .get(&peer)
            .and_then(|active| active.listener)
            .is_some()
        {
            state
                .connected
                .iter()
                .filter(|&(&id, _)| id != peer)
                .filter_map(|(&id, active)| active.listener.map(|address| (id, address)))
                .collect()
        } else {
            Vec::new()
        };
        drop(state);
        Frame::Introductions {
            offers,
            port: self.address.port(),
            peers,
        }
    }

    pub(in crate::distributed) fn introduced(
        &self,
        peer: PeerId,
        session: &Arc<Session>,
        remote: IpAddr,
        port: u16,
        peers: Vec<(PeerId, SocketAddr)>,
    ) -> Result<(), DeliveryError> {
        if !self.config.contacts.contains(&peer) {
            return Ok(());
        }
        if port == 0 || peers.len() > MAX_CONTACTS {
            return Err(DeliveryError::Protocol);
        }
        // The peer can advertise its listening port, but cannot name an
        // arbitrary host as its own IP address.
        let address = SocketAddr::new(remote, port);
        let changed = {
            let mut state = self.state();
            let link = state
                .connected
                .get_mut(&peer)
                .filter(|active| Arc::ptr_eq(&active.connection, session))
                .ok_or(DeliveryError::Disconnected)?;
            let changed = link.listener.replace(address) != Some(address);
            drop(state);
            changed
        };
        if changed {
            self.catalogue_changed();
        }
        for (id, addr) in peers {
            self.learn(id, addr);
        }
        Ok(())
    }

    pub(super) fn learn(&self, peer: PeerId, address: SocketAddr) {
        if !self.config.follow.contains_key(&peer)
            || address.port() == 0
            || address.ip().is_multicast()
            || address.ip().is_unspecified()
            || matches!(address.ip(),IpAddr::V4(ip) if ip.is_broadcast())
        {
            return;
        }
        if self.state().hints.insert(peer, address) != Some(address) {
            self.changed.notify(usize::MAX);
        }
    }
}

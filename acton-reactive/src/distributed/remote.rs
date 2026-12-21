//! A remote actor reference carries a logical address across reconnects.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use futures_util::FutureExt;

use serde::{de::DeserializeOwned, Serialize};

use super::{
    export::{decode, encode, valid_name, Invocation, Operation, Response},
    node::Shared,
    wire::{self, Frame, Packet, MAX_IN_FLIGHT, MAX_WAIT},
    AgentUri, DeliveryError, Node, PeerId, RemoteMessage, RemoteRequest,
};

const DEFAULT_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
enum Selection {
    Any,
    One(PeerId),
    #[cfg(feature = "fleet")]
    Voters(std::sync::Arc<[PeerId]>),
}

impl Selection {
    fn accepts(&self, peer: PeerId) -> bool {
        match self {
            Self::Any => true,
            Self::One(id) => *id == peer,
            #[cfg(feature = "fleet")]
            Self::Voters(voters) => voters.contains(&peer),
        }
    }
}

/// An address resolved against the current authenticated peer directory.
/// Requests can run concurrently. A connection failure never replays one.
#[derive(Clone, Debug)]
pub struct RemoteActor {
    node: Node,
    selected: Selection,
    address: String,
}

impl RemoteActor {
    pub(super) fn new(node: Node, selected: Option<PeerId>, address: &AgentUri) -> Self {
        Self {
            node,
            selected: selected.map_or(Selection::Any, Selection::One),
            address: address.canonical(),
        }
    }

    #[cfg(feature = "fleet")]
    pub(super) fn voters(node: Node, voters: &[PeerId], address: &AgentUri) -> Self {
        Self {
            node,
            selected: Selection::Voters(voters.into()),
            address: address.canonical(),
        }
    }

    /// This actor's canonical agent URI.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Identify the unique peer currently offering this address.
    pub fn peer(&self) -> Result<PeerId, DeliveryError> {
        self.node
            .shared()
            .resolve(&self.address, |peer| self.selected.accepts(peer))
            .map(|route| route.peer)
    }

    /// Wait for the first unambiguous advertisement. Returns immediately
    /// if several peers already offer the address.
    pub async fn wait_available(&self, timeout: Duration) -> Result<PeerId, DeliveryError> {
        let node = self.node.shared();
        wire::within(node.clock(), timeout, async {
            loop {
                let changed = node.changed.listen();
                match self.peer() {
                    Err(DeliveryError::NoRoute) => changed.await,
                    result => return result,
                }
            }
        })
        .await
    }

    /// Wait up to five seconds for acknowledgement of mailbox admission.
    pub async fn send<M: RemoteMessage>(&self, message: M) -> Result<(), DeliveryError> {
        self.send_with_timeout(message, DEFAULT_WAIT).await
    }

    /// Wait up to `timeout` for mailbox admission, capped at 60 seconds.
    /// A timeout does not imply that the actor did not receive the message.
    pub async fn send_with_timeout<M: RemoteMessage>(
        &self,
        message: M,
        timeout: Duration,
    ) -> Result<(), DeliveryError> {
        let value = self
            .invoke(Operation::Send, M::MESSAGE_TYPE, message, timeout)
            .await?;
        if !value.is_null() {
            return Err(DeliveryError::UnexpectedReply);
        }
        Ok(())
    }

    /// Wait up to five seconds for a typed reply.
    pub async fn ask<R>(&self, request: R) -> Result<R::Response, DeliveryError>
    where
        R: RemoteRequest,
        R::Response: DeserializeOwned,
    {
        self.ask_with_timeout(request, DEFAULT_WAIT).await
    }

    /// Wait up to `timeout` for a typed reply, capped at 60 seconds.
    /// Losing the connection leaves delivery uncertain.
    pub async fn ask_with_timeout<R>(
        &self,
        request: R,
        timeout: Duration,
    ) -> Result<R::Response, DeliveryError>
    where
        R: RemoteRequest,
        R::Response: DeserializeOwned,
    {
        let value = self
            .invoke(Operation::Ask, R::MESSAGE_TYPE, request, timeout)
            .await?;
        decode(value).map_err(|_| DeliveryError::UnexpectedReply)
    }

    async fn invoke(
        &self,
        op: Operation,
        name: &str,
        message: impl Serialize,
        timeout: Duration,
    ) -> Response {
        if !valid_name(name) {
            return Err(DeliveryError::InvalidMessage);
        }
        if timeout.is_zero() {
            return Err(DeliveryError::Timeout);
        }
        let shared = self.node.shared();
        let route = shared.resolve(&self.address, |peer| self.selected.accepts(peer))?;
        let call = Invocation {
            address: self.address.clone(),
            grant: route.grant,
            op,
            name: name.to_owned(),
            payload: encode(&message)?,
        };
        let timeout = timeout.min(MAX_WAIT);
        wire::within(shared.clock(), timeout, async move {
            if let Some(session) = route.session {
                session.call(call, timeout).await
            } else {
                local_call(shared, call, timeout).await
            }
        })
        .await
    }
}

struct Permit<'a>(&'a AtomicUsize);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

// A service may move onto the caller's own node. Keep its wire contract,
// deadline and grants identical, without establishing a TCP session to self.
async fn local_call(shared: &Shared, call: Invocation, timeout: Duration) -> Response {
    shared
        .local_calls
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n < MAX_IN_FLIGHT).then_some(n + 1)
        })
        .map_err(|_| DeliveryError::Busy)?;
    let _permit = Permit(&shared.local_calls);
    let timeout_ms = u64::try_from(timeout.as_millis())
        .map_err(|_| DeliveryError::Timeout)?
        .max(1);
    let frame = Frame::Call {
        id: 1,
        timeout_ms,
        call,
    };
    Packet::encode(&frame)?;
    let Frame::Call { call, .. } = frame else {
        unreachable!()
    };
    let export = shared.lookup(&call.address)?;
    let result = futures_util::select_biased! {
        () = shared.stop.cancelled().fuse() => Err(DeliveryError::Shutdown),
        reply = export.invoke(shared.config.identity.id(), call, timeout).fuse() => reply,
    };
    let frame = Frame::Answer { id: 1, result };
    Packet::encode(&frame)?;
    let Frame::Answer { result, .. } = frame else {
        unreachable!()
    };
    result
}

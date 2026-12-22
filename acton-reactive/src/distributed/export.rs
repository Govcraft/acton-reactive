//! Explicit, peer-scoped exports. Dispatch looks up the current mailbox
//! before invoking a typed handler. No runtime registry is implicitly public.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    sync::Arc,
    time::Duration,
};

use futures_util::future::BoxFuture;
use mti::prelude::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use super::{AgentUri, DeliveryError, PeerId};
use crate::{common::Envelope, prelude::*, runtime::mpsc::error::TrySendError};

/// A one-way wire message with a stable protocol name.
pub trait RemoteMessage: ActonMessage + Serialize {
    /// The wire name must match on both ends, even across module renames.
    const MESSAGE_TYPE: &'static str;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(super) enum Operation {
    Send,
    Ask,
}

enum Destination {
    Fixed(ActorHandle),
    Supervised(Box<dyn Fn() -> Option<ActorHandle> + Send + Sync>),
    Gateway,
}

impl Destination {
    fn current(&self) -> Result<Option<ActorHandle>, DeliveryError> {
        let handle = match self {
            Self::Fixed(actor) => actor.clone(),
            Self::Supervised(current) => current().ok_or(DeliveryError::Unavailable)?,
            Self::Gateway => return Ok(None),
        };
        if !handle.tracker().is_closed() || handle.outbox().is_closed() {
            return Err(DeliveryError::Unavailable);
        }
        Ok(Some(handle))
    }
}

pub(super) type Response = Result<Value, DeliveryError>;
type Handler = Box<
    dyn Fn(Option<ActorHandle>, PeerId, Value, Duration) -> BoxFuture<'static, Response>
        + Send
        + Sync,
>;

/// Bind one public address to specific operations and permitted peers.
///
/// New exports have no permissions and no operations. Each registration
/// has its own identity so an old request cannot reach a reused address.
pub struct Export {
    pub(super) address: String,
    pub(super) grant: String,
    pub(super) peers: BTreeSet<PeerId>,
    destination: Destination,
    operations: BTreeMap<(Operation, String), Handler>,
}

impl Export {
    /// Only this incarnation can receive messages through this export.
    pub fn actor(address: &AgentUri, handle: ActorHandle) -> Self {
        Self::new(address, Destination::Fixed(handle))
    }

    /// Follow a supervisor's current child, refusing calls while it is down.
    pub fn supervised<R: ActorRole>(address: &AgentUri, child: SupervisedChild<R>) -> Self {
        let current = move || child.current().map(Into::into);
        Self::new(address, Destination::Supervised(Box::new(current)))
    }

    /// A typed endpoint that forwards requests to an application-owned
    /// transport, for example a serial link to a portable actor.
    pub fn gateway(address: &AgentUri) -> Self {
        Self::new(address, Destination::Gateway)
    }

    fn new(address: &AgentUri, destination: Destination) -> Self {
        Self {
            address: address.canonical(),
            grant: "export".create_type_id::<V7>().to_string(),
            peers: BTreeSet::new(),
            destination,
            operations: BTreeMap::new(),
        }
    }

    /// Authorize an authenticated peer to discover and use this export.
    #[must_use]
    pub fn allow(mut self, peer: PeerId) -> Self {
        self.peers.insert(peer);
        self
    }

    /// Permit one-way delivery of `M`. Success acknowledges admission to
    /// the actor inbox. A full inbox returns [`DeliveryError::Busy`].
    pub fn message<M: RemoteMessage + DeserializeOwned>(self) -> Result<Self, DeliveryError> {
        self.register(
            Operation::Send,
            M::MESSAGE_TYPE,
            false,
            Box::new(|actor, _, value, _| {
                Box::pin(async move {
                    let actor = actor.ok_or(DeliveryError::Unavailable)?;
                    let message = decode::<M>(value)?;
                    // A one-way message must never create a reply loop back to the actor.
                    let envelope = Envelope::new(
                        Arc::new(message),
                        MessageAddress::default(),
                        actor.reply_address(),
                    );
                    actor
                        .outbox()
                        .try_send(envelope)
                        .map_err(|reason| match reason {
                            TrySendError::Closed(_) => DeliveryError::Unavailable,
                            TrySendError::Full(_) => DeliveryError::Busy,
                        })?;
                    Ok(Value::Null)
                })
            }),
        )
    }

    /// Permit [`RemoteRequest`] dispatch. The associated response type
    /// controls both local downcasting and wire encoding.
    pub fn request<R>(self) -> Result<Self, DeliveryError>
    where
        R: RemoteRequest + DeserializeOwned,
        R::Response: Serialize + DeserializeOwned,
    {
        self.register(
            Operation::Ask,
            R::MESSAGE_TYPE,
            false,
            Box::new(|actor, _, value, timeout| {
                Box::pin(async move {
                    let actor = actor.ok_or(DeliveryError::Unavailable)?;
                    let reply = actor
                        .ask_with_timeout(decode::<R>(value)?, timeout)
                        .await
                        .map_err(|err| match err {
                            AskError::TimedOut { .. } => DeliveryError::Timeout,
                            AskError::NoReply => DeliveryError::NoReply,
                            AskError::UnexpectedReply { .. } => DeliveryError::UnexpectedReply,
                            _ => DeliveryError::Unavailable,
                        })?;
                    encode(&reply)
                })
            }),
        )
    }

    /// Forward one typed message through a gateway. The handler returns
    /// only after the destination has acknowledged admission.
    pub fn forward_message<M, F, Fut>(self, handler: F) -> Result<Self, DeliveryError>
    where
        M: RemoteMessage + DeserializeOwned,
        F: Fn(PeerId, M) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), DeliveryError>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.register(
            Operation::Send,
            M::MESSAGE_TYPE,
            true,
            Box::new(move |_, peer, value, _| {
                let handler = handler.clone();
                Box::pin(async move {
                    handler(peer, decode::<M>(value)?).await?;
                    Ok(Value::Null)
                })
            }),
        )
    }

    /// Forward a typed gateway request. The first argument is the
    /// authenticated caller, independent of the request body.
    pub fn forward<R, F, Fut>(self, handler: F) -> Result<Self, DeliveryError>
    where
        R: RemoteRequest + DeserializeOwned,
        R::Response: Serialize + DeserializeOwned,
        F: Fn(PeerId, R) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R::Response, DeliveryError>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.register(
            Operation::Ask,
            R::MESSAGE_TYPE,
            true,
            Box::new(move |_, peer, value, _| {
                let handler = handler.clone();
                Box::pin(async move { encode(&handler(peer, decode::<R>(value)?).await?) })
            }),
        )
    }

    // A proxy still needs a separate registered name for each allowed operation.
    #[cfg(feature = "fleet")]
    pub(super) fn proxy(
        self,
        op: Operation,
        name: &str,
        handler: impl Fn(PeerId, Value, Duration) -> BoxFuture<'static, Response>
            + Send
            + Sync
            + 'static,
    ) -> Result<Self, DeliveryError> {
        self.register(
            op,
            name,
            true,
            Box::new(move |_, peer, value, timeout| handler(peer, value, timeout)),
        )
    }

    fn register(
        mut self,
        op: Operation,
        name: &str,
        gateway: bool,
        handler: Handler,
    ) -> Result<Self, DeliveryError> {
        if matches!(self.destination, Destination::Gateway) != gateway || !valid_name(name) {
            return Err(DeliveryError::InvalidMessage);
        }
        if self.operations.insert((op, name.into()), handler).is_some() {
            return Err(DeliveryError::Duplicate);
        }
        Ok(self)
    }

    pub(super) fn enabled(&self) -> bool {
        !self.peers.is_empty() && !self.operations.is_empty()
    }

    pub(super) async fn invoke(
        &self,
        peer: PeerId,
        call: Invocation,
        timeout: Duration,
    ) -> Response {
        if !self.peers.contains(&peer) {
            return Err(DeliveryError::Denied);
        }
        if self.grant != call.grant || self.address != call.address {
            return Err(DeliveryError::StaleRoute);
        }
        let handler = self
            .operations
            .get(&(call.op, call.name))
            .ok_or(DeliveryError::Denied)?;
        handler(self.destination.current()?, peer, call.payload, timeout).await
    }
}

pub fn valid_name(name: &str) -> bool {
    (1..=128).contains(&name.len()) && name.bytes().all(|c| c.is_ascii_graphic())
}

// JSON serialization accepts trees that the decoder cannot read. Leave
// space below the decoder's recursion limit for the peer protocol envelope.
const MAX_PAYLOAD_DEPTH: usize = 120;

fn check_depth(value: &Value, remaining: usize) -> Result<(), DeliveryError> {
    match value {
        Value::Array(_) | Value::Object(_) if remaining == 0 => Err(DeliveryError::TooLarge),
        Value::Array(items) => items
            .iter()
            .try_for_each(|item| check_depth(item, remaining - 1)),
        Value::Object(fields) => fields
            .values()
            .try_for_each(|item| check_depth(item, remaining - 1)),
        _ => Ok(()),
    }
}

pub(super) fn decode<T: DeserializeOwned>(value: Value) -> Result<T, DeliveryError> {
    check_depth(&value, MAX_PAYLOAD_DEPTH)?;
    serde_json::from_value(value).map_err(|_| DeliveryError::InvalidMessage)
}

pub(super) fn encode<T: Serialize>(value: &T) -> Response {
    bounded_value(value, MAX_PAYLOAD_DEPTH)
}

pub fn bounded_value<T: Serialize>(item: &T, max_depth: usize) -> Response {
    let value = serde_json::to_value(item).map_err(|_| DeliveryError::InvalidMessage)?;
    check_depth(&value, max_depth)?;
    Ok(value)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Invocation {
    pub address: String,
    pub grant: String,
    pub op: Operation,
    pub name: String,
    pub payload: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_but_deeply_nested_payload_is_rejected_before_transport() {
        let item = (0..128).fold(Value::Null, |v, _| Value::Array(vec![v]));
        let encoded = serde_json::to_vec(&item).unwrap();
        assert!(serde_json::from_slice::<Value>(&encoded).is_err());
        assert_eq!(encode(&item), Err(DeliveryError::TooLarge));
    }
}

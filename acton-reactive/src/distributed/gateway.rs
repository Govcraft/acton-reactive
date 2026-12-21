//! Device-initiated operations on an explicit set of hosted actors.

mod directory;
mod transactions;

use std::{future::Future, time::Duration};

use acton_core::{
    link::{Frame, Kind, MAX_FRAME_LEN, MAX_PAYLOAD_LEN},
    routing::{
        wire::{self, Part},
        Error, Rpc,
    },
    storage::Scope,
};
use serde::de::DeserializeOwned;

use self::{
    directory::{encode, Directory},
    transactions::{Action, Outcome, Transactions, Verb},
};
use super::{AgentUri, DeliveryError, RemoteActor, RemoteMessage, RemoteRequest};
use crate::traits::Request;

/// An allowlist and one serialized request stream for one authenticated device.
///
/// Use one gateway per peer and preserve it for the lifetime of the channel.
/// Pass only authenticated request frames to [`exchange`](Self::exchange).
/// A fresh gateway needs a fresh authenticated channel. An actor address,
/// alias, or session number cannot establish identity.
///
/// A gateway holds up to 253 operations and one bounded request and response.
/// `MAX` is the maximum logical payload in each direction, before splitting
/// into frames. Every operation must be explicitly registered. The device
/// discovers grants by canonical agent URI and stable [`Rpc::NAME`].
pub struct DeviceGateway<const MAX: usize = 128> {
    directory: Directory,
    transactions: Transactions,
}

impl<const MAX: usize> Default for DeviceGateway<MAX> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX: usize> DeviceGateway<MAX> {
    /// Deny all requests until a grant is installed.
    pub fn new() -> Self {
        Self {
            directory: Directory::new(),
            transactions: Transactions::default(),
        }
    }

    /// Allow an operation at a canonical actor address. The handler can
    /// bridge to an existing actor with a different message representation.
    /// Enforce its deadline inside the handler.
    pub fn register<R, F, Fut>(&mut self, uri: &str, call: F) -> Result<(), Error>
    where
        R: Rpc,
        F: Fn(R) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R::Response, Error>> + Send + 'static,
    {
        if MAX > usize::from(u16::MAX) {
            return Err(Error::TooLarge);
        }
        self.directory.insert(
            uri,
            R::NAME,
            Verb::Invoke,
            Box::new(move |bytes| {
                let result = call(R::decode(bytes)?);
                Ok(Box::pin(async move { encode::<MAX>(&result.await?) }))
            }),
        )
    }

    /// Allow deliveries from one device outbox. The caller must bind the
    /// provisioned scope to this authenticated device before registration.
    ///
    /// The application must persist each command and its result atomically
    /// by scope and sequence. Return the saved result for an exact retry and
    /// reject other content under that identity. Use `register_durable` with
    /// the `ordered` feature to have Acton do this on replicated actor state.
    /// Only this operation's queued form can reach the handler.
    pub fn register_queued<R, F, Fut>(
        &mut self,
        uri: &str,
        scope: Scope,
        call: F,
    ) -> Result<(), Error>
    where
        R: Rpc,
        F: Fn(u64, R) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R::Response, Error>> + Send + 'static,
    {
        if !(wire::RECEIPT_HEADER..=usize::from(u16::MAX)).contains(&MAX) {
            return Err(Error::TooLarge);
        }
        self.directory.insert(
            uri,
            R::NAME,
            Verb::Deliver,
            Box::new(move |bytes| {
                let (bound, seq, command) = wire::read_delivery(bytes)?;
                if bound != scope {
                    return Err(Error::Denied);
                }
                let result = call(seq, R::decode(command)?);
                Ok(Box::pin(async move { encode::<MAX>(&result.await?) }))
            }),
        )
    }

    /// Commit one device's sequenced commands through a fixed voter set.
    ///
    /// Authorize the scope and each gateway on all voters with
    /// [`allow_device`](crate::durable::ReplicaConfig::allow_device).
    /// The device never selects a different scope or physical voter.
    /// Put any external observations in the command. The default recorded
    /// clock and seed are zero.
    #[cfg(feature = "ordered")]
    pub fn register_durable<A: crate::durable::DurableActor>(
        &mut self,
        actor: crate::durable::DurableClient<A>,
        scope: Scope,
        timeout: Duration,
    ) -> Result<(), Error>
    where
        A::Command: Rpc<Response = A::Reply>,
        A::Reply: acton_core::routing::Payload,
    {
        if A::Command::NAME != A::Command::MESSAGE_TYPE {
            return Err(Error::Invalid);
        }
        let uri = actor.address().to_owned();
        self.register_queued::<A::Command, _, _>(&uri, scope, move |seq, command| {
            let actor = actor.clone();
            async move {
                actor
                    .deliver_device(scope, seq, command, timeout)
                    .await
                    .map_err(delivery)
            }
        })
    }

    /// Forward typed requests to the current authenticated owner of this
    /// logical address. A placement-constrained reference keeps its voter set.
    pub fn register_remote<R>(&mut self, actor: RemoteActor, timeout: Duration) -> Result<(), Error>
    where
        R: Rpc + RemoteRequest<Response = <R as acton_core::Request>::Response>,
        <R as Request>::Response: DeserializeOwned,
    {
        if R::NAME != R::MESSAGE_TYPE {
            return Err(Error::Invalid);
        }
        let uri = actor.address().to_owned();
        self.register::<R, _, _>(&uri, move |request| {
            let actor = actor.clone();
            async move {
                actor
                    .ask_with_timeout(request, timeout)
                    .await
                    .map_err(delivery)
            }
        })
    }

    /// Forward a one-way message. The empty response acknowledges mailbox
    /// admission only. A timeout can still follow a successful admission.
    pub fn register_message<M>(
        &mut self,
        actor: RemoteActor,
        timeout: Duration,
    ) -> Result<(), Error>
    where
        M: Rpc<Response = ()> + RemoteMessage,
    {
        if M::NAME != M::MESSAGE_TYPE {
            return Err(Error::Invalid);
        }
        let uri = actor.address().to_owned();
        self.register::<M, _, _>(&uri, move |message| {
            let actor = actor.clone();
            async move {
                actor
                    .send_with_timeout(message, timeout)
                    .await
                    .map_err(delivery)
            }
        })
    }

    /// Revoke one operation immediately. Reusing its slot issues a new
    /// generation. Exhausted slots are retired permanently.
    pub fn withdraw<R: Rpc>(&mut self, uri: &str) -> Result<(), Error> {
        let alias = self.directory.withdraw(uri, R::NAME)?;
        self.transactions.revoke(alias);
        Ok(())
    }

    /// Answer a single authenticated request frame. Return the encoded
    /// reply length. Seal the reply before sending it. Retries of the same
    /// frame can read the last result without repeating the operation.
    /// Cancellation during dispatch leaves an uncertain result.
    pub async fn exchange(
        &mut self,
        frame: Frame<'_>,
        output: &mut [u8; MAX_FRAME_LEN],
    ) -> Result<usize, Error> {
        if frame.kind() != Kind::Request {
            return Err(Error::Invalid);
        }
        let mut payload = [0; MAX_PAYLOAD_LEN];
        let reply = self.process(frame).await.unwrap_or_else(Part::Failed);
        Ok(frame.reply(reply.encode(&mut payload))?.encode(output)?)
    }

    async fn process(&mut self, frame: Frame<'_>) -> Result<Part<'_>, Error> {
        let tx = match self.transactions.accept(frame, MAX)? {
            Action::Respond(part) => return Ok(part),
            Action::Execute(tx) => tx,
        };
        tx.outcome = Outcome::Finished(match tx.verb {
            Verb::Resolve => self.directory.resolve(tx.route.session(), &tx.input),
            Verb::Invoke | Verb::Deliver => {
                let Some(grant) = self.directory.granted(tx.route) else {
                    tx.outcome = Outcome::Expired;
                    return tx.output(0);
                };
                if tx.verb == grant.verb {
                    match (grant.handler)(&tx.input) {
                        Ok(call) => call.await,
                        Err(error) => Err(error),
                    }
                } else {
                    Err(Error::Denied)
                }
            }
        });
        tx.output(0)
    }
}

const fn delivery(error: DeliveryError) -> Error {
    match error {
        DeliveryError::Ambiguous | DeliveryError::Duplicate | DeliveryError::Conflict => {
            Error::Conflict
        }
        DeliveryError::StaleRoute => Error::Stale,
        DeliveryError::Denied => Error::Denied,
        DeliveryError::Busy => Error::Busy,
        DeliveryError::InvalidMessage | DeliveryError::Protocol => Error::Invalid,
        DeliveryError::TooLarge => Error::TooLarge,
        DeliveryError::Timeout => Error::Timeout,
        DeliveryError::Disconnected => Error::Disconnected,
        DeliveryError::OutOfOrder => Error::OutOfOrder,
        DeliveryError::NoReply | DeliveryError::UnexpectedReply | DeliveryError::GuestTrap => {
            Error::Uncertain
        }
        DeliveryError::Shutdown
        | DeliveryError::NoRoute
        | DeliveryError::Unavailable
        | DeliveryError::NotPrimary => Error::Unavailable,
    }
}

//! Quorum operations can retry an exact sequenced command within one
//! voter set. Generic remote sends never opt into this behavior.

use std::{io, marker::PhantomData, sync::Arc, time::Duration};

use futures_util::stream::{FuturesUnordered, StreamExt};

use super::{group::placement, shared::invalid, DurableActor, DurableRequest};
use crate::{
    distributed::{within, AgentUri, DeliveryError, Node, PeerId, RemoteActor, RemoteRequest},
    prelude::Clock,
};

/// A typed actor address restricted to one fixed voter set.
///
/// During a partition an isolated primary may still advertise the address.
/// The client can contact every advertised primary in this group with the
/// same request. A retry uses the original caller identity, sequence and
/// recorded inputs. A timeout still leaves the outcome uncertain.
pub struct DurableClient<A: DurableActor> {
    pub(super) target: [u8; 32],
    pub(super) caller: PeerId,
    routes: Arc<[RemoteActor]>,
    clock: Arc<dyn Clock>,
    actor: PhantomData<fn() -> A>,
}

impl<A: DurableActor> Clone for DurableClient<A> {
    fn clone(&self) -> Self {
        Self {
            target: self.target,
            caller: self.caller,
            routes: self.routes.clone(),
            clock: self.clock.clone(),
            actor: PhantomData,
        }
    }
}

impl Node {
    /// Bind an authorized external client to a durable actor's physical
    /// membership. The set must be the same on the client and all voters.
    pub fn durable_actor<A: DurableActor>(
        &self,
        address: &AgentUri,
        voters: impl IntoIterator<Item = PeerId>,
    ) -> io::Result<DurableClient<A>> {
        let mut voters = voters.into_iter().collect::<Vec<_>>();
        let (_, target) = placement::<A>(address, &mut voters)?;
        if !voters.iter().all(|&id| id == self.id() || self.trusts(id)) {
            return Err(invalid("every other voter must be a trusted peer"));
        }
        let routes = voters
            .into_iter()
            .map(|peer| self.actor_at(peer, address))
            .collect();
        Ok(DurableClient {
            target,
            caller: self.id(),
            routes,
            clock: self.clock(),
            actor: PhantomData,
        })
    }
}

impl<A: DurableActor> DurableClient<A> {
    /// Resolve the current primary and obtain a committed reply. Keep the
    /// same sequence and input across leadership changes and reconnects.
    pub async fn ask(
        &self,
        mut request: DurableRequest<A::Command>,
        timeout: Duration,
    ) -> Result<A::Reply, DeliveryError> {
        request.target = Some(self.target);
        self.retry(request, timeout).await
    }

    /// The canonical address shared by every voter in this fixed group.
    pub fn address(&self) -> &str {
        // Placement requires at least three distinct voters.
        self.routes[0].address()
    }

    pub(super) async fn retry(
        &self,
        request: impl RemoteRequest<Response = A::Reply> + Clone,
        timeout: Duration,
    ) -> Result<A::Reply, DeliveryError> {
        if timeout.is_zero() {
            return Err(DeliveryError::Timeout);
        }
        let clock = self.clock.as_ref();
        within(clock, timeout, async {
            let mut pause = Duration::from_millis(10);
            loop {
                let mut attempts = FuturesUnordered::new();
                for route in self.routes.iter() {
                    match route.peer() {
                        Ok(_) => attempts.push(route.ask_with_timeout(
                            request.clone(),
                            timeout.min(Duration::from_millis(500)),
                        )),
                        Err(DeliveryError::NoRoute) => (),
                        Err(error) => return Err(error),
                    }
                }
                let mut failure = None;
                while let Some(result) = attempts.next().await {
                    match result {
                        Ok(reply) => return Ok(reply),
                        Err(
                            DeliveryError::NoRoute
                            | DeliveryError::StaleRoute
                            | DeliveryError::NotPrimary
                            | DeliveryError::Disconnected
                            | DeliveryError::Busy
                            | DeliveryError::Timeout
                            | DeliveryError::Unavailable,
                        ) => (),
                        Err(error) => failure = Some(error),
                    }
                }
                if let Some(error) = failure {
                    return Err(error);
                }
                clock.timer(clock.now() + pause).await;
                pause = (pause * 2).min(Duration::from_millis(100));
            }
        })
        .await
    }
}

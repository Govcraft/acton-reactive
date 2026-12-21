//! Authorize a device independently of the gateway serving its current session.

use std::{collections::BTreeSet, io, time::Duration};

use acton_core::storage::Scope;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{
    group::Group, outbox::DeviceGrant, shared::invalid, DurableActor, DurableClient,
    DurableRequest, ReplicaConfig,
};
use crate::{
    distributed::{DeliveryError, PeerId, RemoteRequest},
    traits::Request,
};

pub(super) const OPERATION: &str = "acton.ordered.device.v1";

impl ReplicaConfig {
    /// Authorize a single logical device through one or more trusted gateways.
    ///
    /// Give every voter the same scope and gateway roster before creating
    /// its journal. Each scope consumes one of the 128 ordered caller slots
    /// and retains an independent reply across changes of gateway or primary.
    /// A listed gateway can act for this device. It must authenticate the
    /// device and pin the scope to that channel. An ordinary [`Self::allow`]
    /// grant does not authorize any device.
    pub fn allow_device(
        mut self,
        scope: Scope,
        gateways: impl IntoIterator<Item = PeerId>,
    ) -> io::Result<Self> {
        let gateways = gateways.into_iter().collect::<BTreeSet<_>>();
        if gateways.is_empty() {
            return Err(invalid("a device requires at least one trusted gateway"));
        }
        let scope = *scope.as_bytes();
        let grants = &mut self.routes.devices;
        match grants.binary_search_by_key(&scope, |g| g.scope) {
            Ok(_) => Err(invalid("duplicate device scope")),
            Err(index) => {
                grants.insert(index, DeviceGrant { scope, gateways });
                Ok(self)
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Packet<C> {
    scope: [u8; 16],
    pub request: DurableRequest<C>,
}

impl<C: Request + Clone> Request for Packet<C> {
    type Response = C::Response;
}

impl<C: RemoteRequest + Clone> RemoteRequest for Packet<C>
where
    C::Response: DeserializeOwned,
{
    const MESSAGE_TYPE: &'static str = OPERATION;
}

impl Group {
    pub(super) fn device_caller<C>(
        &self,
        peer: PeerId,
        packet: &Packet<C>,
    ) -> Result<usize, DeliveryError> {
        if packet.request.target != Some(self.target) || packet.request.sequence == 0 {
            return Err(DeliveryError::Denied);
        }
        let devices = &self.routes.devices;
        let index = devices
            .binary_search_by_key(&packet.scope, |grant| grant.scope)
            .map_err(|_| DeliveryError::Denied)?;
        if !devices[index].gateways.contains(&peer) {
            return Err(DeliveryError::Denied);
        }
        Ok(self.clients.len() + self.routes.incoming.len() + index)
    }
}

impl<A: DurableActor> DurableClient<A> {
    pub(crate) async fn deliver_device(
        &self,
        scope: Scope,
        sequence: u64,
        command: A::Command,
        timeout: Duration,
    ) -> Result<A::Reply, DeliveryError> {
        let mut request = DurableRequest::new(sequence, command);
        request.target = Some(self.target);
        self.retry(
            Packet {
                scope: *scope.as_bytes(),
                request,
            },
            timeout,
        )
        .await
    }
}

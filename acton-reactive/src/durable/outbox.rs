//! The send side of a replicated transition. No sockets, clocks or disk
//! operations are reachable through this capability.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io,
};

use acton_consensus::StateRoot;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    group::placement,
    model::MAX_CHANGE,
    shared::{bytes, invalid, value},
    DurableActor, DurableRequest, RecordedInput, ReplicaConfig,
};
use crate::{
    distributed::{valid_name, AgentUri, DeliveryError, PeerId, RemoteRequest},
    prelude::Request,
};

const MAX_PENDING: usize = 64;
const MAX_DESTINATIONS: usize = 16;
// Leave room for a receiving transition's caller index and proof.
pub(super) const MAX_REQUEST: usize = MAX_CHANGE - 512;

#[derive(Debug, Clone, Serialize)]
pub(super) struct Route {
    pub address: String,
    pub members: Vec<PeerId>,
    pub binding: StateRoot,
    schema: &'static str,
    operation: &'static str,
}

impl Route {
    fn new<A: DurableActor>(
        address: &AgentUri,
        members: impl IntoIterator<Item = PeerId>,
    ) -> io::Result<Self> {
        let mut members = members.into_iter().collect::<Vec<_>>();
        let (_, binding) = placement::<A>(address, &mut members)?;
        Ok(Self {
            address: address.canonical(),
            members,
            binding,
            schema: A::SCHEMA,
            operation: A::Command::MESSAGE_TYPE,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct DeviceGrant {
    pub scope: [u8; 16],
    pub gateways: BTreeSet<PeerId>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(super) struct Routes {
    // Preserve the v11.0 journal binding when no device is authorized.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<DeviceGrant>,
    pub incoming: BTreeMap<String, Route>,
    pub outgoing: BTreeMap<String, Route>,
}

impl Routes {
    pub fn peers(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.incoming
            .values()
            .chain(self.outgoing.values())
            .flat_map(|r| r.members.iter().copied())
            .chain(
                self.devices
                    .iter()
                    .flat_map(|grant| grant.gateways.iter().copied()),
            )
    }

    pub fn source(&self, peer: PeerId, source: StateRoot) -> Result<usize, DeliveryError> {
        self.incoming
            .values()
            .position(|r| r.binding == source && r.members.contains(&peer))
            .ok_or(DeliveryError::Denied)
    }
}

impl ReplicaConfig {
    /// Declare one ordered destination. Every member uses the same labels
    /// and rosters. The destination must reciprocate with `receive_from`.
    pub fn send_to<A: DurableActor>(
        mut self,
        label: &str,
        address: &AgentUri,
        members: impl IntoIterator<Item = PeerId>,
    ) -> io::Result<Self> {
        let route = Route::new::<A>(address, members)?;
        let routes = &mut self.routes.outgoing;
        if !valid_name(label)
            || routes.len() >= MAX_DESTINATIONS
            || routes.contains_key(label)
            || routes.values().any(|r| r.address == route.address)
        {
            return Err(invalid(
                "invalid or duplicate destination, or more than 16 destinations",
            ));
        }
        routes.insert(label.to_owned(), route);
        Ok(self)
    }

    /// Authorize a source actor group. A sender change within the group
    /// continues the same inbox sequence. An ordinary client permission
    /// does not grant permission to write as that actor.
    pub fn receive_from<A: DurableActor>(
        mut self,
        address: &AgentUri,
        members: impl IntoIterator<Item = PeerId>,
    ) -> io::Result<Self> {
        let route = Route::new::<A>(address, members)?;
        if self
            .routes
            .incoming
            .insert(route.address.clone(), route)
            .is_some()
        {
            return Err(invalid("duplicate source address"));
        }
        Ok(self)
    }
}

/// Typed outgoing messages staged in the current state transition.
///
/// A command can enqueue several outputs. All must fit before the command
/// can commit. A receiving quorum must commit each output before the sending
/// group can remove it. The order is FIFO per destination.
pub struct Outbox<'a> {
    routes: &'a Routes,
    queues: &'a mut [Queue],
    error: Option<DeliveryError>,
}

impl<'a> Outbox<'a> {
    pub(super) const fn new(routes: &'a Routes, queues: &'a mut [Queue]) -> Self {
        Self {
            routes,
            queues,
            error: None,
        }
    }

    /// Stage a command for a configured actor. Use recorded inputs only.
    /// A failure aborts the entire transaction even if the caller ignores it.
    pub fn send<A: DurableActor>(
        &mut self,
        label: &str,
        command: &A::Command,
        input: RecordedInput,
    ) -> Result<(), DeliveryError> {
        self.finish()?;
        let result = self.enqueue::<A>(label, command, input);
        self.error = result.err();
        result
    }

    pub(super) fn finish(&self) -> Result<(), DeliveryError> {
        self.error.map_or(Ok(()), Err)
    }

    fn enqueue<A: DurableActor>(
        &mut self,
        label: &str,
        command: &A::Command,
        input: RecordedInput,
    ) -> Result<(), DeliveryError> {
        let index = self
            .routes
            .outgoing
            .iter()
            .position(|(name, route)| {
                name == label
                    && route.schema == A::SCHEMA
                    && route.operation == A::Command::MESSAGE_TYPE
            })
            .ok_or(DeliveryError::Denied)?;
        if pending(self.queues) >= MAX_PENDING {
            return Err(DeliveryError::Busy);
        }
        let queue = self.queues.get_mut(index).ok_or(DeliveryError::Protocol)?;
        let sequence = queue.next()?;
        let command = value(command)?;
        let decoded = serde_json::from_value::<A::Command>(command.clone())
            .map_err(|_| DeliveryError::InvalidMessage)?;
        if value(&decoded)? != command {
            return Err(DeliveryError::InvalidMessage);
        }
        let request = DurableRequest::new(sequence, command).with_input(input);
        if bytes(&request)?.len() > MAX_REQUEST {
            return Err(DeliveryError::TooLarge);
        }
        queue.items.push_back(request);
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Queue {
    confirmed: u64,
    items: VecDeque<DurableRequest<Value>>,
}

impl Queue {
    fn next(&self) -> Result<u64, DeliveryError> {
        self.items
            .back()
            .map_or(self.confirmed, |request| request.sequence)
            .checked_add(1)
            .ok_or(DeliveryError::OutOfOrder)
    }

    pub fn validate(&self) -> Result<u64, DeliveryError> {
        let mut previous = self.confirmed;
        for item in &self.items {
            if previous.checked_add(1) != Some(item.sequence)
                || item.target.is_some()
                || bytes(item)?.len() > MAX_REQUEST
            {
                return Err(DeliveryError::Protocol);
            }
            previous = item.sequence;
        }
        Ok(self.confirmed)
    }

    pub fn head(&self) -> Option<&DurableRequest<Value>> {
        self.items.front()
    }

    pub fn acknowledged(&self, sequence: u64) -> Result<bool, DeliveryError> {
        if sequence != 0 && sequence <= self.confirmed {
            return Ok(true);
        }
        if self.head().is_some_and(|item| item.sequence == sequence) {
            return Ok(false);
        }
        Err(DeliveryError::OutOfOrder)
    }

    pub fn confirm(&mut self, sequence: u64) -> Result<(), DeliveryError> {
        if self.acknowledged(sequence)? {
            return Err(DeliveryError::Conflict);
        }
        self.items.pop_front();
        self.confirmed = sequence;
        Ok(())
    }
}

pub(super) fn pending(queues: &[Queue]) -> usize {
    queues.iter().map(|queue| queue.items.len()).sum()
}

pub(super) fn validate(queues: &[Queue]) -> Result<u64, DeliveryError> {
    if pending(queues) > MAX_PENDING {
        return Err(DeliveryError::Protocol);
    }
    queues.iter().try_fold(0u64, |count, q| {
        count
            .checked_add(q.validate()?)
            .ok_or(DeliveryError::Protocol)
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delivery {
    pub source: StateRoot,
    pub destination: StateRoot,
    pub request: DurableRequest<Value>,
}

impl Request for Delivery {
    type Response = ();
}
impl RemoteRequest for Delivery {
    const MESSAGE_TYPE: &'static str = "acton.outbox.deliver.v1";
}

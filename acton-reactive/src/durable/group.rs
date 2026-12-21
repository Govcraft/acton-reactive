//! Bind a protocol group to actor identity, schema and credential pins.

use std::{io, time::Duration};

use acton_consensus::{ClusterConfig, Message, ReplicaId, StateRoot};
use serde::{Deserialize, Serialize};

use super::{
    model::{Change, Model, MAX_CHANGE, MAX_SNAPSHOT, SNAPSHOT_INTERVAL},
    outbox::{Delivery, Routes},
    shared::{bytes, digest, endpoint, invalid},
    DurableActor, ReplicaConfig,
};
use crate::{
    distributed::{valid_name, AgentUri, DeliveryError, PeerId, RemoteRequest},
    prelude::Request,
};

#[derive(Debug)]
pub(super) struct Group {
    pub address: AgentUri,
    pub endpoint: AgentUri,
    pub scope: StateRoot,
    pub target: StateRoot,
    pub members: Vec<PeerId>,
    pub clients: Vec<PeerId>,
    pub local_only: bool,
    pub routes: Routes,
    pub local: ReplicaId,
    pub config: ClusterConfig,
    pub pulse: Duration,
}

impl Group {
    pub fn new<A: DurableActor>(settings: &ReplicaConfig, local: PeerId) -> io::Result<Self> {
        let address = &settings.address;
        let mut members = settings.members.clone();
        let (config, target) = placement::<A>(address, &mut members)?;
        let clients = if settings.local_only {
            if !settings.clients.is_empty()
                || !settings.routes.incoming.is_empty()
                || !settings.routes.devices.is_empty()
            {
                return Err(invalid("local-only actors cannot have remote callers"));
            }
            let mut ids = members.clone();
            ids.sort_unstable();
            ids
        } else {
            settings.clients.iter().copied().collect::<Vec<_>>()
        };
        let routes = settings.routes.clone();
        #[cfg(feature = "portable")]
        if !routes.devices.is_empty() && A::Command::MESSAGE_TYPE == super::device::OPERATION {
            return Err(invalid(
                "device delivery operation is reserved for gateway traffic",
            ));
        }
        let callers = clients.len() + routes.incoming.len() + routes.devices.len();
        if !(1..=128).contains(&callers) {
            return Err(invalid(
                "an ordered actor needs 1 to 128 authorized callers",
            ));
        }
        if !(Duration::from_millis(1)..=Duration::from_secs(60)).contains(&settings.pulse) {
            return Err(invalid("pulse must be between 1 ms and 60 seconds"));
        }
        let canonical = address.canonical();
        let local =
            index_of(&members, local).ok_or_else(|| invalid("local node is not a voter"))?;
        let scope = digest(
            &bytes(&(
                if settings.local_only {
                    "acton.local.v1"
                } else {
                    "acton.ordered.v1"
                },
                &canonical,
                A::SCHEMA,
                A::Command::MESSAGE_TYPE,
                &members,
                &clients,
            ))
            .map_err(invalid)?,
        );
        let scope = if routes.incoming.is_empty()
            && routes.outgoing.is_empty()
            && routes.devices.is_empty()
        {
            scope
        } else {
            digest(&bytes(&("acton.transactions.v1", scope, &routes)).map_err(invalid)?)
        };
        let endpoint = endpoint("ordered", address, scope)?;
        Ok(Self {
            address: address.clone(),
            endpoint,
            scope,
            target,
            members,
            clients,
            local_only: settings.local_only,
            routes,
            local,
            config,
            pulse: settings.pulse,
        })
    }

    pub fn peer(&self, member: ReplicaId) -> PeerId {
        self.members[usize::from(member.0)]
    }

    pub fn caller_count(&self) -> usize {
        self.clients.len() + self.routes.incoming.len() + self.routes.devices.len()
    }

    pub fn delivery_caller(&self, peer: PeerId, packet: &Delivery) -> Result<usize, DeliveryError> {
        if packet.destination != self.target || packet.request.target.is_some() {
            return Err(DeliveryError::Denied);
        }
        Ok(self.clients.len() + self.routes.source(peer, packet.source)?)
    }

    pub fn caller(&self, peer: PeerId) -> Result<usize, DeliveryError> {
        self.clients
            .binary_search(&peer)
            .map_err(|_| DeliveryError::Denied)
    }

    pub fn verify<A: DurableActor>(
        &self,
        peer: PeerId,
        packet: &Replication,
    ) -> Result<ReplicaId, DeliveryError> {
        let from = index_of(&self.members, peer).ok_or(DeliveryError::Denied)?;
        if from == self.local
            || packet.generation == 0
            || self.scope != packet.scope
            || !packet.message.valid_from(from, &self.config)
        {
            return Err(DeliveryError::Protocol);
        }
        let check = |change: &Change| {
            if !change.intent.valid(self) || bytes(change)?.len() > MAX_CHANGE {
                return Err(DeliveryError::Protocol);
            }
            Ok(())
        };
        let log = |suffix: &[(u64, Change)]| {
            if suffix.len() as u64 > SNAPSHOT_INTERVAL {
                return Err(DeliveryError::Protocol);
            }
            suffix.iter().try_for_each(|(_, change)| check(change))
        };
        match &packet.message {
            Message::Prepare { op, .. } => check(op)?,
            Message::PrepareBatch { ops, .. } => {
                if ops.len() as u64 > SNAPSHOT_INTERVAL {
                    return Err(DeliveryError::Protocol);
                }
                ops.iter().try_for_each(check)?;
            }
            Message::NewStateSnapshot {
                boundary,
                snapshot,
                state_root,
                log_suffix,
                ..
            } => {
                if snapshot.len() > MAX_SNAPSHOT || digest(snapshot) != *state_root {
                    return Err(DeliveryError::Protocol);
                }
                let model: Model =
                    serde_json::from_slice(snapshot).map_err(|_| DeliveryError::Protocol)?;
                model.validate::<A>(self, *boundary)?;
                log(log_suffix)?;
            }
            Message::StartView { log: suffix, .. }
            | Message::DoViewChange { log: suffix, .. }
            | Message::RecoveryResponse {
                log: Some(suffix), ..
            }
            | Message::NewState {
                log_suffix: suffix, ..
            } => log(suffix)?,
            _ => (),
        }
        Ok(from)
    }
}

pub(super) fn placement<A: DurableActor>(
    address: &AgentUri,
    members: &mut [PeerId],
) -> io::Result<(ClusterConfig, StateRoot)> {
    let count = u8::try_from(members.len()).map_err(invalid)?;
    let config = ClusterConfig::new(count, 2, 10)
        .map_err(invalid)?
        .with_view_change_timeout_cap_pulses(80);
    members.sort_unstable();
    if members.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid("duplicate voting identity"));
    }
    if !valid_name(A::SCHEMA)
        || !valid_name(A::Command::MESSAGE_TYPE)
        || A::Command::MESSAGE_TYPE == Delivery::MESSAGE_TYPE
    {
        return Err(invalid("invalid actor schema or command name"));
    }
    let canonical = address.canonical();
    // Stable address-based placement distributes initial primaries
    // independently of member order or process scheduling.
    let hash = digest(canonical.as_bytes());
    let offset = usize::from(u16::from_be_bytes([hash[0], hash[1]])) % members.len();
    members.rotate_left(offset);
    let target = digest(
        &bytes(&(
            "acton.target.v1",
            canonical,
            A::SCHEMA,
            A::Command::MESSAGE_TYPE,
            members,
        ))
        .map_err(invalid)?,
    );
    Ok((config, target))
}

fn index_of(members: &[PeerId], peer: PeerId) -> Option<ReplicaId> {
    let index = members.iter().position(|id| *id == peer)?;
    Some(ReplicaId(u8::try_from(index).ok()?))
}

/// The sender's identity comes exclusively from the authenticated session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Replication {
    pub scope: StateRoot,
    pub generation: u64,
    pub message: Message<Change>,
}

impl Request for Replication {
    type Response = ();
}

impl RemoteRequest for Replication {
    const MESSAGE_TYPE: &'static str = "acton.replication.v1";
}

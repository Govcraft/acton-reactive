//! A single deterministic step produces a complete replacement image and
//! network effects. The driver must finish the image write before emitting
//! any effect, acknowledging a command or publishing a new status.

use std::{io, marker::PhantomData, sync::Arc};

use acton_consensus::{Effect, Effects, Message, Replica, ReplicaId, StateRoot};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    group::{Group, Replication},
    model::{Change, Intent, Model, MAX_CHANGE, SNAPSHOT_INTERVAL},
    outbox::{self, Queue},
    shared::{bytes, digest},
    store::Start,
    DurableActor,
};
use crate::distributed::{DeliveryError, PeerId};

/// The observable role of a durable actor on one node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaRole {
    /// Admits ordered commands. Each new result still needs a quorum.
    Primary,
    /// Maintains a durable copy of the actor.
    Backup,
    /// The group is choosing a new primary.
    ChangingView,
    /// A replacement is recovering from a quorum and cannot vote yet.
    Recovering,
    /// The local replica shut down.
    Stopped,
    /// Persistence, replay or registration failed. The replica has stopped.
    Failed,
}

/// Last durably recorded progress on one replica.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaStatus {
    /// The local replica's role.
    pub role: ReplicaRole,
    /// Authenticated primary in a normal view, if known.
    pub primary: Option<PeerId>,
    /// Current protocol view.
    pub view: u64,
    /// Local incarnation, increased at each restart.
    pub generation: u64,
    /// Highest retained log position, which may still be awaiting a quorum.
    pub prepared: u64,
    /// Highest committed command position, including compacted operations.
    pub committed: u64,
    /// Committed messages still awaiting a replicated delivery confirmation.
    pub pending_deliveries: usize,
    /// Position represented by the current snapshot.
    pub snapshot_through: u64,
    /// Digest covering the state and retained client replies.
    pub state_root: StateRoot,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    version: u8,
    scope: StateRoot,
    owner: PeerId,
    generation: u64,
    peers: Vec<u64>,
    view: u64,
    last_normal_view: u64,
    recovering: bool,
    snapshot: Model,
    suffix: Vec<(u64, Change)>,
    committed: u64,
    state_root: StateRoot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Position {
    view: u64,
    last_normal: u64,
    recovering: bool,
    epoch: u64,
    head: u64,
    committed: u64,
}

impl Position {
    fn of(replica: &Replica<Change>) -> Self {
        Self {
            view: replica.view(),
            last_normal: replica.last_normal_view(),
            recovering: replica.is_recovering(),
            epoch: replica.log_epoch(),
            head: replica.op_number(),
            committed: replica.commit_number(),
        }
    }
}

pub(super) struct Batch {
    pub image: Option<Vec<u8>>,
    pub outgoing: Vec<(PeerId, Replication)>,
}

pub(super) struct Machine<A> {
    pub group: Arc<Group>,
    replica: Replica<Change>,
    snapshot: Model,
    applied: Arc<Model>,
    peers: Vec<u64>,
    written: Option<Position>,
    actor: PhantomData<fn() -> A>,
}

fn corrupt(reason: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_string())
}

impl<A: DurableActor> Machine<A> {
    pub fn open(
        group: Arc<Group>,
        start: Start,
        image: Option<&[u8]>,
    ) -> io::Result<(Self, Batch)> {
        let (mut machine, effects) = match (start, image) {
            (Start::Resume, Some(data)) => {
                Self::resume(group, serde_json::from_slice(data).map_err(corrupt)?)?
            }
            (Start::Resume, None) => return Err(io::ErrorKind::NotFound.into()),
            (_, Some(_)) => return Err(io::ErrorKind::AlreadyExists.into()),
            (Start::Create, None) => Self::fresh(group, None)?,
            (Start::Replace(generation), None) if generation > 1 => {
                Self::fresh(group, Some(generation))?
            }
            (Start::Replace(_), None) => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let batch = machine.finish(effects).map_err(corrupt)?;
        Ok((machine, batch))
    }

    fn fresh(group: Arc<Group>, replacement: Option<u64>) -> io::Result<(Self, Effects<Change>)> {
        let (mut replica, effects) = if let Some(nonce) = replacement {
            Replica::cold_start_corrupt(group.config, group.local, nonce).map_err(corrupt)?
        } else {
            (
                Replica::new(group.config, group.local).map_err(corrupt)?,
                Vec::new(),
            )
        };
        replica
            .set_generation(replacement.unwrap_or(1))
            .map_err(corrupt)?;
        let snapshot = Model::initial::<A>(&group).map_err(corrupt)?;
        Ok((
            Self {
                peers: vec![0; group.members.len()],
                group,
                replica,
                applied: Arc::new(snapshot.clone()),
                snapshot,
                written: None,
                actor: PhantomData,
            },
            effects,
        ))
    }

    fn resume(group: Arc<Group>, image: Image) -> io::Result<(Self, Effects<Change>)> {
        if image.version != 1
            || image.scope != group.scope
            || image.owner != group.peer(group.local)
            || image.peers.len() != group.members.len()
            || image.generation == 0
            || image.peers[usize::from(group.local.0)] != 0
            || image.suffix.len() as u64 > SNAPSHOT_INTERVAL
        {
            return Err(corrupt("wrong actor, member, schema or journal format"));
        }
        let generation = image
            .generation
            .checked_add(1)
            .ok_or_else(|| corrupt("generation exhausted"))?;
        if image.recovering {
            if image.committed != 0 || !image.suffix.is_empty() {
                return Err(corrupt("unexpected state during recovery"));
            }
            let (mut machine, effects) = Self::fresh(group, Some(generation))?;
            machine.peers = image.peers;
            return Ok((machine, effects));
        }
        let base = image.snapshot.through;
        image
            .snapshot
            .validate::<A>(&group, base)
            .map_err(corrupt)?;
        let (mut replica, effects) = Replica::cold_start_committed(
            group.config,
            group.local,
            image.view,
            base,
            image.suffix,
            image.last_normal_view,
            image.committed,
        )
        .map_err(corrupt)?;
        replica.set_generation(generation).map_err(corrupt)?;
        let mut machine = Self {
            group,
            replica,
            applied: Arc::new(image.snapshot.clone()),
            snapshot: image.snapshot,
            peers: image.peers,
            written: None,
            actor: PhantomData,
        };
        machine.apply_log().map_err(corrupt)?;
        if machine.applied.root().map_err(corrupt)? != image.state_root {
            return Err(corrupt("committed actor state diverged during replay"));
        }
        Ok((machine, effects))
    }

    pub fn status(&self) -> Result<ReplicaStatus, DeliveryError> {
        let role = if self.replica.is_recovering() {
            ReplicaRole::Recovering
        } else if !self.replica.is_normal() {
            ReplicaRole::ChangingView
        } else if self.replica.is_primary() {
            ReplicaRole::Primary
        } else {
            ReplicaRole::Backup
        };
        Ok(ReplicaStatus {
            role,
            primary: self
                .replica
                .is_normal()
                .then(|| self.group.peer(self.replica.primary())),
            view: self.replica.view(),
            generation: self.replica.generation(),
            prepared: self.replica.op_number(),
            committed: self.applied.through,
            pending_deliveries: outbox::pending(&self.applied.queues),
            snapshot_through: self.snapshot.through,
            state_root: self.applied.root()?,
        })
    }

    pub fn applied(&self) -> Arc<Model> {
        self.applied.clone()
    }

    pub fn queues(&self) -> &[Queue] {
        &self.applied.queues
    }

    pub fn cached(&self, intent: &Intent) -> Result<Option<Value>, DeliveryError> {
        self.applied.cached(intent)
    }

    pub fn primary(&self) -> bool {
        self.replica.is_normal() && self.replica.is_primary()
    }

    pub fn pending(&self, intent: &Intent) -> bool {
        self.replica
            .log()
            .last()
            .is_some_and(|(number, op)| *number > self.applied.through && op.intent == *intent)
    }

    // Only one speculative command per actor. Conflicting concurrent
    // requests cannot both advance from the same committed state.
    pub fn propose(&mut self, intent: Intent) -> Result<Effects<Change>, DeliveryError> {
        if !self.primary() {
            return Err(DeliveryError::NotPrimary);
        }
        if self.replica.op_number() != self.applied.through {
            return if self.pending(&intent) {
                Ok(Vec::new())
            } else {
                Err(DeliveryError::Busy)
            };
        }
        let op = self.applied.propose::<A>(&self.group, intent)?;
        self.replica
            .propose(op)
            .map_err(|_| DeliveryError::Unavailable)
    }

    pub fn pulse(&mut self) -> Result<Batch, DeliveryError> {
        let effects = self.replica.on_pulse();
        self.finish(effects)
    }

    pub fn receive(
        &mut self,
        from: ReplicaId,
        packet: Replication,
    ) -> Result<Batch, DeliveryError> {
        let seen = self
            .peers
            .get_mut(usize::from(from.0))
            .ok_or(DeliveryError::Denied)?;
        if packet.generation < *seen {
            return Ok(Batch {
                image: None,
                outgoing: Vec::new(),
            });
        }
        if packet.generation > *seen {
            *seen = packet.generation;
            self.written = None;
        }
        let effects = self
            .replica
            .on_message_from(from, packet.generation, packet.message);
        self.finish(effects)
    }

    pub fn finish(&mut self, effects: Effects<Change>) -> Result<Batch, DeliveryError> {
        let mut outgoing = Vec::new();
        for effect in effects {
            match effect {
                Effect::Send { to, message } => {
                    outgoing.push((self.group.peer(to), self.packet(message)));
                }
                Effect::Broadcast { message } => {
                    let packet = self.packet(message);
                    for &member in &self.group.members {
                        if member != self.group.peer(self.group.local) {
                            outgoing.push((member, packet.clone()));
                        }
                    }
                }
                Effect::SendSnapshot {
                    to,
                    view,
                    boundary,
                    log_suffix,
                    op_number,
                    commit_number,
                } => {
                    if self.snapshot.through != boundary {
                        return Err(DeliveryError::Protocol);
                    }
                    let snapshot = bytes(&self.snapshot)?;
                    let message = Message::NewStateSnapshot {
                        view,
                        boundary,
                        log_suffix,
                        op_number,
                        commit_number,
                        state_root: digest(&snapshot),
                        snapshot: snapshot.into(),
                    };
                    outgoing.push((self.group.peer(to), self.packet(message)));
                }
                Effect::InstallSnapshot { snapshot, boundary } => {
                    let incoming: Model =
                        serde_json::from_slice(&snapshot).map_err(|_| DeliveryError::Protocol)?;
                    incoming.validate::<A>(&self.group, boundary)?;
                    if boundary < self.applied.through {
                        return Err(DeliveryError::Protocol);
                    }
                    self.applied = Arc::new(incoming.clone());
                    self.snapshot = incoming;
                }
                // A new view can re-emit already applied entries. Use the
                // absolute log watermark to decide what needs applying.
                Effect::Committed { .. } => (),
            }
        }
        let position = Position::of(&self.replica);
        let image = if self.written == Some(position) {
            None
        } else {
            self.apply_log()?;
            if self.applied.through - self.snapshot.through >= SNAPSHOT_INTERVAL {
                self.snapshot = (*self.applied).clone();
                self.replica
                    .trim_to(self.snapshot.through)
                    .map_err(|_| DeliveryError::Protocol)?;
            }
            self.written = Some(Position::of(&self.replica));
            Some(self.encode()?)
        };
        Ok(Batch { image, outgoing })
    }

    fn apply_log(&mut self) -> Result<(), DeliveryError> {
        if self.replica.base() != self.snapshot.through
            || self.replica.commit_number() < self.applied.through
        {
            return Err(DeliveryError::Protocol);
        }
        let mut predicted = self.applied.clone();
        for (number, change) in self.replica.log() {
            if *number <= self.applied.through {
                continue;
            }
            if predicted.through.checked_add(1) != Some(*number)
                || bytes(change)?.len() > MAX_CHANGE
            {
                return Err(DeliveryError::Protocol);
            }
            // Validate speculative entries before releasing PrepareOk.
            predicted = Arc::new(predicted.replay::<A>(&self.group, change)?);
            if *number <= self.replica.commit_number() {
                self.applied = predicted.clone();
            }
        }
        if self.applied.through != self.replica.commit_number()
            || self.replica.op_number() - self.applied.through > 1
        {
            return Err(DeliveryError::Protocol);
        }
        Ok(())
    }

    fn packet(&self, message: Message<Change>) -> Replication {
        Replication {
            scope: self.group.scope,
            generation: self.replica.generation(),
            message,
        }
    }

    fn encode(&self) -> Result<Vec<u8>, DeliveryError> {
        bytes(&Image {
            version: 1,
            scope: self.group.scope,
            owner: self.group.peer(self.group.local),
            generation: self.replica.generation(),
            peers: self.peers.clone(),
            view: self.replica.view(),
            last_normal_view: self.replica.last_normal_view(),
            recovering: self.replica.is_recovering(),
            snapshot: self.snapshot.clone(),
            suffix: self.replica.log().to_vec(),
            committed: self.replica.commit_number(),
            state_root: self.applied.root()?,
        })
    }
}

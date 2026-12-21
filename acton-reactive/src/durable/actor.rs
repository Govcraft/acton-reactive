//! Public inputs to an ordered actor.

use std::{collections::BTreeSet, path::PathBuf, time::Duration};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{outbox::Routes, Outbox};
use crate::{
    distributed::{AgentUri, DeliveryError, PeerId, RemoteRequest},
    prelude::{ActonMessage, Request},
};

/// External observations captured as part of a durable command.
///
/// The caller chooses the time unit and the random seed. Include additional
/// facts, such as a completed I/O result, in the command itself.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedInput {
    /// Application time observed when the command was created.
    pub tick: u64,
    /// Deterministic seed for this particular command.
    pub seed: u64,
}

/// A replayable state transition for one logical actor.
///
/// `Default` and `apply` must be deterministic. The runtime can evaluate
/// a transition speculatively, on several replicas and during recovery.
/// Keep network calls, filesystem changes, wall clocks and fresh entropy
/// outside these methods. Model domain failures as typed replies.
pub trait DurableActor: Default + Serialize + DeserializeOwned + Send + 'static {
    /// Stable state schema, including a version. Changing this identifier
    /// prevents accidentally opening an incompatible history.
    const SCHEMA: &'static str;
    /// A single command type, often an enum of queries and mutations.
    type Command: RemoteRequest<Response = Self::Reply> + Clone + DeserializeOwned;
    /// A deterministic result retained with the last command per caller.
    type Reply: ActonMessage + Clone + Serialize + DeserializeOwned;
    /// Apply a command using only the current state and recorded inputs.
    fn apply(&mut self, command: Self::Command, input: RecordedInput) -> Self::Reply;

    /// Stage outgoing commands using the resulting state and reply.
    ///
    /// This hook runs during speculation and replay. Keep it deterministic
    /// and free of I/O. Failure rejects the input, state and all staged sends.
    /// A committed reply means the outgoing messages are durable. Their
    /// destinations may still be disconnected.
    fn emit(
        &self,
        _command: &Self::Command,
        _input: RecordedInput,
        _reply: &Self::Reply,
        _outbox: &mut Outbox<'_>,
    ) -> Result<(), DeliveryError> {
        Ok(())
    }
}

/// One operation in an authenticated caller's per-actor sequence.
///
/// Start at one and wait for a reply before advancing. If the outcome is
/// uncertain, repeat the exact request. Only the latest reply is retained.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurableRequest<C> {
    /// Monotonically increasing per (actor, caller certificate) pair.
    pub sequence: u64,
    /// External input retained for deterministic replay.
    pub input: RecordedInput,
    /// Typed operation to execute.
    pub command: C,
    // Bound by DurableClient before an idempotent retry may cross peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<[u8; 32]>,
}

impl<C> DurableRequest<C> {
    /// A command that needs no clock or random input.
    pub const fn new(sequence: u64, command: C) -> Self {
        Self {
            sequence,
            command,
            target: None,
            input: RecordedInput { tick: 0, seed: 0 },
        }
    }

    /// Record an explicit time and seed.
    #[must_use]
    pub const fn with_input(mut self, input: RecordedInput) -> Self {
        self.input = input;
        self
    }
}

impl<C: Request + Clone> Request for DurableRequest<C> {
    type Response = C::Response;
}

impl<C> RemoteRequest for DurableRequest<C>
where
    C: RemoteRequest + Clone,
    C::Response: DeserializeOwned,
{
    const MESSAGE_TYPE: &'static str = C::MESSAGE_TYPE;
}

/// Register a replica on one node. Every member must agree on the
/// canonical address, voters, authorized callers and state schema.
#[derive(Clone, Debug)]
pub struct ReplicaConfig {
    /// Canonical identity of the replicated actor.
    pub address: AgentUri,
    /// Fixed group of three or more distinct voters, odd in number.
    pub members: Vec<PeerId>,
    /// Peers allowed to submit commands. Empty by default.
    pub clients: BTreeSet<PeerId>,
    /// Path to a journal in an application-owned directory.
    pub path: PathBuf,
    /// Duration of a logical protocol pulse, using the node clock.
    pub pulse: Duration,
    pub(super) routes: Routes,
    pub(super) local_only: bool,
}

impl ReplicaConfig {
    /// Choose a fixed group and local journal. Member order does not affect
    /// placement. Each actor's address determines its first primary.
    pub fn new(
        address: AgentUri,
        members: impl IntoIterator<Item = PeerId>,
        path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            address,
            members: members.into_iter().collect(),
            clients: BTreeSet::new(),
            path: path.into(),
            pulse: Duration::from_millis(50),
            routes: Routes::default(),
            local_only: false,
        }
    }

    /// Allow a caller to submit commands to this actor.
    #[must_use]
    pub fn allow(mut self, peer: PeerId) -> Self {
        self.clients.insert(peer);
        self
    }

    /// Accept submissions only through a voter's local [`ReplicaHandle`](super::ReplicaHandle).
    /// All voters become local callers. A local group cannot also grant
    /// remote access with `allow` or `receive_from`. Replication still
    /// uses the authenticated network and a durable majority.
    #[must_use]
    pub const fn local_only(mut self) -> Self {
        self.local_only = true;
        self
    }

    /// Change the pulse duration. An idle primary sends every two pulses.
    /// A backup starts a view change after ten silent pulses.
    #[must_use]
    pub const fn with_pulse(mut self, pulse: Duration) -> Self {
        self.pulse = pulse;
        self
    }
}

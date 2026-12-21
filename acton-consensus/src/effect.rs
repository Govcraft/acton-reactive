use std::sync::Arc;

use crate::id::ReplicaId;
use crate::message::Message;

/// A host action produced by a single state transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect<O> {
    /// Deliver to one authenticated peer.
    Send { to: ReplicaId, message: Message<O> },
    /// Send to every other member in the roster.
    Broadcast { message: Message<O> },
    /// Apply an operation. Log installation may replay a committed prefix.
    Committed { op_number: u64, op: O },
    /// Attach the durable snapshot for this boundary and its digest, then send
    /// a [`Message::NewStateSnapshot`] to this peer only.
    SendSnapshot {
        to: ReplicaId,
        view: u64,
        boundary: u64,
        log_suffix: Arc<[(u64, O)]>,
        op_number: u64,
        commit_number: u64,
    },
    /// Durably replace the baseline before processing subsequent effects.
    InstallSnapshot { snapshot: Arc<[u8]>, boundary: u64 },
}

/// Actions in the order the host must process them.
pub type Effects<O> = Vec<Effect<O>>;

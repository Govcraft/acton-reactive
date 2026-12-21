//! Stable outcomes for local routing, peer transport and actor dispatch.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A failed peer operation. A timeout or a disconnect can occur *after*
/// admission. Retrying a mutation requires an application idempotency key.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DeliveryError {
    /// The node has stopped accepting work.
    Shutdown,
    /// No authorized peer currently advertises the requested address.
    NoRoute,
    /// Multiple peers advertised the address. Select a peer explicitly.
    Ambiguous,
    /// An export or operation already has this name.
    Duplicate,
    /// The route has been withdrawn or replaced.
    StaleRoute,
    /// The destination is down, restarting or closed.
    Unavailable,
    /// The peer, operation or wire name is outside the export's grants.
    Denied,
    /// A bounded queue, connection or registry reached capacity.
    Busy,
    /// A message could not be encoded or decoded.
    InvalidMessage,
    /// The encoded message exceeds the protocol bound.
    TooLarge,
    /// The operation did not complete within its deadline.
    Timeout,
    /// The delivery outcome is unknown because the connection ended.
    Disconnected,
    /// The handler released the reply address without answering.
    NoReply,
    /// The reply did not have the required type.
    UnexpectedReply,
    /// A command reused a durable sequence with different input.
    Conflict,
    /// The durable client sequence has a gap or predates its last reply.
    OutOfOrder,
    /// This replica cannot admit writes in the current view.
    NotPrimary,
    /// An isolated actor trapped or exhausted its execution budget.
    GuestTrap,
    /// The peer violated the framing or session protocol.
    Protocol,
}

impl fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Shutdown => "node shut down",
            Self::NoRoute => "no route to the requested actor",
            Self::Ambiguous => "multiple nodes advertise this actor",
            Self::Duplicate => "duplicate export or operation",
            Self::StaleRoute => "route withdrawn or replaced",
            Self::Unavailable => "actor unavailable",
            Self::Denied => "operation denied",
            Self::Busy => "capacity exhausted",
            Self::InvalidMessage => "invalid message encoding",
            Self::TooLarge => "frame exceeds protocol limit",
            Self::Timeout => "deadline elapsed",
            Self::Disconnected => "peer disconnected",
            Self::NoReply => "actor did not reply",
            Self::UnexpectedReply => "unexpected reply type",
            Self::Conflict => "command conflicts with a recorded request",
            Self::OutOfOrder => "unexpected client sequence",
            Self::NotPrimary => "replica is not the current primary",
            Self::GuestTrap => "guest execution trapped",
            Self::Protocol => "invalid peer frame",
        };
        f.write_str(message)
    }
}

impl std::error::Error for DeliveryError {}

//! Deterministic viewstamped replication for durable actors.
//!
//! Feed each [Replica] authenticated peer messages and logical clock pulses,
//! persist its updated log and metadata, then process its [Effects] in order.
//! The host owns storage, snapshot verification, transport and scheduling.
//! A log installation can replay committed operations. Restore the snapshot
//! and replay the prefix, or deduplicate by absolute operation number.
//!
//! The protocol tolerates crash failures with a fixed odd membership and
//! a reachable majority. It assumes peers execute the same protocol.

mod config;
mod effect;
mod error;
mod id;
mod message;
mod replica;
mod roster;

pub use config::ClusterConfig;
pub use effect::{Effect, Effects};
pub use error::{ConfigError, ProposeError, ReplicaError, StepDownError};
pub use id::ReplicaId;
pub use message::Message;
pub use replica::Replica;
pub use roster::Roster;

/// Digest the host verifies against the snapshot bytes before delivery.
pub type StateRoot = [u8; 32];

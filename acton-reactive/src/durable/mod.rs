//! Durable actors with ordered commands, replicated state and recoverable replies.
//!
//! A fixed odd group stores the log for each actor. Only its primary admits
//! new commands. A successful reply requires a durable majority. The same
//! command and sequence can be retried if the reply is lost.

mod actor;
mod group;
mod journal;
mod machine;
mod model;
mod service;
mod store;

pub use actor::{DurableActor, DurableRequest, RecordedInput, ReplicaConfig};
pub use machine::{ReplicaRole, ReplicaStatus};
pub use service::ReplicaHandle;
#[cfg(test)]
mod simulation;

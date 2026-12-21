//! Durable actors use an explicit consistency policy.
//!
//! With `ordered`, a primary orders commands for a fixed group and each
//! new result needs a durable majority. With `crdt`, a node persists its
//! own changes while disconnected and merges state when peers return.
//! The `durable` feature enables both policies.

pub(crate) mod journal;
pub(crate) mod shared;
#[cfg(feature = "fleet")]
pub(crate) use shared::{bytes, digest, endpoint, invalid, rejected, Lease};
mod store;

#[cfg(feature = "ordered")]
mod actor;
#[cfg(feature = "ordered")]
mod client;
#[cfg(all(feature = "ordered", feature = "portable"))]
mod device;
#[cfg(feature = "ordered")]
pub use client::DurableClient;
#[cfg(feature = "ordered")]
mod group;
#[cfg(feature = "ordered")]
mod inbox;
#[cfg(feature = "ordered")]
pub use inbox::{DurableInbox, InboxError, InboxStatus};
#[cfg(feature = "ordered")]
mod machine;
#[cfg(feature = "ordered")]
mod model;
#[cfg(feature = "ordered")]
mod outbox;
#[cfg(feature = "ordered")]
pub use outbox::Outbox;
#[cfg(feature = "ordered")]
mod service;
#[cfg(all(test, feature = "ordered"))]
mod simulation;

#[cfg(feature = "ordered")]
pub use actor::{DurableActor, DurableRequest, RecordedInput, ReplicaConfig};
#[cfg(feature = "ordered")]
pub use machine::{ReplicaRole, ReplicaStatus};
#[cfg(feature = "ordered")]
pub use service::{Checkpoint, ReplicaHandle};
#[cfg(feature = "crdt")]
mod merge;
#[cfg(feature = "crdt")]
mod merge_service;
#[cfg(feature = "crdt")]
pub use merge::{GrowOnlyCounter, LocalCommit, MergeActor, MergeConfig};
#[cfg(feature = "crdt")]
pub use merge_service::MergeHandle;

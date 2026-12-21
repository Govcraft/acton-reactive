//! Quorum-backed placement of managed actors on authenticated workers.
//!
//! All participants bind the same [`Placement`]. A voter owns one local
//! journal. Eligible workers offer a factory for the specific contract.
//! Callers use the stable agent URI through [`Node::actor`](super::Node::actor).
//! Delivery is fenced by committed assignments. External side effects
//! require their own idempotency keys or epoch fencing.

mod contract;
mod controller;
#[cfg(feature = "wasm")]
mod guest;
#[cfg(feature = "wasm")]
mod library;
mod protocol;
mod state;
mod witness;
mod worker;
#[cfg(feature = "wasm")]
pub use guest::WasmModule;

pub use contract::{Activation, Placement};
pub use controller::{Deployment, PlacementHandle};
pub use protocol::{Phase, PlacementStatus};
pub use worker::WorkerHandle;

use super::{AgentUri, DeliveryError, Export, Node, PeerId};
use crate::durable::{bytes, digest, endpoint, invalid, rejected, Lease};
use std::time::Duration;

const PULSE: Duration = Duration::from_millis(40);
const POLL: Duration = Duration::from_millis(250);
const RPC: Duration = Duration::from_secs(2);
const EXPIRY: Duration = Duration::from_secs(10);
const CAPACITY: usize = 32;
const MAX_STATE: usize = 6144;

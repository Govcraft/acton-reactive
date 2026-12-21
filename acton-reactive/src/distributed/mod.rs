//! Authenticated actor messaging between Acton runtimes.
//!
//! Each node admits an explicit set of certificate fingerprints. Exports
//! narrow that set per address and register the allowed wire operations.
//! Discovery exchanges authorized addresses on direct connections only.
//! A disconnected call has an unknown outcome and is never replayed.

#[cfg(feature = "portable")]
mod device;
mod error;
mod export;
#[cfg(feature = "fleet")]
pub mod fleet;
#[cfg(feature = "portable")]
mod gateway;
mod identity;
mod node;
mod remote;
mod session;
mod wire;

pub use crate::traits::RemoteRequest;
pub use agent_uri::AgentUri;
#[cfg(feature = "portable")]
pub use device::{DeviceLink, DevicePayload, DeviceRequest};
pub use error::DeliveryError;
#[cfg(any(feature = "ordered", feature = "crdt"))]
pub(crate) use export::{bounded_value, valid_name};
pub use export::{Export, RemoteMessage};
#[cfg(feature = "portable")]
pub use gateway::DeviceGateway;
pub use identity::{CertificateDer, Identity, PeerId, PrivateKeyDer, RootCertStore, ServerName};
#[cfg(feature = "ordered")]
pub(crate) use node::Registration;
pub(crate) use node::Registry;
pub use node::{Node, NodeConfig};
pub use remote::RemoteActor;
#[cfg(any(feature = "ordered", feature = "crdt"))]
pub(crate) use wire::within;

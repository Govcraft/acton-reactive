//! Internal operations are reachable only on purpose-specific exports.
use super::{
    super::export::{Operation, Response},
    bytes, digest, DeliveryError, PeerId,
};
use crate::prelude::{RemoteRequest, Request};
use serde::{Deserialize, Serialize};
use serde_json::Value;

macro_rules! wire {
    ($request:ty,$response:ty,$name:literal) => {
        impl Request for $request {
            type Response = $response;
        }
        impl RemoteRequest for $request {
            const MESSAGE_TYPE: &'static str = concat!("acton.fleet.", $name, ".v1");
        }
    };
}

pub(super) use wire;

/// The state of a logical actor on the current primary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// An administrator must deploy a module before the first assignment.
    #[cfg(feature = "wasm")]
    AwaitingModule,
    /// Enabled, awaiting a working host.
    Waiting,
    /// The primary has verified a live worker for this assignment.
    Running,
    /// An administrator suspended the actor.
    Stopped,
}

/// Current placement as observed by a majority-connected primary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementStatus {
    /// The current primary for the placement journal.
    pub primary: PeerId,
    /// Consensus view observed by the primary.
    pub view: u64,
    /// Last assignment number. A fresh assignment has a larger number.
    pub epoch: u64,
    /// The live host, if available.
    pub worker: Option<PeerId>,
    /// Whether the public address can accept calls.
    pub phase: Phase,
    /// Digest of the installed Wasm module, when this is a portable actor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<[u8; 32]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Manage {
    Inspect,
    #[cfg(feature = "wasm")]
    Deploy(super::library::Package),
    Relocate(PeerId),
    Stop,
    Start,
}
wire!(Manage, PlacementStatus, "manage");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Owner {
    pub worker: PeerId,
    pub token: String,
    pub epoch: u64,
    pub view: u64,
    pub primary: PeerId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<[u8; 32]>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Image {
    #[default]
    Empty,
    Saved(Value),
}

impl Image {
    pub fn hash(&self) -> Result<[u8; 32], DeliveryError> {
        Ok(digest(&bytes(self)?))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Call {
    pub caller: PeerId,
    pub op: Operation,
    pub name: String,
    pub payload: Value,
}

impl Call {
    pub fn hash(&self) -> Result<[u8; 32], DeliveryError> {
        // The same payload can cross a process with a different JSON map order.
        let mut value = serde_json::to_value(self).map_err(|_| DeliveryError::InvalidMessage)?;
        value.sort_all_objects();
        Ok(digest(&bytes(&value)?))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Work {
    Probe { renew: Option<u64> },
    Activate { owner: Owner, image: Image },
    Deliver { epoch: u64, serial: u64, call: Call },
    Retire { epoch: u64 },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Answer {
    Offer { token: String, running: Option<u64> },
    Active,
    Finished { result: Response, image: Image },
    Retired,
}
wire!(Work, Answer, "work");

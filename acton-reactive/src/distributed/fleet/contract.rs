//! Bind typed operation names, eligibility and grants to the placement log.
use super::{
    super::{
        export::{decode, encode, valid_name, Operation, Response},
        RemoteMessage, RemoteRequest,
    },
    bytes, digest, endpoint, invalid, AgentUri, DeliveryError, Export, PeerId,
};
use crate::prelude::{ActorHandle, ActorHandleInterface};
use futures_util::future::BoxFuture;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
    time::Duration,
};

type Snapshot = dyn Fn(ActorHandle, Duration) -> BoxFuture<'static, Response> + Send + Sync;

#[derive(Clone)]
pub(super) struct Route {
    pub bind: fn(Export) -> Result<Export, DeliveryError>,
    pub input: fn(Value) -> Result<(), DeliveryError>,
    pub output: fn(Value) -> Result<(), DeliveryError>,
}

fn check<T: DeserializeOwned>(payload: Value) -> Result<(), DeliveryError> {
    decode::<T>(payload).map(drop)
}

/// A versioned contract for one stable actor.
///
/// Share it across workers, controllers and administrators. Sign in each
/// node with its own identity.
/// Changing an operation, eligible peer, grant or label defines a new group.
#[derive(Clone)]
pub struct Placement {
    pub(super) address: AgentUri,
    label: String,
    pub(super) portable: bool,
    pub(super) voters: Vec<PeerId>,
    pub(super) workers: BTreeSet<PeerId>,
    pub(super) callers: BTreeSet<PeerId>,
    pub(super) admins: BTreeSet<PeerId>,
    pub(super) routes: BTreeMap<(Operation, &'static str), Route>,
    pub(super) snapshot: Option<([u8; 32], Arc<Snapshot>)>,
}

impl Placement {
    /// Declare an actor schema/version and a fixed, odd set of 3 to 31 voters.
    pub fn new(
        address: AgentUri,
        label: impl Into<String>,
        voters: impl IntoIterator<Item = PeerId>,
    ) -> Self {
        let mut voters: Vec<_> = voters.into_iter().collect();
        voters.sort_unstable();
        Self {
            address,
            label: label.into(),
            portable: false,
            voters,
            workers: BTreeSet::new(),
            callers: BTreeSet::new(),
            admins: BTreeSet::new(),
            routes: BTreeMap::new(),
            snapshot: None,
        }
    }

    /// Have eligible workers load a WebAssembly module supplied by an
    /// administrator. The guest returns a checkpoint with each reply.
    #[cfg(feature = "wasm")]
    #[must_use]
    pub const fn wasm(mut self) -> Self {
        self.portable = true;
        self
    }

    /// Allow a node to host an instance. It also needs to offer a factory.
    #[must_use]
    pub fn eligible(mut self, worker: PeerId) -> Self {
        self.workers.insert(worker);
        self
    }

    /// Grant access to the public messages and requests on this address.
    #[must_use]
    pub fn allow(mut self, caller: PeerId) -> Self {
        self.callers.insert(caller);
        self
    }

    /// Authorize placement inspection, relocation, start and stop operations.
    #[must_use]
    pub fn admin(mut self, peer: PeerId) -> Self {
        self.admins.insert(peer);
        self
    }

    /// Register a typed one-way message on the proxy and each worker.
    pub fn message<M: RemoteMessage + DeserializeOwned>(self) -> Result<Self, DeliveryError> {
        self.add(
            Operation::Send,
            M::MESSAGE_TYPE,
            Route {
                bind: Export::message::<M>,
                input: check::<M>,
                output: check::<()>,
            },
        )
    }

    /// Register one typed request and its response.
    pub fn request<R>(self) -> Result<Self, DeliveryError>
    where
        R: RemoteRequest + DeserializeOwned,
        R::Response: Serialize + DeserializeOwned,
    {
        self.add(
            Operation::Ask,
            R::MESSAGE_TYPE,
            Route {
                bind: Export::request::<R>,
                input: check::<R>,
                output: check::<R::Response>,
            },
        )
    }

    /// After each successful operation, ask the local actor for its state
    /// before acknowledging the caller. Use a serialized handler for this
    /// query. The response may occupy up to 6 KiB of JSON. Restore it with
    /// [`Activation::restore`]. Without this option a new native instance
    /// starts from the factory's initial state.
    pub fn checkpoint<R>(mut self, query: R) -> Result<Self, DeliveryError>
    where
        R: RemoteRequest + Clone,
        R::Response: Serialize + DeserializeOwned,
    {
        if self.snapshot.is_some() || !valid_name(R::MESSAGE_TYPE) {
            return Err(DeliveryError::InvalidMessage);
        }
        let mut arguments = encode(&query)?;
        arguments.sort_all_objects();
        let scope = digest(&bytes(&(R::MESSAGE_TYPE, arguments))?);
        self.snapshot = Some((
            scope,
            Arc::new(move |actor, timeout| {
                let query = query.clone();
                Box::pin(async move {
                    let value = actor
                        .ask_with_timeout(query, timeout)
                        .await
                        .map_err(|_| DeliveryError::Unavailable)?;
                    encode(&value)
                })
            }),
        ));
        Ok(self)
    }

    fn add(
        mut self,
        op: Operation,
        name: &'static str,
        route: Route,
    ) -> Result<Self, DeliveryError> {
        if !valid_name(name) {
            return Err(DeliveryError::InvalidMessage);
        }
        if self.routes.insert((op, name), route).is_some() {
            return Err(DeliveryError::Duplicate);
        }
        Ok(self)
    }

    /// Public actor URI used by ordinary remote handles.
    pub const fn address(&self) -> &AgentUri {
        &self.address
    }

    pub(super) fn bind(&self) -> io::Result<Arc<Plan>> {
        if !(3..=31).contains(&self.voters.len())
            || self.voters.len().is_multiple_of(2)
            || self.voters.windows(2).any(|pair| pair[0] == pair[1])
        {
            return Err(invalid(
                "placement needs 3 to 31 distinct voters, odd in number",
            ));
        }
        if !valid_name(&self.label)
            || self.callers.is_empty()
            || self.workers.is_empty()
            || self.routes.is_empty()
        {
            return Err(invalid(
                "placement needs a versioned label, workers, callers and operations",
            ));
        }
        if self.portable && (self.admins.is_empty() || self.snapshot.is_some()) {
            return Err(invalid(
                "Wasm requires an administrator and uses its own checkpoint",
            ));
        }
        let ops = self.routes.keys().collect::<Vec<_>>();
        let scope = digest(
            &bytes(&(
                if self.portable {
                    "acton.wasm.v1"
                } else {
                    "acton.placement.v1"
                },
                self.address.canonical(),
                &self.label,
                &self.voters,
                &self.workers,
                &self.callers,
                &self.admins,
                ops,
                self.snapshot.as_ref().map(|s| s.0),
            ))
            .map_err(invalid)?,
        );
        let path = |name| endpoint(name, &self.address, scope);
        Ok(Arc::new(Plan {
            contract: self.clone(),
            log: path("placement")?,
            offer: path("offer")?,
            admin: path("management")?,
            witness: path("witness")?,
            #[cfg(feature = "wasm")]
            library: path("modules")?,
        }))
    }
}

pub(super) struct Plan {
    pub contract: Placement,
    pub log: AgentUri,
    pub offer: AgentUri,
    pub admin: AgentUri,
    pub witness: AgentUri,
    #[cfg(feature = "wasm")]
    pub library: AgentUri,
}

/// Identity and last committed checkpoint for a fresh actor instance.
pub struct Activation {
    /// Stable address shared by every instance of this actor.
    pub address: AgentUri,
    /// The worker executing the factory.
    pub worker: PeerId,
    /// Increasing assignment number. Use this to fence external resources.
    pub epoch: u64,
    pub(super) snapshot: Option<Value>,
    #[cfg(feature = "wasm")]
    pub(super) code: Option<[u8; 32]>,
}

impl Activation {
    /// Decode the previous instance's committed state, if available.
    pub fn restore<T: DeserializeOwned>(&self) -> Result<Option<T>, DeliveryError> {
        self.snapshot.clone().map(decode).transpose()
    }
}

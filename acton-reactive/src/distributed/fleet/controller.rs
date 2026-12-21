//! Public management and per-voter lifecycle. Every journal belongs to
//! one voter. A worker or client need not be a voter.
mod leader;

use super::{
    super::{within, Registration, RemoteActor},
    contract::Plan,
    invalid,
    protocol::{Call, Manage},
    rejected,
    state::Directory,
    witness, DeliveryError, Export, Lease, Node, PeerId, Phase, Placement, PlacementStatus,
    CAPACITY, POLL, PULSE,
};
use crate::{
    durable::{ReplicaConfig, ReplicaHandle, ReplicaStatus},
    runtime::{mpsc, sync::watch},
};
use futures_channel::oneshot;
use futures_util::FutureExt;
use std::{
    io,
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// The local voter for this placement. Retain it for as long as this
/// machine should participate in voting and failover.
#[derive(Clone)]
pub struct PlacementHandle {
    replica: ReplicaHandle<Directory>,
    lease: Arc<Lease>,
    done: watch::Receiver<()>,
}

impl PlacementHandle {
    /// Local voter progress. Use [`Deployment::status`] for assignment details.
    pub fn status(&self) -> ReplicaStatus {
        self.replica.status()
    }

    /// Withdraw this controller and release its journal. Other voters
    /// continue operating as long as a majority survives.
    pub async fn shutdown(&self) {
        self.lease.0.cancel();
        let mut done = self.done.clone();
        while done.changed().await.is_ok() {}
    }
}

/// The administrative handle for one stable address. Calls resolve a
/// primary within the provisioned roster and never replay a mutation.
#[derive(Clone)]
pub struct Deployment {
    node: Node,
    admin: RemoteActor,
    #[cfg(feature = "wasm")]
    portable: bool,
}

impl Deployment {
    /// Deploy a Wasm binary to a durable majority, keeping the actor's
    /// last checkpoint. Upgrades must accept the previous state schema.
    /// A stopped deployment stays stopped. Workers fetch code on demand.
    #[cfg(feature = "wasm")]
    pub async fn deploy(&self, binary: &[u8]) -> Result<PlacementStatus, DeliveryError> {
        if !self.portable {
            return Err(DeliveryError::Denied);
        }
        let package = super::library::Package::new(binary)?;
        self.admin
            .ask_with_timeout(Manage::Deploy(package), Duration::from_secs(15))
            .await
    }

    /// Ask the current primary for the active assignment.
    pub async fn status(&self) -> Result<PlacementStatus, DeliveryError> {
        self.admin.ask(Manage::Inspect).await
    }

    /// Wait through elections and worker changes for a matching status.
    pub async fn wait_for(
        &self,
        timeout: Duration,
        mut predicate: impl FnMut(&PlacementStatus) -> bool + Send,
    ) -> Result<PlacementStatus, DeliveryError> {
        let clock = self.node.clock();
        within(clock.as_ref(), timeout, async {
            loop {
                if let Ok(status) = self.status().await {
                    if predicate(&status) {
                        return Ok(status);
                    }
                }
                if self.node.shared().stop.is_cancelled() {
                    return Err(DeliveryError::Shutdown);
                }
                clock.timer(clock.now() + POLL / 4).await;
            }
        })
        .await
    }

    /// Wait for an active worker and a published public address.
    pub async fn wait_running(&self, timeout: Duration) -> Result<PlacementStatus, DeliveryError> {
        self.wait_for(timeout, |s| s.phase == Phase::Running).await
    }

    /// Move the actor to an eligible worker and restore its checkpoint.
    pub async fn relocate(&self, peer: PeerId) -> Result<PlacementStatus, DeliveryError> {
        self.admin.ask(Manage::Relocate(peer)).await
    }

    /// Withdraw the actor and durably suspend automatic placement.
    pub async fn stop(&self) -> Result<PlacementStatus, DeliveryError> {
        self.admin.ask(Manage::Stop).await
    }

    /// Re-enable automatic placement using the last committed checkpoint.
    pub async fn start(&self) -> Result<PlacementStatus, DeliveryError> {
        self.admin.ask(Manage::Start).await
    }
}

impl Node {
    /// Follow a placed actor across elections. Only voters in the provided
    /// contract can supply a route, even if a different trusted peer exports
    /// the same URI. An ambiguous election still fails closed.
    pub fn placed_actor(&self, placement: &Placement) -> io::Result<RemoteActor> {
        if !placement.callers.contains(&self.id()) {
            return Err(invalid("actor access not granted to this identity"));
        }
        let plan = placement.bind()?;
        Ok(RemoteActor::voters(
            self.clone(),
            &plan.contract.voters,
            placement.address(),
        ))
    }

    /// Get a management handle as an authorized administrator.
    pub fn deployment(&self, placement: &Placement) -> io::Result<Deployment> {
        if !placement.admins.contains(&self.id()) {
            return Err(invalid("management access not granted to this identity"));
        }
        let plan = placement.bind()?;
        Ok(Deployment {
            node: self.clone(),
            admin: RemoteActor::voters(self.clone(), &plan.contract.voters, &plan.admin),
            #[cfg(feature = "wasm")]
            portable: plan.contract.portable,
        })
    }

    /// Start a new placement journal. Call once on every voter.
    pub async fn create_placement(
        &self,
        placement: &Placement,
        path: impl AsRef<Path>,
    ) -> io::Result<PlacementHandle> {
        start(self, placement, path.as_ref().to_owned(), Mode::Create).await
    }

    /// Verify and recover an existing placement journal.
    pub async fn resume_placement(
        &self,
        placement: &Placement,
        path: impl AsRef<Path>,
    ) -> io::Result<PlacementHandle> {
        start(self, placement, path.as_ref().to_owned(), Mode::Resume).await
    }

    /// Replace a lost journal using a fresh path and a generation greater
    /// than all previous incarnations. The previous voter must be offline.
    pub async fn replace_placement(
        &self,
        placement: &Placement,
        path: impl AsRef<Path>,
        generation: u64,
    ) -> io::Result<PlacementHandle> {
        start(
            self,
            placement,
            path.as_ref().to_owned(),
            Mode::Replace(generation),
        )
        .await
    }
}

enum Mode {
    Create,
    Resume,
    Replace(u64),
}

enum Job {
    Manage {
        view: u64,
        command: Manage,
        reply: oneshot::Sender<Result<PlacementStatus, DeliveryError>>,
    },
    Deliver {
        epoch: u64,
        call: Call,
        reply: oneshot::Sender<super::super::export::Response>,
    },
}

struct Routes {
    public: Registration,
    admin: Registration,
    sender: mpsc::Sender<Job>,
}

impl Routes {
    fn management(&mut self, plan: &Plan, view: u64) -> Result<(), DeliveryError> {
        if self.admin.visible() || plan.contract.admins.is_empty() {
            return Ok(());
        }
        let mut gateway = Export::gateway(&plan.admin);
        gateway.peers.clone_from(&plan.contract.admins);
        let tx = self.sender.clone();
        self.admin
            .publish(gateway.forward::<Manage, _, _>(move |_, command| {
                let tx = tx.clone();
                async move {
                    let (reply, wait) = oneshot::channel();
                    tx.try_send(Job::Manage {
                        view,
                        command,
                        reply,
                    })
                    .map_err(|error| rejected(&error))?;
                    wait.await.map_err(|_| DeliveryError::Unavailable)?
                }
            })?)
    }

    fn publish(&mut self, plan: &Plan, epoch: u64) -> Result<(), DeliveryError> {
        if self.public.visible() {
            return Ok(());
        }
        let mut proxy = Export::gateway(&plan.contract.address);
        proxy.peers.clone_from(&plan.contract.callers);
        for (&(op, name), route) in &plan.contract.routes {
            let tx = self.sender.clone();
            let input = route.input;
            let output = route.output;
            proxy = proxy.proxy(op, name, move |caller, payload, _| {
                let tx = tx.clone();
                Box::pin(async move {
                    input(payload.clone())?;
                    let call = Call {
                        caller,
                        op,
                        name: name.to_owned(),
                        payload,
                    };
                    let (reply, wait) = oneshot::channel();
                    tx.try_send(Job::Deliver { epoch, call, reply })
                        .map_err(|error| rejected(&error))?;
                    let value = wait.await.map_err(|_| DeliveryError::Unavailable)??;
                    output(value.clone()).map_err(|_| DeliveryError::UnexpectedReply)?;
                    Ok(value)
                })
            })?;
        }
        self.public.publish(proxy)
    }
}

async fn start(
    node: &Node,
    placement: &Placement,
    path: PathBuf,
    mode: Mode,
) -> io::Result<PlacementHandle> {
    let plan = placement.bind()?;
    if placement
        .workers
        .iter()
        .chain(&placement.callers)
        .chain(&placement.admins)
        .any(|&id| id != node.id() && !node.trusts(id))
    {
        return Err(invalid(
            "workers, callers and administrators must be trusted peers",
        ));
    }
    let (sender, rx) = mpsc::channel(CAPACITY);
    let routes = Routes {
        public: node.reserve(placement.address()).map_err(invalid)?,
        admin: node.reserve(&plan.admin).map_err(invalid)?,
        sender,
    };
    let mut observation = node.reserve(&plan.witness).map_err(invalid)?;
    let config = ReplicaConfig::new(plan.log.clone(), placement.voters.clone(), &path)
        .local_only()
        .with_pulse(PULSE);
    let replica = match mode {
        Mode::Create => node.create_replica::<Directory>(config).await?,
        Mode::Resume => node.resume_replica::<Directory>(config).await?,
        Mode::Replace(generation) => {
            node.replace_replica::<Directory>(config, generation)
                .await?
        }
    };
    #[cfg(feature = "wasm")]
    let library = super::library::Library::open(node, &plan, &path, replica.clone()).await?;
    witness::publish(&mut observation, &plan, replica.clone()).map_err(invalid)?;
    let stop = node.service_token();
    let (complete, done) = watch::channel(());
    let handle = PlacementHandle {
        lease: Arc::new(Lease(stop.clone())),
        done,
        replica: replica.clone(),
    };
    let mut service = leader::Controller::new(
        node.clone(),
        plan,
        replica.clone(),
        routes,
        #[cfg(feature = "wasm")]
        library,
    );
    node.start_service(async move {
        if AssertUnwindSafe(service.run(rx, stop))
            .catch_unwind()
            .await
            .is_err()
        {
            tracing::error!("Acton placement controller stopped after panic");
        }
        drop(observation);
        service.withdraw().await;
        drop(service);
        replica.shutdown().await;
        drop(complete);
    })
    .map_err(io::Error::other)?;
    Ok(handle)
}

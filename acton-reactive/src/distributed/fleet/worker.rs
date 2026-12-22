//! A worker owns exactly one local incarnation of this offer. It accepts
//! no public calls, only orders checked against the placement journal.

use super::{
    super::{
        export::{Invocation, Response},
        within,
    },
    bytes,
    contract::Plan,
    invalid,
    protocol::{Answer, Call, Image, Owner, Work},
    rejected,
    witness::Check,
    Activation, DeliveryError, Export, Lease, Node, PeerId, Placement, CAPACITY, EXPIRY, MAX_STATE,
    RPC,
};
use crate::{
    prelude::{ActorHandle, ActorHandleInterface, Idle, ManagedActor},
    runtime::{
        mpsc,
        sync::{watch, CancellationToken},
    },
};
use futures_channel::oneshot;
use futures_util::{future::BoxFuture, FutureExt};
use std::{fmt::Debug, io, panic::AssertUnwindSafe, sync::Arc, time::Instant};

/// A worker's offer for one logical actor. Dropping all copies retires
/// the offer and stops its local actor, if any.
#[derive(Clone)]
pub struct WorkerHandle {
    lease: Arc<Lease>,
    active: watch::Receiver<Option<u64>>,
}

impl WorkerHandle {
    /// Locally active epoch, or `None` while idle.
    pub fn epoch(&self) -> Option<u64> {
        *self.active.borrow()
    }

    /// Withdraw this offer and wait for the local actor to stop.
    pub async fn shutdown(&self) {
        self.lease.0.cancel();
        let mut active = self.active.clone();
        while active.changed().await.is_ok() {}
    }
}

#[cfg(feature = "wasm")]
mod portable;
type Factory =
    Box<dyn Fn(Activation) -> BoxFuture<'static, Result<Instance, DeliveryError>> + Send + Sync>;

impl Node {
    /// Offer a native actor factory on this node. The runtime builds
    /// and owns a fresh root on each confirmed assignment. Configure it
    /// exactly as a local actor, restoring any previous checkpoint.
    pub fn offer<S, F>(&self, placement: &Placement, configure: F) -> io::Result<WorkerHandle>
    where
        S: Default + Debug + Send + 'static,
        F: Fn(&Activation, &mut ManagedActor<Idle, S>) -> Result<(), DeliveryError>
            + Send
            + Sync
            + 'static,
    {
        if placement.portable {
            return Err(invalid("use offer_wasm for a Wasm placement"));
        }
        let runtime = self.shared().runtime.clone();
        let configure = Arc::new(configure);
        let plan = placement.bind()?;
        let blueprint = plan.clone();
        let factory: Factory = Box::new(move |activation| {
            let mut app = runtime.clone();
            let setup = configure.clone();
            let plan = blueprint.clone();
            Box::pin(async move {
                let mut actor = app.new_actor::<S>();
                setup(&activation, &mut actor)?;
                let mut export = Export::actor(&plan.contract.address, actor.handle().clone());
                export.peers.clone_from(&plan.contract.callers);
                for route in plan.contract.routes.values() {
                    export = (route.bind)(export)?;
                }
                Ok(Instance::Native(Box::new(Native {
                    actor: actor.start().await,
                    export,
                })))
            })
        });
        start(self, plan, factory)
    }
}

struct Job {
    from: PeerId,
    work: Work,
    reply: oneshot::Sender<Result<Answer, DeliveryError>>,
}

fn start(node: &Node, plan: Arc<Plan>, factory: Factory) -> io::Result<WorkerHandle> {
    if !plan.contract.workers.contains(&node.id()) {
        return Err(invalid("worker not eligible for this placement"));
    }
    let mut offer = node.reserve(&plan.offer).map_err(invalid)?;
    let mut export = Export::gateway(&plan.offer);
    for &peer in &plan.contract.voters {
        export = export.allow(peer);
    }
    let token = export.grant.clone();
    let (tx, rx) = mpsc::channel(CAPACITY);
    let export = export
        .forward::<Work, _, _>(move |from, work| {
            let tx = tx.clone();
            async move {
                let (reply, wait) = oneshot::channel();
                tx.try_send(Job { from, work, reply })
                    .map_err(|error| rejected(&error))?;
                wait.await.map_err(|_| DeliveryError::Unavailable)?
            }
        })
        .map_err(invalid)?;
    offer.publish(export).map_err(invalid)?;
    let (progress, active) = watch::channel(None);
    let stop = node.service_token();
    let lease = Arc::new(Lease(stop.clone()));
    let mut worker = Worker {
        node: node.clone(),
        plan,
        token,
        progress,
        factory,
        latest: 0,
        current: None,
        expiry: node.clock().now() + EXPIRY,
    };
    node.start_service(async move {
        let outcome = AssertUnwindSafe(worker.run(rx, stop)).catch_unwind().await;
        drop(offer);
        worker.retire().await;
        if outcome.is_err() {
            tracing::error!("Acton worker stopped after panic");
        }
    })
    .map_err(io::Error::other)?;
    Ok(WorkerHandle { lease, active })
}

struct Native {
    actor: ActorHandle,
    export: Export,
}

impl Native {
    fn live(&self) -> bool {
        !self.actor.outbox().is_closed() && !self.actor.cancellation_token().is_cancelled()
    }

    async fn handle(&self, call: Call, plan: &Plan) -> Result<(Response, Image), DeliveryError> {
        let invocation = Invocation {
            address: self.export.address.clone(),
            grant: self.export.grant.clone(),
            op: call.op,
            name: call.name,
            payload: call.payload,
        };
        let reply = self.export.invoke(call.caller, invocation, RPC).await?;
        let image = if let Some((_, ask)) = &plan.contract.snapshot {
            let snapshot = ask(self.actor.clone(), RPC).await?;
            if bytes(&snapshot)?.len() > MAX_STATE {
                return Err(DeliveryError::TooLarge);
            }
            Image::Saved(snapshot)
        } else {
            Image::Empty
        };
        Ok((Ok(reply), image))
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // A panic in a user-supplied query must still close this root.
        self.actor.outbox().close();
    }
}

enum Instance {
    Native(Box<Native>),
    #[cfg(feature = "wasm")]
    Wasm(Box<portable::Guest>),
}

impl Instance {
    fn live(&self) -> bool {
        match self {
            Self::Native(native) => native.live(),
            #[cfg(feature = "wasm")]
            Self::Wasm(_) => true,
        }
    }

    async fn handle(
        &mut self,
        call: Call,
        plan: &Plan,
    ) -> Result<(Response, Image), DeliveryError> {
        match self {
            Self::Native(native) => native.handle(call, plan).await,
            #[cfg(feature = "wasm")]
            Self::Wasm(guest) => guest.handle(call, plan).await,
        }
    }

    async fn stop(&self) -> Result<(), DeliveryError> {
        match self {
            Self::Native(native) => native
                .actor
                .stop()
                .await
                .map_err(|_| DeliveryError::Unavailable),
            #[cfg(feature = "wasm")]
            Self::Wasm(_) => Ok(()),
        }
    }
}

struct Running {
    owner: Owner,
    last: u64,
    instance: Instance,
}

struct Worker {
    node: Node,
    plan: Arc<Plan>,
    token: String,
    progress: watch::Sender<Option<u64>>,
    factory: Factory,
    latest: u64,
    current: Option<Running>,
    expiry: Instant,
}

impl Worker {
    async fn run(&mut self, mut rx: mpsc::Receiver<Job>, stop: CancellationToken) {
        let clock = self.node.clock();
        let mut next = clock.now() + RPC;
        loop {
            let job = futures_util::select_biased! {
                () = stop.cancelled().fuse() => return,
                () = clock.timer(next).fuse() => {
                    self.verify_owner().await;
                    next = clock.now() + RPC;
                    continue;
                },
                job = rx.recv().fuse() => job,
            };
            let Some(job) = job else { return };
            if job.reply.is_canceled() {
                continue;
            }
            if self.current.as_ref().is_some_and(|r| !r.instance.live()) {
                self.retire().await;
            }
            let result = self.process(job.from, job.work).await;
            let _ = job.reply.send(result);
        }
    }

    async fn verify_owner(&mut self) {
        let Some(running) = &self.current else { return };
        let check = Check::Own {
            owner: running.owner.clone(),
        };
        if !running.instance.live()
            || self.node.clock().now() >= self.expiry
            || !check.majority(&self.node, &self.plan).await
        {
            self.retire().await;
        }
    }

    async fn process(&mut self, from: PeerId, work: Work) -> Result<Answer, DeliveryError> {
        match work {
            Work::Probe { renew } => {
                if self
                    .current
                    .as_ref()
                    .is_some_and(|r| r.owner.primary == from && Some(r.owner.epoch) == renew)
                {
                    self.expiry = self.node.clock().now() + EXPIRY;
                }
                Ok(Answer::Offer {
                    token: self.token.clone(),
                    running: self.current.as_ref().map(|r| r.owner.epoch),
                })
            }
            Work::Activate { owner, image } => {
                if owner.worker != self.node.id()
                    || owner.primary != from
                    || owner.token != self.token
                    || owner.epoch <= self.latest
                {
                    return Err(DeliveryError::StaleRoute);
                }
                Check::Activate {
                    owner: owner.clone(),
                    image: image.hash()?,
                }
                .confirm(&self.node, &self.plan)
                .await?;
                self.retire().await;
                self.latest = owner.epoch;
                let clock = self.node.clock();
                let activation = Activation {
                    address: self.plan.contract.address.clone(),
                    worker: owner.worker,
                    epoch: owner.epoch,
                    #[cfg(feature = "wasm")]
                    code: owner.code,
                    snapshot: match image {
                        Image::Saved(value) => Some(value),
                        Image::Empty => None,
                    },
                };
                let instance = within(clock.as_ref(), RPC, async {
                    AssertUnwindSafe(async { (self.factory)(activation).await })
                        .catch_unwind()
                        .await
                        .map_err(|_| DeliveryError::Unavailable)?
                })
                .await?;
                if !instance.live() {
                    return Err(DeliveryError::Unavailable);
                }
                self.current = Some(Running {
                    owner,
                    last: self.latest,
                    instance,
                });
                self.progress.send_replace(Some(self.latest));
                self.expiry = clock.now() + EXPIRY;
                Ok(Answer::Active)
            }
            Work::Deliver {
                epoch,
                serial,
                call,
            } => {
                let running = self.current.as_mut().ok_or(DeliveryError::Unavailable)?;
                if running.owner.primary != from
                    || running.owner.epoch != epoch
                    || serial <= running.last
                {
                    return Err(DeliveryError::StaleRoute);
                }
                Check::Dispatch {
                    owner: running.owner.clone(),
                    serial,
                    hash: call.hash()?,
                }
                .confirm(&self.node, &self.plan)
                .await?;
                running.last = serial;
                let clock = self.node.clock();
                self.expiry = clock.now() + EXPIRY;
                let (result, image) = within(
                    clock.as_ref(),
                    RPC,
                    running.instance.handle(call, &self.plan),
                )
                .await?;
                Ok(Answer::Finished { result, image })
            }
            Work::Retire { epoch } => {
                if self
                    .current
                    .as_ref()
                    .is_some_and(|r| r.owner.primary == from && r.owner.epoch == epoch)
                {
                    self.retire().await;
                }
                Ok(Answer::Retired)
            }
        }
    }

    async fn retire(&mut self) {
        if let Some(running) = self.current.take() {
            self.progress.send_replace(None);
            let _ = within(self.node.clock().as_ref(), RPC, running.instance.stop()).await;
        }
    }
}

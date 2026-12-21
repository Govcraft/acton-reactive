//! The primary orders one transition at a time. Every admission and
//! completion is independently voted. A failed call is never resubmitted.
#[cfg(feature = "wasm")]
use super::super::library::{self, Library, Package};
use super::super::{
    super::export::Response,
    bytes,
    contract::Plan,
    digest,
    protocol::{Answer, Call, Manage, Owner, Work},
    state::{Directory, Order},
    witness::Check,
    DeliveryError, Node, PeerId, Phase, PlacementStatus, POLL, RPC,
};
use super::{Job, Routes};
use crate::{
    durable::{Checkpoint, DurableRequest, RecordedInput, ReplicaHandle, ReplicaRole},
    runtime::{mpsc, sync::CancellationToken},
};
use futures_util::FutureExt;
use std::{collections::BTreeMap, sync::Arc, time::Instant};

type Point = Checkpoint<Directory>;

pub(super) struct Controller {
    node: Node,
    plan: Arc<Plan>,
    replica: ReplicaHandle<Directory>,
    routes: Routes,
    #[cfg(feature = "wasm")]
    library: Option<Library>,
    view: Option<u64>,
    active: Option<Owner>,
    candidates: Vec<PeerId>,
    retry: BTreeMap<PeerId, (u32, Instant)>,
}

impl Controller {
    pub fn new(
        node: Node,
        plan: Arc<Plan>,
        replica: ReplicaHandle<Directory>,
        routes: Routes,
        #[cfg(feature = "wasm")] library: Option<Library>,
    ) -> Self {
        let mut candidates = plan.contract.workers.iter().copied().collect::<Vec<_>>();
        let label = plan.contract.address.canonical();
        candidates.sort_by_cached_key(|worker| digest(format!("{label}/{worker}").as_bytes()));
        Self {
            node,
            plan,
            replica,
            routes,
            #[cfg(feature = "wasm")]
            library,
            view: None,
            active: None,
            candidates,
            retry: BTreeMap::new(),
        }
    }

    pub async fn run(&mut self, mut rx: mpsc::Receiver<Job>, stop: CancellationToken) {
        let clock = self.node.clock();
        let mut next = clock.now();
        loop {
            let job = futures_util::select_biased! {
                () = stop.cancelled().fuse() => return,
                () = clock.timer(next).fuse() => {
                    if matches!(self.replica.status().role, ReplicaRole::Stopped | ReplicaRole::Failed) {
                        return;
                    }
                    if let Err(reason) = self.refresh().await {
                        tracing::trace!(%reason, "placement waiting for a primary or host");
                        if self.point().is_err() { self.withdraw().await; }
                    }
                    next = clock.now() + POLL;
                    continue;
                },
                job = rx.recv().fuse() => job,
            };
            match job {
                Some(Job::Deliver { epoch, call, reply }) if !reply.is_canceled() => {
                    let result = self.deliver(epoch, call).await;
                    if result.is_err() && !self.point().is_ok_and(|p| p.state.pending.is_none()) {
                        self.unpublish().await;
                    }
                    let _ = reply.send(result);
                }
                Some(Job::Manage {
                    view,
                    command,
                    reply,
                }) if !reply.is_canceled() => {
                    let _ = reply.send(self.manage(view, command).await);
                }
                Some(_) => (),
                None => return,
            }
        }
    }

    fn point(&self) -> Result<Point, DeliveryError> {
        let point = self.replica.checkpoint()?;
        if point.status.role != ReplicaRole::Primary || self.view != Some(point.status.view) {
            return Err(DeliveryError::NotPrimary);
        }
        if point.status.prepared != point.status.committed {
            return Err(DeliveryError::Busy);
        }
        Ok(point)
    }

    async fn commit(&self, before: &Point, order: Order) -> Result<Point, DeliveryError> {
        let view = before.status.view;
        let tick = before
            .status
            .committed
            .checked_add(1)
            .ok_or(DeliveryError::OutOfOrder)?;
        let sequence = before
            .local_sequence
            .and_then(|n| n.checked_add(1))
            .ok_or(DeliveryError::OutOfOrder)?;
        if self.point()?.status != before.status {
            return Err(DeliveryError::Conflict);
        }
        let request =
            DurableRequest::new(sequence, order).with_input(RecordedInput { tick, seed: view });
        if !self.replica.submit(request, RPC).await? {
            return Err(DeliveryError::Conflict);
        }
        let after = self.point()?;
        if after.status.committed != tick
            || after.status.view != view
            || after.local_sequence != Some(sequence)
        {
            return Err(DeliveryError::NotPrimary);
        }
        Ok(after)
    }

    async fn worker(&self, peer: PeerId, work: Work) -> Result<Answer, DeliveryError> {
        self.node
            .actor_at(peer, &self.plan.offer)
            .ask_with_timeout(work, RPC * 2)
            .await
    }

    async fn probe(
        &self,
        peer: PeerId,
        renew: Option<u64>,
    ) -> Result<(String, Option<u64>), DeliveryError> {
        if !self.plan.contract.workers.contains(&peer) {
            return Err(DeliveryError::Denied);
        }
        let remote = self.node.actor_at(peer, &self.plan.offer);
        match remote
            .ask_with_timeout(Work::Probe { renew }, POLL * 2)
            .await?
        {
            Answer::Offer { token, running } => Ok((token, running)),
            _ => Err(DeliveryError::UnexpectedReply),
        }
    }

    async fn unpublish(&mut self) {
        let _ = self.routes.public.hide();
        if let Some(owner) = self.active.take() {
            let _ = self
                .node
                .actor_at(owner.worker, &self.plan.offer)
                .ask_with_timeout(Work::Retire { epoch: owner.epoch }, POLL * 2)
                .await;
        }
    }

    pub async fn withdraw(&mut self) {
        self.view = None;
        let _ = self.routes.admin.hide();
        self.unpublish().await;
    }

    async fn refresh(&mut self) -> Result<(), DeliveryError> {
        #[cfg(feature = "wasm")]
        if let Some(cache) = &self.library {
            if let Err(reason) = cache.repair(&self.node, &self.plan).await {
                tracing::trace!(%reason,"awaiting module repair");
            }
        }
        let status = self.replica.status();
        if status.role != ReplicaRole::Primary
            || !Check::connected(&self.node, &self.plan, status.view).await
        {
            self.withdraw().await;
            return Ok(());
        }
        if self.view != Some(status.view) {
            self.withdraw().await;
            self.view = Some(status.view);
        }
        let point = self.point()?;
        self.routes.management(&self.plan, status.view)?;
        self.reconcile(&point).await
    }

    async fn reconcile(&mut self, point: &Point) -> Result<(), DeliveryError> {
        if point.state.paused || (self.plan.contract.portable && point.state.code.is_none()) {
            self.unpublish().await;
            return Ok(());
        }
        if let Some(owner) = self.active.clone() {
            if point.state.pending.is_none()
                && point.state.owner.as_ref() == Some(&owner)
                && self.probe(owner.worker, Some(owner.epoch)).await
                    == Ok((owner.token, Some(owner.epoch)))
            {
                return self.routes.publish(&self.plan, owner.epoch);
            }
            self.delay(owner.worker);
            self.unpublish().await;
        }
        for index in 0..self.candidates.len() {
            let worker = self.candidates[index];
            if self
                .retry
                .get(&worker)
                .is_some_and(|&(_, until)| until > self.node.clock().now())
            {
                continue;
            }
            if let Ok((token, _)) = self.probe(worker, None).await {
                return self.assign(point, worker, token).await;
            }
        }
        Ok(())
    }

    fn delay(&mut self, worker: PeerId) {
        let retries = self.retry.get(&worker).map_or(1, |(n, _)| (n + 1).min(6));
        self.retry.insert(
            worker,
            (retries, self.node.clock().now() + POLL * (1 << retries)),
        );
    }

    async fn assign(
        &mut self,
        point: &Point,
        worker: PeerId,
        token: String,
    ) -> Result<(), DeliveryError> {
        let point = self
            .commit(
                point,
                Order::Assign {
                    worker,
                    token,
                    primary: self.node.id(),
                },
            )
            .await?;
        self.unpublish().await;
        let owner = point.state.owner.ok_or(DeliveryError::Protocol)?;
        let request = Work::Activate {
            owner: owner.clone(),
            image: point.state.image,
        };
        self.active = Some(owner.clone());
        let result = self.worker(worker, request).await;
        if !matches!(result, Ok(Answer::Active)) {
            self.delay(worker);
            self.unpublish().await;
            return Err(result.err().unwrap_or(DeliveryError::UnexpectedReply));
        }
        self.point()?;
        self.routes.publish(&self.plan, owner.epoch)
    }

    async fn deliver(&mut self, epoch: u64, call: Call) -> Response {
        let point = self.point()?;
        let owner = self
            .active
            .as_ref()
            .filter(|owner| owner.epoch == epoch)
            .ok_or(DeliveryError::StaleRoute)?;
        let worker = owner.worker;
        if bytes(&call)?.len() > 128 * 1024 {
            return Err(DeliveryError::TooLarge);
        }
        let admitted = self
            .commit(
                &point,
                Order::Admit {
                    epoch,
                    hash: call.hash()?,
                },
            )
            .await?;
        let serial = admitted.status.committed;
        let answer = self
            .worker(
                worker,
                Work::Deliver {
                    epoch,
                    serial,
                    call,
                },
            )
            .await?;
        let Answer::Finished { result, image } = answer else {
            return Err(DeliveryError::UnexpectedReply);
        };
        self.commit(
            &admitted,
            Order::Complete {
                epoch,
                serial,
                image,
            },
        )
        .await?;
        self.retry.remove(&worker);
        result
    }

    #[cfg(feature = "wasm")]
    async fn deploy(&mut self, point: &Point, package: Package) -> Result<(), DeliveryError> {
        if self.library.is_none() {
            return Err(DeliveryError::Denied);
        }
        // Complete validation on a blocking worker before changing the journal.
        let hash = package.compile().await?.digest();
        let staged = self.commit(point, Order::Stage(hash)).await?;
        library::distribute(
            &self.node,
            &self.plan,
            staged.status.view,
            staged.status.committed,
            package,
        )
        .await?;
        let installed = self.commit(&staged, Order::Install(hash)).await?;
        self.unpublish().await;
        self.retry.clear();
        // Deployment has committed even if a worker is still joining.
        if let Err(reason) = self.reconcile(&installed).await {
            tracing::debug!(%reason,"module installed, waiting for a worker");
        }
        Ok(())
    }

    async fn manage(
        &mut self,
        view: u64,
        command: Manage,
    ) -> Result<PlacementStatus, DeliveryError> {
        if self.view != Some(view) {
            return Err(DeliveryError::StaleRoute);
        }
        if !Check::connected(&self.node, &self.plan, view).await {
            self.withdraw().await;
            return Err(DeliveryError::NotPrimary);
        }
        let point = self.point()?;
        match command {
            Manage::Inspect => {}
            #[cfg(feature = "wasm")]
            Manage::Deploy(package) => self.deploy(&point, package).await?,
            Manage::Relocate(worker) => {
                if point.state.paused || (self.plan.contract.portable && point.state.code.is_none())
                {
                    return Err(DeliveryError::Unavailable);
                }
                if !self.plan.contract.workers.contains(&worker) {
                    return Err(DeliveryError::Denied);
                }
                // An offer may just have been published on a different socket.
                self.node
                    .actor_at(worker, &self.plan.offer)
                    .wait_available(POLL * 4)
                    .await?;
                let (token, _) = self.probe(worker, None).await?;
                self.assign(&point, worker, token).await?;
            }
            Manage::Stop => {
                self.commit(&point, Order::Pause(true)).await?;
                self.unpublish().await;
            }
            Manage::Start => {
                let point = if point.state.paused {
                    self.commit(&point, Order::Pause(false)).await?
                } else {
                    point
                };
                self.retry.clear();
                self.reconcile(&point).await?;
            }
        }
        let point = self.point()?;
        let worker = self.active.as_ref().map(|owner| owner.worker);
        let phase = if point.state.paused {
            Phase::Stopped
        } else if worker.is_some() {
            Phase::Running
        } else {
            Phase::Waiting
        };
        #[cfg(feature = "wasm")]
        let phase =
            if phase == Phase::Waiting && self.plan.contract.portable && point.state.code.is_none()
            {
                Phase::AwaitingModule
            } else {
                phase
            };
        Ok(PlacementStatus {
            module: point.state.code,
            primary: self.node.id(),
            view,
            worker,
            phase,
            epoch: point.state.epoch,
        })
    }
}

//! Local ownership and authenticated replication for a registered actor.

mod relay;

use std::{
    collections::BTreeMap, io, marker::PhantomData, panic::AssertUnwindSafe, sync::Arc,
    time::Duration,
};

use acton_consensus::ReplicaId;
use futures_channel::oneshot;
use futures_util::{future::join_all, FutureExt};
use serde_json::Value;

use super::{
    group::{Group, Replication},
    machine::{Batch, Machine},
    model::{Intent, Model},
    outbox::Delivery,
    shared::{invalid, rejected, Lease},
    store::Start,
    store::Store,
    DurableActor, DurableRequest, ReplicaConfig, ReplicaRole, ReplicaStatus,
};
use crate::{
    distributed::{within, DeliveryError, Export, Node, PeerId, Registration, RemoteActor},
    prelude::Clock,
    runtime::{
        mpsc,
        sync::{watch, CancellationToken},
    },
};

const MAX_CALLERS: usize = 32;

/// One committed local view, including the caller sequence from that
/// exact log position. May lag the primary during recovery or a partition.
pub struct Checkpoint<A> {
    /// Application state through `status.committed`.
    pub state: A,
    /// Role and position observed with the state.
    pub status: ReplicaStatus,
    /// Last committed sequence submitted as this node, zero before its
    /// first command. Absent if this node is not an authorized caller.
    pub local_sequence: Option<u64>,
}

#[derive(Clone)]
struct Progress {
    status: ReplicaStatus,
    model: Arc<Model>,
}

/// Observes a locally hosted durable actor. Dropping the last handle
/// stops that replica. Use [`Self::shutdown`] to wait for journal release.
pub struct ReplicaHandle<A: DurableActor> {
    lease: Arc<Lease>,
    status: watch::Receiver<Progress>,
    submissions: mpsc::Sender<Submission>,
    caller: Option<usize>,
    clock: Arc<dyn Clock>,
    actor: PhantomData<fn() -> A>,
}

impl<A: DurableActor> Clone for ReplicaHandle<A> {
    fn clone(&self) -> Self {
        Self {
            lease: self.lease.clone(),
            status: self.status.clone(),
            submissions: self.submissions.clone(),
            caller: self.caller,
            clock: self.clock.clone(),
            actor: PhantomData,
        }
    }
}

impl<A: DurableActor> ReplicaHandle<A> {
    /// Progress reported after the latest successful local disk write.
    pub fn status(&self) -> ReplicaStatus {
        self.status.borrow().status.clone()
    }

    /// Read this replica's last committed local state without a network
    /// round trip. A checkpoint never includes a speculative command.
    /// Use [`Self::submit`] for a fresh quorum-confirmed result.
    pub fn checkpoint(&self) -> Result<Checkpoint<A>, DeliveryError> {
        let Progress { status, model } = self.status.borrow().clone();
        Ok(Checkpoint {
            state: model.read()?,
            status,
            local_sequence: self.caller.map(|id| model.sequence(id)),
        })
    }

    /// Wait for a particular role, view or committed position.
    pub async fn wait_for(
        &self,
        timeout: Duration,
        mut predicate: impl FnMut(&ReplicaStatus) -> bool + Send,
    ) -> Result<ReplicaStatus, DeliveryError> {
        let mut status = self.status.clone();
        within(self.clock.as_ref(), timeout, async {
            status
                .wait_for(|item| predicate(&item.status))
                .await
                .map(|s| s.status.clone())
                .map_err(|_| DeliveryError::Shutdown)
        })
        .await
    }

    /// Submit through this replica when it is primary and its own peer
    /// identity is an authorized caller. All normal quorum rules apply.
    pub async fn submit(
        &self,
        request: DurableRequest<A::Command>,
        timeout: Duration,
    ) -> Result<A::Reply, DeliveryError> {
        let caller = self.caller.ok_or(DeliveryError::Denied)?;
        within(
            self.clock.as_ref(),
            timeout,
            submit::<A>(&self.submissions, caller, request),
        )
        .await
    }

    /// Stop this replica, withdraw its addresses and release its journal.
    pub async fn shutdown(&self) {
        self.lease.0.cancel();
        let mut status = self.status.clone();
        while status.changed().await.is_ok() {}
    }
}

impl Node {
    /// Create one member of a new durable actor group. Run this once per
    /// member. An initialized journal is never silently re-created.
    pub async fn create_replica<A: DurableActor>(
        &self,
        config: ReplicaConfig,
    ) -> io::Result<ReplicaHandle<A>> {
        start::<A>(self, config, Start::Create).await
    }

    /// Restore a replica from its local journal, verify replay and enter
    /// a new view before admitting work. Missing history is an error.
    pub async fn resume_replica<A: DurableActor>(
        &self,
        config: ReplicaConfig,
    ) -> io::Result<ReplicaHandle<A>> {
        start::<A>(self, config, Start::Resume).await
    }

    /// Replace a lost disk at a fresh path. The previous instance must
    /// be offline and `generation` must exceed every prior incarnation.
    /// The replacement cannot vote until a live quorum restores its state.
    pub async fn replace_replica<A: DurableActor>(
        &self,
        config: ReplicaConfig,
        generation: u64,
    ) -> io::Result<ReplicaHandle<A>> {
        if generation < 2 {
            return Err(invalid("replacement generation must exceed the original"));
        }
        start::<A>(self, config, Start::Replace(generation)).await
    }
}

struct Submission {
    intent: Intent,
    reply: oneshot::Sender<Result<Value, DeliveryError>>,
}

async fn submit<A: DurableActor>(
    tx: &mpsc::Sender<Submission>,
    caller: usize,
    request: DurableRequest<A::Command>,
) -> Result<A::Reply, DeliveryError> {
    let value = propose(tx, Intent::new(caller, &request)?).await?;
    serde_json::from_value(value).map_err(|_| DeliveryError::UnexpectedReply)
}

async fn propose(tx: &mpsc::Sender<Submission>, intent: Intent) -> Result<Value, DeliveryError> {
    let (reply, answer) = oneshot::channel();
    tx.try_send(Submission { intent, reply })
        .map_err(|error| rejected(&error))?;
    answer.await.map_err(|_| DeliveryError::Unavailable)?
}

type PeerInput = (ReplicaId, Replication);

fn peer_export<A: DurableActor>(
    node: &Node,
    group: &Arc<Group>,
    inbound: mpsc::Sender<PeerInput>,
) -> Result<Export, DeliveryError> {
    let mut export = Export::gateway(&group.endpoint);
    for &peer in &group.members {
        if peer != node.id() {
            export = export.allow(peer);
        }
    }
    let group = group.clone();
    export.forward::<Replication, _, _>(move |peer, packet| {
        let inbound = inbound.clone();
        let group = group.clone();
        async move {
            let from = group.verify::<A>(peer, &packet)?;
            // This is transport admission only. Votes travel as separate
            // messages after the protocol step and its durable write.
            inbound
                .try_send((from, packet))
                .map_err(|error| rejected(&error))
        }
    })
}

fn client_export<A: DurableActor>(
    group: &Arc<Group>,
    submissions: mpsc::Sender<Submission>,
) -> Result<Export, DeliveryError> {
    let mut export = Export::gateway(&group.address);
    for &peer in &group.clients {
        export = export.allow(peer);
    }
    #[cfg(feature = "portable")]
    if !group.routes.devices.is_empty() {
        for grant in &group.routes.devices {
            for &peer in &grant.gateways {
                export = export.allow(peer);
            }
        }
        let group = group.clone();
        let submissions = submissions.clone();
        export =
            export.forward::<super::device::Packet<A::Command>, _, _>(move |peer, packet| {
                let tx = submissions.clone();
                let group = group.clone();
                async move {
                    let caller = group.device_caller(peer, &packet)?;
                    submit::<A>(&tx, caller, packet.request).await
                }
            })?;
    }
    if !group.routes.incoming.is_empty() {
        for source in group.routes.incoming.values() {
            for &peer in &source.members {
                export = export.allow(peer);
            }
        }
        let group = group.clone();
        let submissions = submissions.clone();
        export = export.forward::<Delivery, _, _>(move |peer, packet| {
            let tx = submissions.clone();
            let group = group.clone();
            async move {
                let caller = group.delivery_caller(peer, &packet)?;
                let intent = Intent::new(caller, &packet.request)?;
                propose(&tx, intent).await.map(drop)
            }
        })?;
    }
    let group = group.clone();
    export.forward::<DurableRequest<A::Command>, _, _>(move |peer, request| {
        let group = group.clone();
        let tx = submissions.clone();
        async move {
            if request.target.is_some_and(|target| target != group.target) {
                return Err(DeliveryError::Denied);
            }
            submit::<A>(&tx, group.caller(peer)?, request).await
        }
    })
}

async fn start<A: DurableActor>(
    node: &Node,
    settings: ReplicaConfig,
    start: Start,
) -> io::Result<ReplicaHandle<A>> {
    let group = Arc::new(Group::new::<A>(&settings, node.id())?);
    if group
        .members
        .iter()
        .chain(&group.clients)
        .copied()
        .chain(group.routes.peers())
        .any(|id| id != node.id() && !node.trusts(id))
    {
        return Err(invalid("replica voters and clients must be trusted peers"));
    }
    let public = node.reserve(&group.address).map_err(invalid)?;
    let mut control = node.reserve(&group.endpoint).map_err(invalid)?;
    let (store, image) = Store::open(settings.path, start).await?;
    let (machine, mut initial) = Machine::<A>::open(group.clone(), start, image.as_deref())?;
    store
        .persist(
            initial
                .image
                .take()
                .ok_or_else(|| io::Error::other("missing startup image"))?,
        )
        .await?;
    let (inbound, peer_rx) = mpsc::channel(128);
    let (submissions, user_rx) = mpsc::channel(MAX_CALLERS);
    let (progress, status) = watch::channel(Progress {
        status: machine.status().map_err(invalid)?,
        model: machine.applied(),
    });
    control
        .publish(peer_export::<A>(node, &group, inbound).map_err(invalid)?)
        .map_err(invalid)?;
    let stop = node.service_token();
    let (publisher, relays) = relay::prepare(node, &group, &submissions)?;
    let mut worker = Worker {
        publisher,
        node: node.clone(),
        machine,
        store,
        stop: stop.clone(),
        progress: progress.clone(),
        submissions: submissions.clone(),
        public,
        waiting: Vec::new(),
        outbound: BTreeMap::new(),
    };
    let mut links = Vec::new();
    for &peer in &group.members {
        if peer == node.id() {
            continue;
        }
        let (tx, rx) = mpsc::channel(16);
        worker.outbound.insert(peer, tx);
        links.push(forward(node.actor_at(peer, &group.endpoint), rx));
    }
    worker.publish(initial).map_err(io::Error::other)?;
    let service = async move {
        let _control = control;
        futures_util::select_biased! {
            result = worker.run(peer_rx, user_rx).fuse() => result,
            _ = futures_util::future::join(join_all(links),join_all(relays.into_iter().map(relay::Relay::run))).fuse() => Err(io::Error::other("all replica links stopped")),
        }
    };
    node.start_service(async move {
        let outcome = AssertUnwindSafe(service).catch_unwind().await;
        let mut last = progress.borrow().clone();
        last.status.primary = None;
        last.status.role = match outcome {
            Ok(Ok(())) => ReplicaRole::Stopped,
            Ok(Err(error)) => {
                tracing::error!(%error, "Acton replica stopped");
                ReplicaRole::Failed
            }
            Err(_) => {
                tracing::error!("Acton replica panicked");
                ReplicaRole::Failed
            }
        };
        progress.send_replace(last);
    })
    .map_err(io::Error::other)?;
    Ok(ReplicaHandle {
        lease: Arc::new(Lease(stop)),
        status,
        submissions,
        caller: group.caller(node.id()).ok(),
        clock: node.clock(),
        actor: PhantomData,
    })
}

async fn forward(remote: RemoteActor, mut packets: mpsc::Receiver<Replication>) {
    while let Some(packet) = packets.recv().await {
        // A lagging or disconnected peer cannot hold up the quorum. The
        // engine retries replication and repairs gaps from retained state.
        if let Err(reason) = remote
            .ask_with_timeout(packet, Duration::from_secs(1))
            .await
        {
            tracing::trace!(%reason, "replication packet was not acknowledged");
        }
    }
}

struct Worker<A> {
    publisher: relay::Publisher,
    node: Node,
    machine: Machine<A>,
    store: Store,
    stop: CancellationToken,
    progress: watch::Sender<Progress>,
    submissions: mpsc::Sender<Submission>,
    public: Registration,
    waiting: Vec<Submission>,
    outbound: BTreeMap<PeerId, mpsc::Sender<Replication>>,
}

impl<A: DurableActor> Worker<A> {
    async fn run(
        mut self,
        mut peers: mpsc::Receiver<PeerInput>,
        mut clients: mpsc::Receiver<Submission>,
    ) -> io::Result<()> {
        let clock = self.node.clock();
        let interval = self.machine.group.pulse;
        let mut tick = clock.timer(clock.now() + interval).fuse();
        loop {
            if self.stop.is_cancelled() {
                return Ok(());
            }
            let mut batch = futures_util::select! {
                () = self.stop.cancelled().fuse() => return Ok(()),
                () = tick => {
                    tick = clock.timer(clock.now() + interval).fuse();
                    self.machine.pulse()
                },
                packet = peers.recv().fuse() => {
                    let Some((from, packet)) = packet else { return Ok(()) };
                    self.machine.receive(from, packet)
                },
                request = clients.recv().fuse() => {
                    let Some(request) = request else { return Ok(()) };
                    self.accept(request)
                },
            }
            .map_err(io::Error::other)?;
            if let Some(image) = batch.image.take() {
                self.store.persist(image).await?;
            }
            self.publish(batch).map_err(io::Error::other)?;
        }
    }

    fn accept(&mut self, submission: Submission) -> Result<Batch, DeliveryError> {
        self.waiting.retain(|s| !s.reply.is_canceled());
        let result = if !self.machine.primary() {
            Err(DeliveryError::NotPrimary)
        } else if self.waiting.len() >= MAX_CALLERS {
            Err(DeliveryError::Busy)
        } else {
            self.machine.cached(&submission.intent)
        };
        let outcome = match result {
            Ok(None) => match self.machine.propose(submission.intent.clone()) {
                Ok(effects) => {
                    self.waiting.push(submission);
                    return self.machine.finish(effects);
                }
                Err(error) => Err(error),
            },
            Ok(Some(value)) => Ok(value),
            Err(error) => Err(error),
        };
        let _ = submission.reply.send(outcome);
        Ok(Batch {
            image: None,
            outgoing: Vec::new(),
        })
    }

    fn publish(&mut self, batch: Batch) -> Result<(), DeliveryError> {
        // The worker never releases a message from an unpersisted step.
        if batch.image.is_some() {
            return Err(DeliveryError::Protocol);
        }
        for (peer, packet) in batch.outgoing {
            if let Some(channel) = self.outbound.get(&peer) {
                if channel.try_send(packet).is_err() {
                    tracing::trace!(%peer, "replica link is full");
                }
            }
        }
        if self.machine.primary() && !self.machine.group.local_only {
            if !self.public.visible() {
                self.public.publish(client_export::<A>(
                    &self.machine.group,
                    self.submissions.clone(),
                )?)?;
            }
        } else {
            self.public.hide()?;
        }
        self.publisher
            .update(self.machine.primary(), self.machine.queues());
        let status = self.machine.status()?;
        if self.progress.borrow().status != status {
            self.progress.send_replace(Progress {
                status,
                model: self.machine.applied(),
            });
        }
        let mut pending = Vec::new();
        for submission in self.waiting.drain(..) {
            let result = match self.machine.cached(&submission.intent) {
                Ok(Some(value)) => Ok(value),
                Ok(None) if self.machine.primary() && self.machine.pending(&submission.intent) => {
                    pending.push(submission);
                    continue;
                }
                Ok(None) => Err(DeliveryError::NotPrimary),
                Err(error) => Err(error),
            };
            let _ = submission.reply.send(result);
        }
        self.waiting = pending;
        Ok(())
    }
}

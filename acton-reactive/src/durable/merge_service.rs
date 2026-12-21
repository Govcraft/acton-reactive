//! Local durability and state-based anti-entropy over authorized peer links.

use std::{io, sync::Arc, time::Duration};

use futures_channel::oneshot;
use futures_util::{future::join_all, FutureExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    shared::{bytes, digest, endpoint, invalid, rejected, value, Lease},
    store::{Start, Store},
    LocalCommit, MergeActor, MergeConfig,
};
use crate::{
    distributed::{
        valid_name, within, AgentUri, DeliveryError, Export, Node, PeerId, RemoteActor,
        RemoteRequest,
    },
    prelude::{Clock, Request},
    runtime::{
        mpsc,
        sync::{watch, CancellationToken},
    },
};

const MAX_STATE: usize = 64 * 1024;
type Root = [u8; 32];

struct Group {
    scope: Root,
    local: PeerId,
    members: Vec<PeerId>,
    endpoint: AgentUri,
}

impl Group {
    fn new<A: MergeActor>(node: &Node, settings: &MergeConfig) -> io::Result<Self> {
        let mut members = settings.members.clone();
        members.sort_unstable();
        if !(2..=128).contains(&members.len())
            || !members.contains(&node.id())
            || members.windows(2).any(|pair| pair[0] == pair[1])
            || members
                .iter()
                .any(|&id| id != node.id() && !node.trusts(id))
        {
            return Err(invalid(
                "merge group requires 2 to 128 distinct trusted members including this node",
            ));
        }
        if !valid_name(A::SCHEMA)
            || !(Duration::from_millis(1)..=Duration::from_secs(60)).contains(&settings.interval)
        {
            return Err(invalid("invalid merge schema or synchronization interval"));
        }
        let scope = digest(
            &bytes(&(
                "acton.merge.v1",
                settings.address.canonical(),
                A::SCHEMA,
                &members,
            ))
            .map_err(invalid)?,
        );
        Ok(Self {
            scope,
            local: node.id(),
            members,
            endpoint: endpoint("merge", &settings.address, scope)?,
        })
    }

    fn others(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.members.iter().copied().filter(|&id| id != self.local)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    scope: Root,
    owner: PeerId,
    revision: u64,
    state: Value,
}

#[derive(Clone)]
struct Current<A> {
    local: LocalCommit<A>,
    root: Root,
    encoded: Arc<Value>,
}

impl<A: MergeActor> Current<A> {
    fn new(group: &Group, state: A, revision: u64) -> Result<Self, DeliveryError> {
        if !state.valid(&group.members) {
            return Err(DeliveryError::InvalidMessage);
        }
        let encoded = value(&state)?;
        let serialized = bytes(&encoded)?;
        if serialized.len() > MAX_STATE {
            return Err(DeliveryError::TooLarge);
        }
        if serde_json::from_slice::<A>(&serialized).map_err(|_| DeliveryError::InvalidMessage)?
            != state
        {
            return Err(DeliveryError::InvalidMessage);
        }
        let mut check = state.clone();
        check.merge(&state);
        if check != state {
            return Err(DeliveryError::Conflict);
        }
        Ok(Self {
            local: LocalCommit { revision, state },
            root: digest(&serialized),
            encoded: Arc::new(encoded),
        })
    }

    fn image(&self, group: &Group) -> Result<Vec<u8>, DeliveryError> {
        bytes(&Saved {
            scope: group.scope,
            owner: group.local,
            revision: self.local.revision,
            state: self.encoded.as_ref().clone(),
        })
    }

    fn restore(group: &Group, data: &[u8]) -> io::Result<Self> {
        let image: Saved = serde_json::from_slice(data)?;
        if (image.scope, image.owner) != (group.scope, group.local) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "wrong actor, member or merge schema",
            ));
        }
        Self::new(group, serde_json::from_value(image.state)?, image.revision).map_err(invalid)
    }

    fn next(&self, group: &Group, update: Update<A>) -> Result<Option<Self>, DeliveryError> {
        let current = &self.local.state;
        let mut next = current.clone();
        match update {
            Update::Local(command) => {
                next.apply(group.local, command)?;
                let mut joined = current.clone();
                joined.merge(&next);
                if joined != next {
                    return Err(DeliveryError::Conflict);
                }
            }
            Update::Peer(mut state) => {
                if !state.valid(&group.members) {
                    return Err(DeliveryError::InvalidMessage);
                }
                next.merge(&state);
                state.merge(current);
                if state != next {
                    return Err(DeliveryError::Conflict);
                }
            }
        }
        if &next == current {
            return Ok(None);
        }
        let revision = self
            .local
            .revision
            .checked_add(1)
            .ok_or(DeliveryError::TooLarge)?;
        Self::new(group, next, revision).map(Some)
    }
}

enum Update<A: MergeActor> {
    Local(A::Command),
    Peer(A),
}

struct Change<A: MergeActor> {
    update: Update<A>,
    reply: oneshot::Sender<Result<Current<A>, DeliveryError>>,
}

async fn submit<A: MergeActor>(
    tx: &mpsc::Sender<Change<A>>,
    update: Update<A>,
) -> Result<Current<A>, DeliveryError> {
    let (reply, answer) = oneshot::channel();
    tx.try_send(Change { update, reply })
        .map_err(|error| rejected(&error))?;
    answer.await.map_err(|_| DeliveryError::Unavailable)?
}

/// A local actor that can accept updates throughout a network partition.
/// Dropping the last handle stops this participant.
#[derive(Clone)]
pub struct MergeHandle<A: MergeActor> {
    lease: Arc<Lease>,
    clock: Arc<dyn Clock>,
    tx: mpsc::Sender<Change<A>>,
    status: watch::Receiver<Current<A>>,
}

impl<A: MergeActor> MergeHandle<A> {
    /// Last state durably installed on this node, including peer merges.
    pub fn current(&self) -> LocalCommit<A> {
        self.status.borrow().local.clone()
    }

    /// Persist an update locally. Other members can lag or be offline.
    /// Repeating this call issues a new operation. Network retransmissions
    /// only merge state, so they never repeat an increment.
    pub async fn update(&self, command: A::Command) -> Result<LocalCommit<A>, DeliveryError> {
        Ok(submit(&self.tx, Update::Local(command)).await?.local)
    }

    /// Observe a locally durable state that satisfies the predicate.
    pub async fn wait_for(
        &self,
        timeout: Duration,
        mut predicate: impl FnMut(&A) -> bool + Send,
    ) -> Result<LocalCommit<A>, DeliveryError> {
        let mut status = self.status.clone();
        within(self.clock.as_ref(), timeout, async {
            status
                .wait_for(|snapshot| predicate(&snapshot.local.state))
                .await
                .map(|snapshot| snapshot.local.clone())
                .map_err(|_| DeliveryError::Shutdown)
        })
        .await
    }

    /// Wait for an ongoing disk write to finish and release the journal.
    pub async fn shutdown(&self) {
        self.lease.0.cancel();
        let mut status = self.status.clone();
        while status.changed().await.is_ok() {}
    }
}

impl Node {
    /// Create a mergeable actor on a new journal. Every member may write
    /// its own state, including when no other member is reachable.
    pub async fn create_merge_actor<A: MergeActor>(
        &self,
        settings: MergeConfig,
    ) -> io::Result<MergeHandle<A>> {
        start(self, settings, Start::Create).await
    }

    /// Resume a mergeable actor from a verified local journal. A missing
    /// journal cannot silently reset a member's contribution.
    pub async fn resume_merge_actor<A: MergeActor>(
        &self,
        settings: MergeConfig,
    ) -> io::Result<MergeHandle<A>> {
        start(self, settings, Start::Resume).await
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Exchange {
    Probe { scope: Root },
    State { scope: Root, state: Value },
}

impl Request for Exchange {
    type Response = Root;
}

impl RemoteRequest for Exchange {
    const MESSAGE_TYPE: &'static str = "acton.merge.v1";
}

async fn start<A: MergeActor>(
    node: &Node,
    settings: MergeConfig,
    mode: Start,
) -> io::Result<MergeHandle<A>> {
    let group = Group::new::<A>(node, &settings)?;
    let mut registration = node.reserve(&group.endpoint).map_err(invalid)?;
    let (store, image) = Store::open(settings.path, mode).await?;
    let current = if let Some(data) = image {
        Current::restore(&group, &data)?
    } else {
        let current = Current::new(&group, A::default(), 0).map_err(invalid)?;
        store
            .persist(current.image(&group).map_err(invalid)?)
            .await?;
        current
    };
    let (tx, rx) = mpsc::channel(32);
    let (publisher, status) = watch::channel(current);
    let scope = group.scope;
    let mut public = Export::gateway(&group.endpoint);
    let mut links = Vec::new();
    for member in group.others() {
        public = public.allow(member);
        links.push(sync(
            node.actor_at(member, &group.endpoint),
            node.clock(),
            settings.interval,
            scope,
            status.clone(),
        ));
    }
    let latest = status.clone();
    let sender = tx.clone();
    let export = public
        .forward::<Exchange, _, _>(move |_, message| {
            let latest = latest.clone();
            let tx = sender.clone();
            async move {
                match message {
                    Exchange::Probe { scope: key } if scope == key => Ok(latest.borrow().root),
                    Exchange::State { scope: key, state } if scope == key => {
                        if bytes(&state)?.len() > MAX_STATE {
                            return Err(DeliveryError::TooLarge);
                        }
                        let incoming = serde_json::from_value(state)
                            .map_err(|_| DeliveryError::InvalidMessage)?;
                        Ok(submit(&tx, Update::Peer(incoming)).await?.root)
                    }
                    _ => Err(DeliveryError::Denied),
                }
            }
        })
        .map_err(invalid)?;
    registration.publish(export).map_err(invalid)?;
    let stop = node.service_token();
    let lease = Arc::new(Lease(stop.clone()));
    node.start_service(async move {
        let guard = publisher.clone();
        let job = run(group, store, rx, publisher, stop);
        futures_util::select_biased! {
            result = job.fuse() => {
                if let Err(error) = result {
                    tracing::error!(%error, "Acton merge actor stopped");
                }
            },
            _ = join_all(links).fuse() => (),
        }
        drop(registration);
        drop(guard);
    })
    .map_err(io::Error::other)?;
    Ok(MergeHandle {
        lease,
        clock: node.clock(),
        tx,
        status,
    })
}

async fn run<A: MergeActor>(
    group: Group,
    store: Store,
    mut inbox: mpsc::Receiver<Change<A>>,
    publisher: watch::Sender<Current<A>>,
    stop: CancellationToken,
) -> io::Result<()> {
    loop {
        let received = futures_util::select_biased! {
            () = stop.cancelled().fuse() => return Ok(()),
            event = inbox.recv().fuse() => event,
        };
        let Some(change) = received else {
            return Ok(());
        };
        let next = publisher.borrow().next(&group, change.update);
        let result = match next {
            Ok(Some(current)) => {
                store
                    .persist(current.image(&group).map_err(invalid)?)
                    .await?;
                publisher.send_replace(current.clone());
                Ok(current)
            }
            Ok(None) => Ok(publisher.borrow().clone()),
            Err(error) => Err(error),
        };
        let _ = change.reply.send(result);
    }
}

async fn sync<A: MergeActor>(
    remote: RemoteActor,
    clock: Arc<dyn Clock>,
    interval: Duration,
    scope: Root,
    mut changes: watch::Receiver<Current<A>>,
) {
    let mut last = None;
    loop {
        let local = changes.borrow_and_update().clone();
        if remote.peer().is_ok() {
            // Compare digests on idle links. Send the complete state after
            // a local change or when a restarted peer is behind.
            if last == Some(local.root) {
                last = remote.ask(Exchange::Probe { scope }).await.ok();
            }
            if last != Some(local.root) {
                let message = Exchange::State {
                    scope,
                    state: local.encoded.as_ref().clone(),
                };
                last = remote.ask(message).await.ok();
            }
        } else {
            last = None;
        }
        futures_util::select! {
            () = clock.timer(clock.now() + interval).fuse() => (),
            update = changes.changed().fuse() => if update.is_err() { return; },
        }
    }
}

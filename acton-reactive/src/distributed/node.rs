//! Runtime ownership, routing and authorized actor advertisements.

mod discovery;
mod lan;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    future::Future,
    io,
    net::{SocketAddr, TcpListener},
    sync::{Arc, Mutex, MutexGuard, Weak},
    time::Duration,
};

use async_io::Async;
use event_listener::Event;
use futures_util::FutureExt;

use super::{
    session::{self, Session},
    wire::{self, Offer},
    AgentUri, DeliveryError, Export, Identity, PeerId, RemoteActor, ServerName,
};
use crate::{
    prelude::{ActorRuntime, Clock, SystemClock},
    runtime::{
        sync::{watch, CancellationToken},
        task::TaskTracker,
        Handle,
    },
};

#[derive(Debug, Clone)]
pub(super) struct Seed {
    pub address: SocketAddr,
    pub name: ServerName<'static>,
}

/// Trust is fixed for a node's lifetime. Dial configured seeds or discover
/// endpoints for specific peer identities through a trusted introducer.
#[derive(Clone, Debug)]
pub struct NodeConfig {
    bind: SocketAddr,
    pub(super) identity: Identity,
    pub(super) peers: BTreeMap<PeerId, Option<Seed>>,
    follow: BTreeMap<PeerId, ServerName<'static>>,
    contacts: BTreeSet<PeerId>,
    lan: Option<lan::Lan>,
    pub(super) clock: Arc<dyn Clock>,
}

impl NodeConfig {
    /// Listen at `bind`, trusting no peers initially. Port zero requests
    /// an ephemeral port, available from [`Node::local_addr`].
    pub fn new(bind: SocketAddr, identity: Identity) -> Self {
        Self {
            bind,
            identity,
            peers: BTreeMap::new(),
            follow: BTreeMap::new(),
            contacts: BTreeSet::new(),
            lan: None,
            clock: Arc::new(SystemClock),
        }
    }

    /// Accept a connection from this peer after certificate validation.
    #[must_use]
    pub fn allow(mut self, peer: PeerId) -> Self {
        self.peers.entry(peer).or_default();
        self
    }

    /// Trust this peer and keep a connection open. Validate both the
    /// certificate's server name and its pinned fingerprint.
    #[must_use]
    pub fn seed(mut self, peer: PeerId, address: SocketAddr, name: ServerName<'static>) -> Self {
        self.peers.insert(peer, Some(Seed { address, name }));
        self
    }

    /// Use the supplied monotonic clock for transport timers and retries.
    /// Certificate validity is still checked against real wall time.
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }
}

#[derive(Default, Debug)]
pub struct Registry(Mutex<Registered>);

#[derive(Default, Debug)]
struct Registered {
    nodes: Vec<Weak<Shared>>,
    closed: bool,
}

impl Registry {
    fn add(&self, node: &Arc<Shared>) -> io::Result<()> {
        let mut registry = self.0.lock().expect("node registry lock");
        if registry.closed {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "runtime shut down",
            ));
        }
        registry.nodes.retain(|node| node.strong_count() != 0);
        registry.nodes.push(Arc::downgrade(node));
        drop(registry);
        Ok(())
    }

    pub(crate) async fn shutdown(&self) {
        let nodes = {
            let mut registry = self.0.lock().expect("node registry lock");
            registry.closed = true;
            registry
                .nodes
                .iter()
                .filter_map(Weak::upgrade)
                .collect::<Vec<_>>()
        };
        for node in &nodes {
            node.stop();
        }
        for node in nodes {
            node.wait().await;
        }
    }
}

impl ActorRuntime {
    /// Bind an authenticated Acton node to this runtime. The runtime stops
    /// and joins all its network tasks before shutting down local actors.
    pub fn start_node(&self, config: NodeConfig) -> io::Result<Node> {
        if config.peers.contains_key(&config.identity.id()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a node cannot peer with itself",
            ));
        }
        config.check_discovery()?;
        let multicast = config.lan.map(lan::Lan::bind).transpose()?;
        let listener = Async::<TcpListener>::bind(config.bind)?;
        let address = listener.get_ref().local_addr()?;
        let shared = Arc::new(Shared {
            config,
            address,
            #[cfg(feature = "fleet")]
            runtime: self.clone(),
            executor: self.0.executor.clone().unwrap_or_else(Handle::current),
            state: Mutex::default(),
            changed: Event::new(),
            catalogue: watch::Sender::new(()),
            local_calls: std::sync::atomic::AtomicUsize::new(0),
            tasks: TaskTracker::new(),
            #[cfg(any(feature = "ordered", feature = "crdt"))]
            services: TaskTracker::new(),
            stop: CancellationToken::new(),
        });
        self.0.nodes.add(&shared)?;
        shared.spawn(session::listen(shared.clone(), listener));
        if let Some(multicast) = multicast {
            multicast.start(&shared);
        }
        for (&peer, seed) in &shared.config.peers {
            if seed.is_some() || shared.config.follow.contains_key(&peer) {
                shared.spawn(session::dial(shared.clone(), peer));
            }
        }
        Ok(Node(Arc::new(Owner(shared))))
    }
}

struct Owner(Arc<Shared>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// A local peer endpoint. Dropping the last handle (including remote
/// actor handles) stops the node. [`Node::shutdown`] also waits for exit.
#[derive(Clone)]
pub struct Node(Arc<Owner>);

impl fmt::Debug for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Node")
            .field("id", &self.id())
            .field("address", &self.local_addr())
            .finish_non_exhaustive()
    }
}

impl Node {
    pub(super) fn shared(&self) -> &Arc<Shared> {
        &self.0 .0
    }

    /// This node's authenticated identity.
    pub fn id(&self) -> PeerId {
        self.shared().config.identity.id()
    }

    /// Actual listener address, including a dynamically allocated port.
    pub fn local_addr(&self) -> SocketAddr {
        self.shared().address
    }

    /// Connected peer identities in fingerprint order.
    pub fn peers(&self) -> Vec<PeerId> {
        self.shared().state().connected.keys().copied().collect()
    }

    /// Wait for an authenticated session with this peer.
    pub async fn wait_connected(
        &self,
        peer: PeerId,
        timeout: Duration,
    ) -> Result<(), DeliveryError> {
        self.wait_for_connection(peer, true, timeout).await
    }

    /// Wait for the current session to close. A provisioned seed will
    /// continue reconnecting until this node shuts down.
    pub async fn wait_disconnected(
        &self,
        peer: PeerId,
        timeout: Duration,
    ) -> Result<(), DeliveryError> {
        self.wait_for_connection(peer, false, timeout).await
    }

    async fn wait_for_connection(
        &self,
        peer: PeerId,
        connected: bool,
        timeout: Duration,
    ) -> Result<(), DeliveryError> {
        if !self.trusts(peer) {
            return Err(DeliveryError::Denied);
        }
        let shared = self.shared();
        wire::within(shared.clock(), timeout, async {
            loop {
                let changed = shared.changed.listen();
                shared.ensure_running()?;
                if shared.connected(peer) == connected {
                    return Ok(());
                }
                changed.await;
            }
        })
        .await
    }

    /// Whether the peer was provisioned for this node.
    pub fn trusts(&self, peer: PeerId) -> bool {
        self.shared().config.peers.contains_key(&peer)
    }

    fn validate(&self, export: &Export) -> Result<(), DeliveryError> {
        if !export.enabled()
            || !export
                .peers
                .iter()
                .all(|&peer| peer == self.id() || self.trusts(peer))
        {
            return Err(DeliveryError::Denied);
        }
        Ok(())
    }

    fn insert(&self, address: String, slot: Slot) -> Result<(), DeliveryError> {
        let shared = self.shared();
        let mut state = shared.state();
        shared.ensure_running()?;
        if state.exports.contains_key(&address) {
            return Err(DeliveryError::Duplicate);
        }
        if state.exports.len() == wire::MAX_EXPORTS {
            return Err(DeliveryError::Busy);
        }
        state.exports.insert(address, slot);
        drop(state);
        Ok(())
    }

    /// Publish an address and its authorized operations to selected peers.
    /// A standby reserves its address even while it is not advertising it.
    pub fn export(&self, export: Export) -> Result<(), DeliveryError> {
        self.validate(&export)?;
        self.insert(
            export.address.clone(),
            Slot {
                reserved: false,
                export: Some(Arc::new(export)),
            },
        )?;
        self.shared().catalogue_changed();
        Ok(())
    }

    /// Revoke future admission through a manual [`Self::export`]. Calls already
    /// admitted can finish. Stop a durable actor through its own handle.
    pub fn withdraw(&self, address: &AgentUri) -> bool {
        let shared = self.shared();
        let address = address.canonical();
        let retired = {
            let mut state = shared.state();
            if state.exports.get(&address).is_none_or(|slot| slot.reserved) {
                return false;
            }
            state.exports.remove(&address)
        };
        shared.catalogue_changed();
        drop(retired);
        true
    }

    /// Resolve an authorized export on every call. Ambiguous routes fail.
    /// Include a local export by granting access to this node's own ID.
    pub fn actor(&self, address: &AgentUri) -> RemoteActor {
        RemoteActor::new(self.clone(), None, address)
    }

    /// Resolve an address only on the given peer.
    pub fn actor_at(&self, peer: PeerId, address: &AgentUri) -> RemoteActor {
        RemoteActor::new(self.clone(), Some(peer), address)
    }

    /// Stop admission, disconnect all peers and wait for socket release.
    pub async fn shutdown(&self) {
        let shared = self.shared();
        shared.stop();
        shared.wait().await;
    }
}

struct Active {
    connection: Arc<Session>,
    preferred: bool,
    offers: BTreeMap<String, String>,
    listener: Option<SocketAddr>,
}

struct Slot {
    reserved: bool,
    export: Option<Arc<Export>>,
}

#[derive(Default)]
struct State {
    exports: BTreeMap<String, Slot>,
    connected: BTreeMap<PeerId, Active>,
    hints: BTreeMap<PeerId, SocketAddr>,
}

pub(super) struct Shared {
    pub config: NodeConfig,
    #[cfg(feature = "fleet")]
    pub runtime: ActorRuntime,
    address: SocketAddr,
    executor: Handle,
    state: Mutex<State>,
    pub changed: Event,
    pub catalogue: watch::Sender<()>,
    pub local_calls: std::sync::atomic::AtomicUsize,
    pub tasks: TaskTracker,
    #[cfg(any(feature = "ordered", feature = "crdt"))]
    services: TaskTracker,
    pub stop: CancellationToken,
}

pub(super) struct Resolved {
    pub peer: PeerId,
    pub session: Option<Arc<Session>>,
    pub grant: String,
}

impl Shared {
    fn catalogue_changed(&self) {
        self.catalogue.send_replace(());
        self.changed.notify(usize::MAX);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("node state lock")
    }

    async fn wait(&self) {
        self.tasks.wait().await;
        #[cfg(any(feature = "ordered", feature = "crdt"))]
        self.services.wait().await;
    }

    fn stop(&self) {
        if self.tasks.close() {
            #[cfg(any(feature = "ordered", feature = "crdt"))]
            self.services.close();
            self.stop.cancel();
            let retired = std::mem::take(&mut *self.state());
            self.changed.notify(usize::MAX);
            drop(retired);
        }
    }

    pub fn ensure_running(&self) -> Result<(), DeliveryError> {
        if self.tasks.is_closed() {
            return Err(DeliveryError::Shutdown);
        }
        Ok(())
    }

    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let stop = self.stop.clone();
        self.tasks.try_spawn_on(
            async move {
                futures_util::select_biased! {
                    () = stop.cancelled().fuse() => (),
                    () = task.fuse() => (),
                }
            },
            &self.executor,
        );
    }

    pub fn clock(&self) -> &dyn Clock {
        self.config.clock.as_ref()
    }

    pub fn connected(&self, peer: PeerId) -> bool {
        self.state().connected.contains_key(&peer)
    }

    pub fn attach(&self, peer: PeerId, connection: Arc<Session>, outbound: bool) -> bool {
        // Both ends prefer the same socket if peers dial simultaneously.
        let preferred = outbound == (self.config.identity.id() < peer);
        let previous = {
            let mut state = self.state();
            if self.tasks.is_closed()
                || state
                    .connected
                    .get(&peer)
                    .is_some_and(|old| old.preferred || !preferred)
            {
                return false;
            }
            state.connected.insert(
                peer,
                Active {
                    connection,
                    preferred,
                    offers: BTreeMap::new(),
                    listener: None,
                },
            )
        };
        if let Some(old) = previous {
            old.connection.close();
        }
        self.changed.notify(usize::MAX);
        true
    }

    pub fn detach(&self, peer: PeerId, session: &Arc<Session>) {
        let mut state = self.state();
        if state
            .connected
            .get(&peer)
            .is_some_and(|old| Arc::ptr_eq(&old.connection, session))
        {
            state.connected.remove(&peer);
            drop(state);
            self.catalogue_changed();
        }
    }

    pub fn advertise(&self, peer: PeerId) -> Vec<Offer> {
        self.state()
            .exports
            .values()
            .filter_map(|slot| slot.export.as_ref())
            .filter(|export| export.peers.contains(&peer))
            .map(|export| Offer {
                address: export.address.clone(),
                grant: export.grant.clone(),
            })
            .collect()
    }

    pub fn discover(
        &self,
        peer: PeerId,
        session: &Arc<Session>,
        offers: Vec<Offer>,
    ) -> Result<(), DeliveryError> {
        if offers.len() > wire::MAX_EXPORTS {
            return Err(DeliveryError::Protocol);
        }
        let mut routes = BTreeMap::new();
        for Offer { address, grant } in offers {
            let uri = AgentUri::parse(&address).map_err(|_| DeliveryError::Protocol)?;
            if uri.canonical() != address
                || !super::export::valid_name(&grant)
                || routes.insert(address, grant).is_some()
            {
                return Err(DeliveryError::Protocol);
            }
        }
        {
            let mut state = self.state();
            let active = state
                .connected
                .get_mut(&peer)
                .filter(|link| Arc::ptr_eq(&link.connection, session))
                .ok_or(DeliveryError::Disconnected)?;
            active.offers = routes;
            drop(state);
        }
        self.changed.notify(usize::MAX);
        Ok(())
    }

    pub fn lookup(&self, address: &str) -> Result<Arc<Export>, DeliveryError> {
        self.state()
            .exports
            .get(address)
            .and_then(|slot| slot.export.as_ref())
            .cloned()
            .ok_or(DeliveryError::StaleRoute)
    }

    pub fn resolve(
        &self,
        selected: Option<PeerId>,
        address: &str,
    ) -> Result<Resolved, DeliveryError> {
        let state = self.state();
        self.ensure_running()?;
        let id = self.config.identity.id();
        let local = state
            .exports
            .get(address)
            .and_then(|slot| slot.export.as_ref())
            .filter(|export| selected.is_none_or(|peer| peer == id) && export.peers.contains(&id))
            .map(|export| Resolved {
                peer: id,
                session: None,
                grant: export.grant.clone(),
            });
        let remote = state.connected.iter().filter_map(|(&peer, link)| {
            if selected.is_some_and(|expected| expected != peer) {
                return None;
            }
            link.offers.get(address).map(|grant| Resolved {
                peer,
                session: Some(link.connection.clone()),
                grant: grant.clone(),
            })
        });
        let mut routes = local.into_iter().chain(remote);
        let route = routes.next().ok_or(DeliveryError::NoRoute)?;
        if routes.next().is_some() {
            return Err(DeliveryError::Ambiguous);
        }
        drop(state);
        Ok(route)
    }
}

// Managed services finish any in-progress disk write before returning.
// Their tasks count separately from the unauthenticated handshake budget.
#[cfg(any(feature = "ordered", feature = "crdt"))]
impl Node {
    pub(crate) fn clock(&self) -> Arc<dyn Clock> {
        self.shared().config.clock.clone()
    }

    pub(crate) fn service_token(&self) -> CancellationToken {
        self.shared().stop.child_token()
    }

    pub(crate) fn start_service(
        &self,
        future: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), DeliveryError> {
        let node = self.shared();
        node.services
            .try_spawn_on(future, &node.executor)
            .ok_or(DeliveryError::Shutdown)?;
        Ok(())
    }

    // Reserve capacity before opening a journal. The address stays hidden
    // until its owner has persisted enough state to serve this role.
    pub(crate) fn reserve(&self, address: &AgentUri) -> Result<Registration, DeliveryError> {
        let address = address.canonical();
        self.insert(
            address.clone(),
            Slot {
                reserved: true,
                export: None,
            },
        )?;
        Ok(Registration {
            node: self.clone(),
            address,
            visible: false,
        })
    }
}

#[cfg(any(feature = "ordered", feature = "crdt"))]
pub struct Registration {
    node: Node,
    address: String,
    visible: bool,
}

#[cfg(any(feature = "ordered", feature = "crdt"))]
impl Registration {
    pub(crate) fn publish(&mut self, export: Export) -> Result<(), DeliveryError> {
        self.node.validate(&export)?;
        if self.address != export.address || self.visible {
            return Err(DeliveryError::Duplicate);
        }
        self.replace(Some(Arc::new(export)))
    }

    #[cfg(feature = "ordered")]
    pub(crate) const fn visible(&self) -> bool {
        self.visible
    }

    #[cfg(feature = "ordered")]
    pub(crate) fn hide(&mut self) -> Result<(), DeliveryError> {
        if self.visible {
            self.replace(None)?;
        }
        Ok(())
    }

    fn replace(&mut self, next: Option<Arc<Export>>) -> Result<(), DeliveryError> {
        let shared = self.node.shared();
        let retired = {
            let mut state = shared.state();
            shared.ensure_running()?;
            let Some(Slot {
                reserved: true,
                export: slot,
            }) = state.exports.get_mut(&self.address)
            else {
                return Err(DeliveryError::StaleRoute);
            };
            self.visible = next.is_some();
            let old = std::mem::replace(slot, next);
            drop(state);
            old
        };
        shared.catalogue_changed();
        drop(retired);
        Ok(())
    }
}

#[cfg(any(feature = "ordered", feature = "crdt"))]
impl Drop for Registration {
    fn drop(&mut self) {
        // Only this guard can remove a reserved slot. A stopped node
        // clears the registry and permanently closes it to new exports.
        let shared = self.node.shared();
        let retired = shared.state().exports.remove(&self.address);
        if self.visible {
            shared.catalogue_changed();
        }
        drop(retired);
    }
}

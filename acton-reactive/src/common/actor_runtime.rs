/*
 * Copyright (c) 2024. Govcraft
 *
 * Licensed under either of
 *   * Apache License, Version 2.0 (the "License");
 *     you may not use this file except in compliance with the License.
 *     You may obtain a copy of the License at http://www.apache.org/licenses/LICENSE-2.0
 *   * MIT license: http://opensource.org/licenses/MIT
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the applicable License for the specific language governing permissions and
 * limitations under that License.
 */

use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;

use acton_ern::Ern;
use futures_util::future::join_all;
use tracing::{error, trace};

use crate::actor::{
    ActorConfig, ActorRole, Idle, ManagedActor, Supervising, SupervisionStrategy, SupervisorConfig,
};
use crate::common::acton_inner::ActonInner;
use crate::common::{ActorHandle, BrokerRef};
use crate::message::FlushBroadcasts;
use crate::traits::ActorHandleInterface;

/// An IPC name was already claimed by another actor.
///
/// Returned by [`ActorRuntime::ipc_expose`] when the requested name is registered.
/// The existing registration is left in place; see that method for why the first
/// claim wins.
#[cfg(feature = "ipc")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcNameInUse {
    /// The name that was already taken.
    name: String,
    /// The actor currently registered under it.
    held_by: Ern,
}

#[cfg(feature = "ipc")]
impl IpcNameInUse {
    /// The name that was already taken.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The actor already registered under that name.
    #[must_use]
    pub const fn held_by(&self) -> &Ern {
        &self.held_by
    }
}

#[cfg(feature = "ipc")]
impl std::fmt::Display for IpcNameInUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "IPC name '{}' is already registered to actor {}; hide it first to reuse the name",
            self.name, self.held_by
        )
    }
}

#[cfg(feature = "ipc")]
impl std::error::Error for IpcNameInUse {}

/// Represents the initialized and active Acton actor system runtime.
///
/// This struct is obtained by awaiting
/// [`ActonApp::launch_async`](crate::common::ActonApp::launch_async), which starts
/// the system and resolves to the runtime handle.
/// It holds the internal state of the running system, including a reference to the
/// central message broker and a registry of top-level actors.
///
/// `ActorRuntime` provides the primary methods for interacting with the system as a whole,
/// such as creating new top-level actors (`new_actor`, `spawn_actor`, etc.) and initiating
/// a graceful shutdown of all actors (`shutdown_all`).
///
/// It is cloneable, allowing different parts of an application to hold references
/// to the runtime environment.
#[derive(Debug, Clone, Default)]
pub struct ActorRuntime(pub(crate) std::sync::Arc<ActonInner>);

/// The configuration of a top-level actor with this name.
fn root_config(name: String) -> ActorConfig {
    let id = Ern::with_root(name).expect("Failed to create root Ern for new actor");
    ActorConfig::new(id, None)
}

impl ActorRuntime {
    /// Creates a new top-level actor builder (`ManagedActor<Idle, State>`) with a specified root name.
    ///
    /// This method initializes a [`ManagedActor`] in the [`Idle`] state, configured with a
    /// root [`Ern`] derived from the provided `name` and linked to the system's broker.
    /// The actor is registered as a top-level actor within the runtime.
    ///
    /// The returned actor is ready for further configuration (e.g., adding message handlers
    /// via `act_on`) before being started by calling `.start()` on it.
    ///
    /// # Type Parameters
    ///
    /// * `State`: The user-defined state type for the actor. Must implement `Default`, `Send`, `Debug`, and be `'static`.
    ///
    /// # Arguments
    ///
    /// * `name`: A string that will form the root name of the actor's [`Ern`].
    ///
    /// # Returns
    ///
    /// A [`ManagedActor<Idle, State>`] instance, ready for configuration and starting.
    ///
    /// # Panics
    ///
    /// Panics if creating the root `Ern` from the provided `name` fails or if creating the internal `ActorConfig` fails.
    pub fn new_actor_with_name<State>(&mut self, name: String) -> ManagedActor<Idle, State>
    where
        State: Default + Send + Debug + 'static,
    {
        self.new_root(root_config(name))
    }

    /// Creates a new top-level actor builder (`ManagedActor<Idle, State>`) with a default name ("actor").
    ///
    /// Similar to [`ActorRuntime::new_actor_with_name`], but uses a default root name "actor"
    /// for the actor's [`Ern`]. The actor is registered as a top-level actor within the runtime.
    ///
    /// The returned actor is ready for further configuration before being started via `.start()`.
    ///
    /// # Type Parameters
    ///
    /// * `State`: The user-defined state type for the actor. Must implement `Default`, `Send`, `Debug`, and be `'static`.
    ///
    /// # Returns
    ///
    /// A [`ManagedActor<Idle, State>`] instance, ready for configuration and starting.
    ///
    /// # Panics
    ///
    /// Panics if creating the internal `ActorConfig` fails.
    pub fn new_actor<State>(&mut self) -> ManagedActor<Idle, State>
    where
        State: Default + Send + Debug + 'static,
    {
        // Use a default name if none is provided.
        self.new_actor_with_name("actor".to_string()) // Reuse the named version
    }

    /// Returns the number of top-level actors currently registered in the runtime.
    ///
    /// Counts builders and running roots across all runtime clones. A root
    /// leaves when its builder is dropped, it is stopped before startup,
    /// or its task exits. Keeping a completed actor's handle does not keep
    /// it registered. Each live incarnation is counted separately.
    #[inline]
    #[must_use]
    pub fn actor_count(&self) -> usize {
        self.0.roots.len()
    }

    /// Creates a new top-level actor builder (`ManagedActor<Idle, State>`) using a provided configuration.
    ///
    /// This method initializes a [`ManagedActor`] in the [`Idle`] state using the specified
    /// [`ActorConfig`]. It ensures the actor is configured with the system's broker if not
    /// already set in the config. The actor is registered as a top-level actor within the runtime.
    ///
    /// The returned actor is ready for further configuration before being started via `.start()`.
    ///
    /// # Type Parameters
    ///
    /// * `State`: The user-defined state type for the actor. Must implement `Default`, `Send`, `Debug`, and be `'static`.
    ///
    /// # Arguments
    ///
    /// * `config`: The [`ActorConfig`] to use for the new actor. The broker field will be
    ///   overridden with the system broker if it's `None`.
    ///
    /// # Returns
    ///
    /// A [`ManagedActor<Idle, State>`] instance, ready for configuration and starting.
    pub fn new_actor_with_config<State>(&mut self, config: ActorConfig) -> ManagedActor<Idle, State>
    where
        State: Default + Send + Debug + 'static,
    {
        self.new_root(config)
    }

    /// Creates a builder for a top-level actor that restarts its children by
    /// this strategy.
    ///
    /// Starting it returns a [`SupervisorHandle`], whose
    /// [`supervise_with`](SupervisorHandle::supervise_with) starts children and
    /// remembers how to build them again. Its own handlers use
    /// [`supervise_deferred`](ManagedActor::supervise_deferred).
    ///
    /// ```
    /// use acton_reactive::prelude::*;
    ///
    /// #[acton_actor]
    /// struct Pool;
    /// #[acton_actor]
    /// struct Worker;
    ///
    /// # #[acton_main]
    /// # async fn main() -> anyhow::Result<()> {
    /// let mut app = ActonApp::launch_async().await;
    /// let pool = app
    ///     .new_supervisor::<Pool>(SupervisionStrategy::OneForOne)
    ///     .start()
    ///     .await;
    ///
    /// let config = ActorConfig::for_supervised_child("worker", pool.clone(), None)?;
    /// let mut worker = pool
    ///     .supervise_with(&app, config, |_: &mut ManagedActor<Idle, Worker>| {})
    ///     .await?;
    /// worker.wait_running().await?;
    /// # app.shutdown_all().await
    /// # }
    /// ```
    ///
    /// For an inbox size of its own, or another answer to a child that keeps
    /// failing, see
    /// [`new_supervisor_with_config`](Self::new_supervisor_with_config).
    ///
    /// [`SupervisorHandle`]: crate::actor::SupervisorHandle
    /// [`SupervisorHandle::supervise_with`]: crate::actor::SupervisorHandle::supervise_with
    pub fn new_supervisor<State>(
        &mut self,
        strategy: SupervisionStrategy,
    ) -> ManagedActor<Idle, State, Supervising>
    where
        State: Default + Send + Debug + 'static,
    {
        self.new_supervisor_with_name("supervisor".to_string(), strategy)
    }

    /// Creates a builder for a top-level supervisor with a root name.
    ///
    /// Otherwise the same as [`new_supervisor`](Self::new_supervisor).
    ///
    /// # Panics
    ///
    /// Panics if `name` cannot be the root of an [`Ern`].
    /// [`ActorConfig::new_with_name`] reports that as an error instead.
    pub fn new_supervisor_with_name<State>(
        &mut self,
        name: String,
        strategy: SupervisionStrategy,
    ) -> ManagedActor<Idle, State, Supervising>
    where
        State: Default + Send + Debug + 'static,
    {
        self.new_root(root_config(name).with_supervision_strategy(strategy))
    }

    /// Creates a builder for a top-level supervisor from a configuration.
    ///
    /// ```
    /// # use acton_reactive::prelude::*;
    /// # #[acton_actor]
    /// # struct Pool;
    /// # fn pool(app: &mut ActorRuntime) -> anyhow::Result<()> {
    /// let config = ActorConfig::new_with_name("pool")?
    ///     .with_supervision_strategy(SupervisionStrategy::OneForAll)
    ///     .with_escalation(Escalation::StopSupervisor);
    /// let pool = app.new_supervisor_with_config::<Pool>(config);
    /// # Ok(())
    /// # }
    /// ```
    pub fn new_supervisor_with_config<State>(
        &mut self,
        config: SupervisorConfig,
    ) -> ManagedActor<Idle, State, Supervising>
    where
        State: Default + Send + Debug + 'static,
    {
        self.new_root(config)
    }

    /// A top-level actor on the system broker unless its configuration names
    /// another.
    fn new_root<State, R: ActorRole>(
        &mut self,
        mut config: ActorConfig<R>,
    ) -> ManagedActor<Idle, State, R>
    where
        State: Default + Send + Debug + 'static,
    {
        // Ensure the actor uses the system broker if none is specified.
        if config.broker.is_none() {
            config.broker = Some(self.0.broker.clone());
        }
        let new_actor = ManagedActor::new(self, &config);
        trace!(
            "Created new actor builder with config, id: {}",
            new_actor.id()
        );
        self.register_root(new_actor)
    }

    /// Returns a clone of the handle ([`BrokerRef`]) to the system's central message broker.
    #[inline]
    #[must_use]
    pub fn broker(&self) -> BrokerRef {
        self.0.broker.clone()
    }

    /// Returns a clone of the Arc-wrapped IPC type registry.
    ///
    /// The registry is used to register message types for cross-process
    /// serialization and deserialization. Message types must be registered
    /// before they can be received via IPC.
    ///
    /// Only available when the `ipc` feature is enabled.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use acton_reactive::prelude::*;
    /// use serde::{Serialize, Deserialize};
    ///
    /// #[derive(Clone, Debug, Serialize, Deserialize)]
    /// struct PriceUpdate {
    ///     symbol: String,
    ///     price: f64,
    /// }
    ///
    /// let mut runtime = ActonApp::launch_async().await;
    ///
    /// // Register the message type with a stable name
    /// runtime.ipc_registry().register::<PriceUpdate>("PriceUpdate");
    /// ```
    #[cfg(feature = "ipc")]
    #[inline]
    #[must_use]
    pub fn ipc_registry(&self) -> std::sync::Arc<crate::common::ipc::IpcTypeRegistry> {
        self.0.ipc_type_registry.clone()
    }

    /// Exposes an actor for IPC access with a logical name.
    ///
    /// External processes reference actors by logical names (e.g., `price_service`)
    /// rather than full ERNs. This method registers the mapping between a
    /// human-readable name and the actor's handle.
    ///
    /// Only available when the `ipc` feature is enabled.
    ///
    /// # Arguments
    ///
    /// * `name`: The logical name to expose the actor as. External IPC clients
    ///   will use this name to target the actor.
    /// * `handle`: The [`ActorHandle`] of the actor to expose.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let mut runtime = ActonApp::launch_async().await;
    /// let actor = runtime.new_actor_with_name::<PriceServiceState>("price_service".to_string());
    /// let handle = actor.start().await;
    ///
    /// // Expose the actor for IPC access
    /// runtime.ipc_expose("price_service", handle.clone())?;
    /// ```
    ///
    /// # A name can only be claimed once
    ///
    /// If `name` is already registered, the existing registration is **kept** and
    /// this returns [`IpcNameInUse`]. Replacing it would silently redirect traffic
    /// away from an actor that is already serving, and that actor would never learn
    /// it had been displaced — sends addressed to it would simply start arriving
    /// somewhere else. Refusing confines the problem to the actor that has not begun
    /// serving yet, which is also the one whose caller is in a position to act on it.
    ///
    /// Release a name with [`ipc_hide`](Self::ipc_hide) before reusing it.
    ///
    /// This is deliberately the opposite of `ipc_rebind`, which *does* overwrite.
    /// The two are not inconsistent: this method is a caller **claiming** a name,
    /// where a second claim on a live name is a conflict, whereas `ipc_rebind` is
    /// the supervision engine **repointing a name it already owns** at a restarted
    /// incarnation, where overwriting is the entire purpose.
    ///
    /// # Errors
    ///
    /// Returns [`IpcNameInUse`] if `name` is already registered to an actor.
    #[cfg(feature = "ipc")]
    pub fn ipc_expose(&self, name: &str, handle: ActorHandle) -> Result<(), IpcNameInUse> {
        match self.0.ipc_actor_registry.entry(name.to_owned()) {
            dashmap::mapref::entry::Entry::Occupied(existing) => {
                return Err(IpcNameInUse {
                    name: name.to_string(),
                    held_by: existing.get().id(),
                })
            }
            dashmap::mapref::entry::Entry::Vacant(slot) => {
                trace!("Exposing actor {} for IPC as '{}'", handle.id(), name);
                // A builder can complete between spawning and automatically
                // publishing its IPC alias. Never republish a departed root.
                if handle
                    .root()
                    .is_none_or(|root| root.track(&self.0.ipc_actor_registry, name))
                {
                    slot.insert(handle);
                }
            }
        }
        Ok(())
    }

    /// Points every IPC name registered for `child` at its current incarnation.
    ///
    /// [`ipc_expose`](Self::ipc_expose) stores a cloned handle *by value*, and
    /// a restart keeps the child's [`Ern`] while replacing its mailbox. Nothing
    /// updated the stored handle, so a restarted actor was unreachable over IPC
    /// from its first restart onward — silently, because a send into a mailbox
    /// with no reader reports nothing.
    ///
    /// # Matched by identifier, never by staleness
    ///
    /// [`ActorHandle`] compares by `Ern` alone, so a stale handle and the
    /// replacement that supersedes it are **equal**. Any check written as "is
    /// this handle out of date" is therefore a no-op that reads as though it
    /// works. Asking instead "does this entry name this child" — `handle.id()
    /// == child` — is the same comparison used for the one purpose it is valid
    /// for, and the trap disappears rather than being documented.
    ///
    /// That formulation also settles the multi-name case for free: one actor
    /// may be exposed under several names, so every match is replaced and there
    /// is no first to stop at.
    ///
    /// Collect-then-insert rather than `alter_all`, so no shard guard is held
    /// across the mutation: the IPC listener reads this map concurrently.
    ///
    /// Returns how many names were repointed, which is what the caller logs.
    #[cfg(feature = "ipc")]
    pub(crate) fn ipc_rebind(&self, child: &Ern, fresh: &ActorHandle) -> usize {
        let names: Vec<String> = self
            .0
            .ipc_actor_registry
            .iter()
            .filter(|entry| entry.value().id() == *child)
            .map(|entry| entry.key().clone())
            .collect();

        for name in &names {
            self.0
                .ipc_actor_registry
                .insert(name.clone(), fresh.clone());
        }

        if !names.is_empty() {
            trace!("Repointed IPC name(s) {:?} at the new {}", names, child);
        }
        names.len()
    }

    /// Removes every IPC name registered for a child that is not coming back.
    ///
    /// Callers otherwise send into a mailbox nobody reads and are told nothing;
    /// with the names gone they are told there is no such actor, which is true.
    ///
    /// Matched the same way as [`ipc_rebind`](Self::ipc_rebind), and for the
    /// same reason: by identifier, every match, no first to stop at.
    ///
    /// Returns how many names were removed.
    #[cfg(feature = "ipc")]
    pub(crate) fn ipc_forget(&self, child: &Ern) -> usize {
        let names: Vec<String> = self
            .0
            .ipc_actor_registry
            .iter()
            .filter(|entry| entry.value().id() == *child)
            .map(|entry| entry.key().clone())
            .collect();

        for name in &names {
            self.0.ipc_actor_registry.remove(name);
        }

        if !names.is_empty() {
            trace!("Removed IPC name(s) {:?} for departed {}", names, child);
        }
        names.len()
    }

    /// Removes an actor from IPC exposure.
    ///
    /// After calling this method, external processes will no longer be able
    /// to send messages to the actor using the specified name.
    ///
    /// Only available when the `ipc` feature is enabled.
    ///
    /// # Arguments
    ///
    /// * `name`: The logical name to remove from IPC exposure.
    ///
    /// # Returns
    ///
    /// The removed [`ActorHandle`] if the name was registered, or `None` if
    /// no actor was registered with that name.
    #[cfg(feature = "ipc")]
    pub fn ipc_hide(&self, name: &str) -> Option<ActorHandle> {
        trace!("Hiding actor '{}' from IPC", name);
        self.0
            .ipc_actor_registry
            .remove_if(name, |_, handle| {
                if let Some(root) = handle.root() {
                    root.untrack(&self.0.ipc_actor_registry, name);
                }
                true
            })
            .map(|(_, handle)| handle)
    }

    /// Looks up an actor handle by its IPC logical name.
    ///
    /// This is used internally by the IPC listener to route messages to
    /// the correct actor.
    ///
    /// Only available when the `ipc` feature is enabled.
    ///
    /// # Arguments
    ///
    /// * `name`: The logical name to look up.
    ///
    /// # Returns
    ///
    /// A clone of the [`ActorHandle`] if found, or `None` if no actor
    /// is registered with that name.
    #[cfg(feature = "ipc")]
    #[must_use]
    pub fn ipc_lookup(&self, name: &str) -> Option<ActorHandle> {
        self.0.ipc_actor_registry.get(name).map(|r| r.clone())
    }

    /// Returns the number of actors currently exposed for IPC.
    ///
    /// Only available when the `ipc` feature is enabled.
    #[cfg(feature = "ipc")]
    #[inline]
    #[must_use]
    pub fn ipc_actor_count(&self) -> usize {
        self.0.ipc_actor_registry.len()
    }

    /// Starts the IPC listener with the default configuration.
    ///
    /// This method loads IPC configuration from XDG-compliant locations and
    /// starts a Unix Domain Socket listener that accepts connections from
    /// external processes and routes messages to registered actors.
    ///
    /// The listener runs in a background task and will be automatically stopped
    /// when the runtime's cancellation token is triggered (e.g., during shutdown).
    ///
    /// Only available when the `ipc` feature is enabled.
    ///
    /// # Returns
    ///
    /// An [`IpcListenerHandle`](crate::common::ipc::IpcListenerHandle) for
    /// managing the listener lifecycle and accessing statistics.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The socket directory cannot be created
    /// - Another listener is already running at the socket path
    /// - The socket cannot be bound
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let mut runtime = ActonApp::launch_async().await;
    ///
    /// // Register message types and expose actors first
    /// runtime.ipc_registry().register::<MyMessage>("MyMessage");
    /// runtime.ipc_expose("my_actor", actor_handle);
    ///
    /// // Start the IPC listener
    /// let listener = runtime.start_ipc_listener().await?;
    ///
    /// // Check listener statistics
    /// println!("Active connections: {}", listener.stats.connections_active());
    /// ```
    #[cfg(feature = "ipc")]
    pub async fn start_ipc_listener(
        &self,
    ) -> Result<crate::common::ipc::IpcListenerHandle, crate::common::ipc::IpcError> {
        let config = crate::common::ipc::IpcConfig::load();
        self.start_ipc_listener_with_config(config).await
    }

    /// Starts the IPC listener with a custom configuration.
    ///
    /// This method allows you to provide a custom IPC configuration instead
    /// of loading from the default XDG locations.
    ///
    /// Only available when the `ipc` feature is enabled.
    ///
    /// # Arguments
    ///
    /// * `config` - Custom IPC configuration.
    ///
    /// # Returns
    ///
    /// An [`IpcListenerHandle`](crate::common::ipc::IpcListenerHandle) for
    /// managing the listener lifecycle.
    ///
    /// # Errors
    ///
    /// Same as [`start_ipc_listener`](Self::start_ipc_listener).
    #[cfg(feature = "ipc")]
    pub async fn start_ipc_listener_with_config(
        &self,
        config: crate::common::ipc::IpcConfig,
    ) -> Result<crate::common::ipc::IpcListenerHandle, crate::common::ipc::IpcError> {
        trace!("Starting IPC listener with config: {:?}", config);
        let handle = crate::common::ipc::start_listener(
            config,
            self.0.ipc_type_registry.clone(),
            self.0.ipc_actor_registry.clone(),
            self.0.cancellation_token.clone(),
        )
        .await?;

        // Store the subscription manager reference so the broker can forward broadcasts to IPC clients
        {
            let mut guard = self.0.ipc_subscription_manager.write();
            *guard = Some(handle.subscription_manager().clone());
        }

        Ok(handle)
    }

    /// Starts IPC with application-defined admission and operation authorization.
    ///
    /// Existing listener methods remain unrestricted. The policy is shared by
    /// admitted connections and broker delivery.
    /// # Errors
    /// Returns an error if the socket cannot be created or is already in use.
    #[cfg(feature = "ipc")]
    pub async fn start_ipc_listener_with_policy(
        &self,
        config: crate::common::ipc::IpcConfig,
        policy: std::sync::Arc<dyn crate::common::ipc::IpcSecurityPolicy>,
    ) -> Result<crate::common::ipc::IpcListenerHandle, crate::common::ipc::IpcError> {
        let handle = crate::common::ipc::start_listener_with_policy(
            config,
            self.0.ipc_type_registry.clone(),
            self.0.ipc_actor_registry.clone(),
            self.0.cancellation_token.clone(),
            policy,
        )
        .await?;
        *self.0.ipc_subscription_manager.write() = Some(handle.subscription_manager().clone());
        Ok(handle)
    }

    /// Creates, configures, and starts a top-level actor using a provided configuration and setup function.
    ///
    /// This method combines actor creation (using `config`), custom asynchronous setup (`setup_fn`),
    /// and starting the actor. The `setup_fn` receives the actor in the `Idle` state, performs
    /// necessary configurations (like adding message handlers), and must call `.start()` to
    /// transition the actor to the `Started` state, returning its `ActorHandle`.
    ///
    /// The actor is registered as a top-level actor within the runtime.
    ///
    /// # Type Parameters
    ///
    /// * `State`: The state type of the actor. Must implement `Default`, `Send`, `Debug`, and be `'static`.
    ///
    /// # Arguments
    ///
    /// * `config`: The [`ActorConfig`] to use for creating the actor. The broker field will be
    ///   overridden with the system broker if it's `None`.
    /// * `setup_fn`: An asynchronous closure that takes the `ManagedActor<Idle, State>`, configures it,
    ///   calls `.start()`, and returns the resulting `ActorHandle`. The closure must be `Send + 'static`.
    ///
    /// # Returns
    ///
    /// A `Result` containing the `ActorHandle` of the successfully spawned actor, or an error if
    /// actor creation or the `setup_fn` fails.
    pub async fn spawn_actor_with_setup_fn<State>(
        &mut self,
        mut config: ActorConfig,
        setup_fn: impl FnOnce(
            ManagedActor<Idle, State>,
        ) -> Pin<Box<dyn Future<Output = ActorHandle> + Send + 'static>>,
    ) -> anyhow::Result<ActorHandle>
    where
        State: Default + Send + Debug + 'static,
    {
        if config.broker.is_none() {
            config.broker = Some(self.0.broker.clone());
        }

        let new_actor = ManagedActor::new(self, &config);
        // Register before user setup. Setup may start and stop the actor
        // before returning its handle, or be cancelled partway through.
        let handle = setup_fn(self.register_root(new_actor)).await;
        Ok(handle)
    }

    /// Initiates a graceful shutdown of the entire Acton system.
    ///
    /// This method attempts to stop all registered top-level actors (and consequently their
    /// descendant children through the `stop` propagation mechanism) by sending them a
    /// [`SystemSignal::Terminate`](crate::message::SystemSignal::Terminate). It waits for
    /// all top-level actor tasks to complete.
    /// Finally, it stops the central message broker actor.
    ///
    /// # What is and is not delivered
    ///
    /// The `Terminate` signal is an ordinary message and joins each actor's FIFO
    /// inbox like any other. An actor handles everything queued ahead of the
    /// signal as normal, and on reaching it closes its inbox and then drains
    /// whatever is queued behind it, as `SystemSignal::Terminate` describes.
    ///
    /// So within a single actor, a chain does reach its end: a handler running
    /// before the signal is dequeued still has an open inbox, so a message it
    /// sends to its own actor lands and is drained. What is dropped is a send
    /// issued *during* the drain, once the inbox is closed - which is exactly
    /// what bounds the drain and stops it running forever.
    ///
    /// Between actors there is no such guarantee in general, because each one
    /// closes its inbox on its own schedule and they are all signalled at once.
    /// A message arriving at an actor that has already begun draining is lost.
    ///
    /// # Broadcasts are flushed first
    ///
    /// Broadcasting is the one cross-actor case this method handles for you.
    /// [`broadcast`](crate::traits::Broadcaster::broadcast) completes when the
    /// broker has the message, not when subscribers do, so broadcasting and then
    /// shutting down would otherwise be a race. Before signalling anything, this
    /// method asks the broker to
    /// [`FlushBroadcasts`](crate::message::FlushBroadcasts); the reply cannot
    /// arrive until every earlier broadcast is sitting in every subscriber's
    /// inbox, so `Terminate` queues behind that work rather than ahead of it.
    ///
    /// The broker is flushed here, not stopped - it is stopped last, so that it
    /// stays available to route whatever actors still emit as they wind down.
    ///
    /// # What still needs a barrier
    ///
    /// Work that has not been *started* by the time this is called cannot be
    /// waited for, since there is nothing yet to flush. In particular a
    /// `before_stop` hook that broadcasts to peers which are also stopping runs
    /// after shutdown has begun, so its audience may already be draining.
    ///
    /// For those cases, establish that the work finished before calling this
    /// method: [`ask`](crate::traits::ActorHandleInterface::ask) the actor at the
    /// end of the chain, which resolves only once it has answered. Stopping one
    /// actor with [`ActorHandle::stop`](crate::common::ActorHandle::stop) while
    /// its audience is still running is the way to have a `before_stop` broadcast
    /// observed.
    ///
    /// # Returns
    ///
    /// An `anyhow::Result<()>` indicating whether the shutdown process completed successfully.
    /// Errors during the stopping of individual actors or the broker will be propagated.
    pub async fn shutdown_all(&mut self) -> anyhow::Result<()> {
        use crate::runtime::time::timeout;
        use std::time::Duration;

        // Stop remote admission before flushing messages and stopping actors.
        #[cfg(feature = "distributed")]
        self.0.nodes.shutdown().await;

        // Phase 0: Drain the broker before anything is told to stop.
        //
        // `broadcast` completes when the broker has the message, not when subscribers
        // do, so a broadcast issued just before this call would otherwise race the
        // `Terminate` signals below and be dropped by subscribers that closed first.
        // Asking the broker to flush closes that gap: the broker's FIFO inbox means the
        // reply cannot arrive until every earlier broadcast has been handed to every
        // subscriber, so `Terminate` now queues *behind* that work rather than ahead of
        // it, and each actor drains its backlog before stopping.
        //
        // This flushes the broker; it does not stop it. The broker stays live to route
        // whatever the winding-down actors still emit, which is why it is stopped last.
        //
        // A failure here is not fatal to shutdown: it means the broker is already gone
        // or unreachable, in which case there is nothing left to flush.
        trace!("Flushing the broker before signalling any actor.");
        if let Err(e) = self.0.broker.ask(FlushBroadcasts).await {
            trace!("Broker flush did not complete ({e}); continuing with shutdown.");
        }

        // Phase 1: Concurrently signal all root actors to terminate gracefully.
        trace!("Sending Terminate signal to all root actors.");
        let stop_futures: Vec<_> = self
            .0
            .roots
            .iter()
            .map(|item| {
                let handle = item.value().clone();
                async move {
                    if let Err(e) = handle.stop().await {
                        error!("Error stopping actor {}: {:?}", handle.id(), e);
                    }
                }
            })
            .collect();

        let timeout_ms: u64 = self
            .0
            .config
            .system_shutdown_timeout()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);

        trace!("Waiting for all actors to finish gracefully...");
        if timeout(Duration::from_millis(timeout_ms), join_all(stop_futures))
            .await
            .is_err()
        {
            error!("System-wide shutdown timeout expired after {} ms. Forcefully cancelling remaining tasks.", timeout_ms);
            self.0.cancellation_token.cancel(); // Forceful cancellation
        } else {
            trace!("All actors completed gracefully.");
        }

        trace!("Stopping the system broker...");
        // Stop the broker actor, using same system shutdown timeout.
        if let Ok(res) = timeout(Duration::from_millis(timeout_ms), self.0.broker.stop()).await {
            res?;
        } else {
            error!(
                "Timeout waiting for broker to shut down after {} ms",
                timeout_ms
            );
            return Err(anyhow::anyhow!(
                "Timeout while waiting for system broker to shut down after {timeout_ms} ms"
            ));
        }
        trace!("System shutdown complete.");
        Ok(())
    }

    /// Creates, configures, and starts a top-level actor using a default configuration and a setup function.
    ///
    /// This is a convenience method similar to [`ActorRuntime::spawn_actor_with_setup_fn`], but it
    /// automatically creates a default `ActorConfig` (with a default name and the system broker).
    /// The provided `setup_fn` configures and starts the actor.
    ///
    /// The actor is registered as a top-level actor within the runtime.
    ///
    /// # Type Parameters
    ///
    /// * `State`: The state type of the actor. Must implement `Default`, `Send`, `Debug`, and be `'static`.
    ///
    /// # Arguments
    ///
    /// * `setup_fn`: An asynchronous closure that takes the `ManagedActor<Idle, State>`, configures it,
    ///   calls `.start()`, and returns the resulting `ActorHandle`. The closure must be `Send + 'static`.
    ///
    /// # Returns
    ///
    /// A `Result` containing the `ActorHandle` of the successfully spawned actor, or an error if
    /// actor creation or the `setup_fn` fails.
    ///
    /// # Errors
    ///
    /// Returns an error if the default `ActorConfig` cannot be created.
    pub async fn spawn_actor<State>(
        &mut self,
        setup_fn: impl FnOnce(
            ManagedActor<Idle, State>,
        ) -> Pin<Box<dyn Future<Output = ActorHandle> + Send + 'static>>,
    ) -> anyhow::Result<ActorHandle>
    where
        State: Default + Send + Debug + 'static,
    {
        // Create a default config, ensuring the system broker is included.
        let config = ActorConfig::new(Ern::default(), Some(self.broker()));
        // Reuse the more general spawn function.
        self.spawn_actor_with_setup_fn(config, setup_fn).await
    }
}

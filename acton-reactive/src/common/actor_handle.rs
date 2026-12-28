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
use crate::runtime::time::{Duration, Instant};
use futures_util::FutureExt;
use std::fmt::Debug;
use std::future::Future;
use std::hash::{Hash, Hasher};

use acton_ern::Ern;
use dashmap::DashMap;
use std::sync::{Arc, LazyLock, OnceLock};

use crate::runtime::sync::CancellationToken;
use crate::runtime::task::TaskTracker;
use crate::runtime::{
    mpsc,
    sync::{watch, SetOnce},
};
use tracing::{error, instrument, trace, warn, Instrument};

use crate::actor::{
    status_channel, ActorConfig, ActorRole, ChildSpawner, Idle, ManagedActor, SupervisedChild,
    SupervisionError, SupervisorHandle, TypedSpawner,
};
use crate::common::clock::{Clock, SystemClock};
use crate::common::scheduled_send::{
    arm, Cadence, FireAt, Interval, Plan, Schedule, ScheduledSend,
};
use crate::common::{ActorRuntime, ActorSender, BrokerRef, Envelope, OutboundEnvelope};
use crate::message::{
    BrokerRequest, CascadeTerminate, MessageAddress, RegisterSupervisedChild, RegistrationOutcome,
    ReleaseOutcome, SystemSignal, UnregisterSupervisedChild,
};
use crate::prelude::ActonMessage;
use crate::traits::{ActorHandleInterface, Broadcaster, Subscriber};

mod children;
use children::Children;

/// A clonable handle for interacting with an actor.
///
/// `ActorHandle` provides the primary mechanism for communicating with and managing
/// an actor from outside its own execution context. It encapsulates the necessary
/// information to send messages to the actor's inbox (`outbox`), identify the actor (`id`),
/// manage its lifecycle (`stop`), track its tasks (`tracker`), and navigate the
/// supervision hierarchy (`children`, `start_child`).
///
/// Handles can be cloned freely, allowing multiple parts of the system to hold references
/// to the same actor. Sending messages through the handle is asynchronous.
///
/// Key functionalities are exposed through implemented traits:
/// *   [`ActorHandleInterface`]: Core methods for interaction (sending messages, stopping, etc.).
/// *   [`Broadcaster`]: Methods for broadcasting messages via the system broker.
/// *   [`Subscriber`]: Method for accessing the system broker handle.
///
/// Equality and hashing are based solely on the actor's unique identifier (`id`).
///
/// # Cost
///
/// A handle is one pointer to a record that all of its clones share, so
/// cloning it is a reference-count bump and storing it takes one word.
#[derive(Debug, Clone)]
pub struct ActorHandle(Arc<Core>);

/// What every clone of one handle shares.
#[derive(Debug)]
struct Core {
    root: Option<Arc<super::roots::Slot>>,
    /// One address owns both the actor identity and its mailbox sender.
    address: MessageAddress,
    /// Tracks the actor's main task and potentially other associated tasks.
    /// It also knows the scheduler that owns this actor, so that work reaches
    /// it from a foreign thread too.
    tracker: TaskTracker,
    /// The message broker this actor publishes through, if it has one.
    broker: Option<ActorHandle>,
    /// Direct children adopted through this handle.
    ///
    /// Read it through [`ActorHandle::family`], so that a handle derived from
    /// this one reads and writes the same map.
    ///
    /// # Invariant: nothing in here may point back up
    ///
    /// A handle stored in this map must not hold a strong reference to an
    /// ancestor's record, or the `Arc` becomes a cycle and leaks. A record
    /// names a broker and an origin, never a supervisor, so this holds today.
    children: OnceLock<Box<Children>>,
    /// The clock that scheduled sends made through this handle measure their
    /// deadlines against. [`SystemClock`] unless
    /// [`with_clock`](ActorHandle::with_clock) says otherwise.
    clock: Option<Arc<dyn Clock>>,
    /// The handle this one was derived from, which keeps the children.
    /// Always the first of its line, so a lookup takes one step.
    origin: Option<ActorHandle>,
}

/// What may interrupt a send made through a handle: nothing. Only the
/// envelopes an actor creates for itself stop with that actor.
pub static NEVER: CancellationToken = CancellationToken::never();

/// The clock of every handle that was not given its own.
static SYSTEM_CLOCK: LazyLock<Arc<dyn Clock>> = LazyLock::new(|| Arc::new(SystemClock));

impl ActorHandle {
    /// The map of children that every handle to this actor shares.
    fn family(&self) -> &OnceLock<Box<Children>> {
        &self.0.origin.as_ref().unwrap_or(self).0.children
    }

    fn adopted(&self) -> &Children {
        self.family().get_or_init(Box::default)
    }

    /// Collect the handles to stop without forcing an index for small families.
    /// The callback runs with a lock held and must only record handles.
    pub(crate) fn visit_children(&self, record: impl FnMut(&Self)) {
        if let Some(children) = self.family().get() {
            children.visit(record);
        }
    }

    pub(crate) fn executor(&self) -> crate::runtime::Handle {
        self.0.tracker.runtime()
    }

    /// Creates a handle that has neither a broker nor a scheduler of its own.
    #[inline]
    pub(crate) fn new(id: Ern, outbox: ActorSender) -> Self {
        Self::connected(id, outbox, None, None)
    }

    /// Creates the handle of a new actor, complete, so that nothing about it
    /// has to change once it has been shared.
    pub(crate) fn connected(
        id: Ern,
        outbox: ActorSender,
        broker: Option<Self>,
        executor: Option<crate::runtime::Handle>,
    ) -> Self {
        Self(Arc::new(Core {
            address: MessageAddress::new(outbox, id),
            root: None,
            tracker: executor.map_or_else(TaskTracker::new, TaskTracker::on),
            broker,
            children: OnceLock::new(),
            clock: None,
            origin: None,
        }))
    }

    /// Changes this handle alone. Clones made earlier keep what they had, and
    /// all of them still address the same actor and share its children.
    fn change(&mut self, edit: impl FnOnce(&mut Core)) {
        if let Some(core) = Arc::get_mut(&mut self.0) {
            edit(core);
            return;
        }
        let mut core = Core {
            root: self.0.root.clone(),
            address: self.0.address.clone(),
            tracker: self.0.tracker.clone(),
            broker: self.0.broker.clone(),
            children: OnceLock::new(),
            clock: self.0.clock.clone(),
            origin: Some(self.0.origin.as_ref().unwrap_or(self).clone()),
        };
        edit(&mut core);
        self.0 = Arc::new(core);
    }

    pub(super) fn root(&self) -> Option<&Arc<super::roots::Slot>> {
        self.0.root.as_ref()
    }

    pub(super) fn set_root(&mut self, root: Arc<super::roots::Slot>) {
        self.change(|core| core.root = Some(root));
    }

    pub(super) fn set_broker(&mut self, broker: Self) {
        self.change(|core| core.broker = Some(broker));
    }

    /// The message broker this actor publishes through.
    ///
    /// Returns `None` for an actor that was created without one. Use
    /// [`get_broker`](Subscriber::get_broker) for an owned handle.
    #[must_use]
    pub fn broker(&self) -> Option<&Self> {
        self.0.broker.as_ref()
    }

    /// Access the exact mailbox generation, even if a restarted actor has the same ERN.
    pub(crate) fn outbox(&self) -> &ActorSender {
        self.0.address.channel()
    }

    /// Creates a placeholder `ActorHandle` for use as a default broker reference.
    ///
    /// This is a minimal allocation for actors that don't have an assigned broker yet.
    /// The handle is not usable for messaging until a real broker is assigned.
    #[inline]
    pub(crate) fn placeholder() -> Self {
        use crate::common::config::CONFIG;

        let dummy_channel_size = CONFIG.limits.dummy_channel_size;
        let (outbox, _) = mpsc::channel(dummy_channel_size);
        Self::new(Ern::default(), outbox)
    }
}

impl Default for ActorHandle {
    /// Creates a default, placeholder `ActorHandle`.
    ///
    /// This handle is typically initialized with a default `Ern`, a closed channel,
    /// and no broker or children. It's primarily used as a starting point
    /// before being properly configured when a `ManagedActor` is created.
    fn default() -> Self {
        Self::placeholder()
    }
}

/// Scheduled sends: the same message, later.
impl ActorHandle {
    /// Sends `message` to this actor after `delay`.
    ///
    /// Returns immediately, having armed a timer. The returned
    /// [`ScheduledSend`] is how you cancel it and how you learn what became of
    /// it; dropping the handle does **not** cancel the send, because a
    /// fire-and-forget deferral is a legitimate thing to want.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use acton_reactive::prelude::*;
    /// # async fn example(handle: ActorHandle) {
    /// # #[acton_message] struct Remind;
    /// let scheduled = handle.send_after(Remind, Duration::from_secs(30));
    /// // ... and, if it turns out not to be wanted after all:
    /// scheduled.cancel();
    /// # }
    /// ```
    ///
    /// # Why not `crate::runtime::spawn` and `sleep`
    ///
    /// Because that task belongs to nobody: it does not take part in
    /// shutdown, cannot be cancelled, and can only be tested by sleeping. This
    /// ends when the actor does, reports its outcome, and can be driven by an
    /// injected clock — see [`with_clock`](Self::with_clock).
    ///
    /// A delay of [`Duration::ZERO`](std::time::Duration::ZERO) sends as soon
    /// as the timer task is scheduled, which is *not* the same as
    /// [`send`](crate::traits::ActorHandleInterface::send): the ordering
    /// against messages sent afterwards is not guaranteed.
    pub fn send_after(&self, message: impl ActonMessage, delay: Duration) -> ScheduledSend {
        let due = FireAt::after(self.clock().now(), delay);
        self.schedule(message, Plan::Once(due))
    }

    /// Sends `message` to this actor at `deadline`.
    ///
    /// [`send_after`](Self::send_after) with an absolute instant rather than a
    /// delay. A deadline that has already passed sends promptly rather than
    /// being dropped, so a schedule restored from persisted state does not
    /// silently lose everything that fell due while the process was down.
    ///
    /// The instant is interpreted against this handle's clock, so pair it with
    /// [`with_clock`](Self::with_clock) rather than mixing an
    /// [`Instant`](std::time::Instant) from one clock with a deadline on
    /// another.
    pub fn send_at(&self, message: impl ActonMessage, deadline: Instant) -> ScheduledSend {
        self.schedule(message, Plan::Once(FireAt::at(deadline)))
    }

    /// Sends a copy of `message` to this actor every `interval`, forever.
    ///
    /// The first tick lands **one whole interval after this call**, never
    /// immediately — Erlang's `timer:send_interval` convention, and the only
    /// one under which `send_every` and [`send_after`](Self::send_after)
    /// compose predictably. Send [`send`](crate::traits::ActorHandleInterface::send)
    /// first if you want one now as well.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use acton_reactive::prelude::*;
    /// # async fn example(handle: ActorHandle) {
    /// # #[acton_message] struct Sample;
    /// let every_second = Interval::from_secs(1).expect("one second is not zero");
    /// let ticks = handle.send_every(Sample, every_second, Cadence::FixedRate);
    /// # ticks.cancel();
    /// # }
    /// ```
    ///
    /// The schedule runs until [`cancel`](ScheduledSend::cancel) is called, the
    /// actor's inbox closes, or a delivery fails. It does **not** stop when the
    /// returned handle is dropped, so a `send_every` whose receipt is discarded
    /// runs for the life of the actor. That is usually what is wanted for a
    /// heartbeat, and is worth being deliberate about otherwise.
    ///
    /// # Cadence
    ///
    /// [`Cadence::FixedRate`] keeps deadlines on a grid anchored at this call;
    /// [`Cadence::FixedDelay`] measures each interval from the end of the
    /// previous send. The two are indistinguishable while sends are prompt and
    /// diverge once one runs late.
    ///
    /// # Missed ticks are skipped, never queued
    ///
    /// If the schedule falls behind — a slow handler, a suspended process, a
    /// clock jumped forward — the deadlines that went by are stepped over
    /// rather than fired as a catch-up burst. At most one tick is ever
    /// pending, so an actor cannot be flooded by the schedule that was meant
    /// to pace it. Advancing a clock by three intervals therefore delivers
    /// **one** message, not three.
    ///
    /// # Backpressure
    ///
    /// A tick waits for room in the inbox rather than being dropped, so a full
    /// inbox delays the next deadline as a slow send would. Under
    /// [`Cadence::FixedRate`] the schedule then skips forward to the grid; the
    /// pacing survives, individual ticks do not.
    pub fn send_every(
        &self,
        message: impl ActonMessage,
        interval: Interval,
        cadence: Cadence,
    ) -> ScheduledSend {
        self.schedule(
            message,
            Plan::Repeat {
                armed_at: self.clock().now(),
                interval,
                cadence,
            },
        )
    }

    /// A clone of this handle whose scheduled sends measure time against
    /// `clock`.
    ///
    /// The injection point for [`Clock`], and the whole of it: nothing else in
    /// the framework needs threading, because scheduling is the only thing
    /// that reads a clock. Everything else about the returned handle — its
    /// identity, its inbox, its children — is unchanged, so it addresses the
    /// same actor and compares equal to the handle it came from.
    ///
    /// Pair it with [`ManualClock`](crate::common::ManualClock) to test
    /// scheduling without waiting:
    ///
    /// ```
    /// # use std::sync::Arc;
    /// # use std::time::Duration;
    /// # use acton_reactive::prelude::*;
    /// # async fn example(handle: ActorHandle) -> anyhow::Result<()> {
    /// # #[acton_message] struct Tick;
    /// let clock = Arc::new(ManualClock::new());
    /// let scheduled = handle
    ///     .with_clock(clock.clone())
    ///     .send_after(Tick, Duration::from_secs(3600));
    ///
    /// clock.advance(Duration::from_secs(3600));
    /// assert_eq!(scheduled.outcome().await, ScheduledSendOutcome::Delivered);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Only sends scheduled *through the returned handle* use `clock`. Handles
    /// obtained elsewhere — including the one this was cloned from — keep
    /// their own.
    #[must_use]
    pub fn with_clock(&self, clock: Arc<dyn Clock>) -> Self {
        let mut handle = self.clone();
        handle.change(|core| core.clock = Some(clock));
        handle
    }

    /// The clock this handle's scheduled sends measure against.
    #[must_use]
    pub fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(self.0.clock.as_ref().unwrap_or(&*SYSTEM_CLOCK))
    }

    /// Arms `plan` for `message`, addressed at this actor.
    ///
    /// The shared body of the three scheduling methods, written once so they
    /// cannot drift apart: they differ only in the [`Plan`] they build.
    fn schedule(&self, message: impl ActonMessage, plan: Plan) -> ScheduledSend {
        trace!(recipient = %self.0.address.id(), ?plan, "Arming a scheduled send");
        arm(
            &self.executor(),
            Schedule {
                clock: self.clock(),
                envelope: self.create_envelope(Some(self.reply_address())),
                outbox: self.outbox().clone(),
                message: Box::new(message),
                plan,
            },
        )
    }
}

/// Implements the `Subscriber` trait, allowing access to the broker.
impl Subscriber for ActorHandle {
    /// Returns a clone of the optional broker handle associated with this actor.
    ///
    /// Returns `None` if the actor was not configured with a broker reference.
    fn get_broker(&self) -> Option<BrokerRef> {
        self.0.broker.clone()
    }
}

/// Implements equality comparison based on the actor's unique ID (`Ern`).
impl PartialEq for ActorHandle {
    fn eq(&self, other: &Self) -> bool {
        self.0.address == other.0.address
    }
}

/// Derives `Eq` based on the `PartialEq` implementation.
impl Eq for ActorHandle {}

/// Implements hashing based on the actor's unique ID (`Ern`).
impl Hash for ActorHandle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.address.id().hash(state);
    }
}

impl ActorHandle {
    /// Starts an actor you built yourself as a child of this one.
    ///
    /// The child stops when its parent does, and the parent receives
    /// [`ChildTerminated`](crate::message::ChildTerminated) when the child ends.
    /// **It is never restarted**, because nobody but you knows how to build it
    /// again. To have children restarted, make their parent a supervisor and use
    /// [`SupervisorHandle::supervise_with`].
    ///
    /// # Errors
    ///
    /// None at present. The result leaves room for a parent that refuses.
    #[instrument(skip(self, child))] // Skip child in instrument
    pub async fn start_child<State: Default + Send + Debug + 'static, R: ActorRole>(
        &self,
        child: ManagedActor<Idle, State, R>,
    ) -> anyhow::Result<R::Handle> {
        let child_id = child.id().clone(); // Get ID before consuming child
        let restart_policy = child.restart_policy; // Read before `start` consumes the child
        trace!("Starting child actor with id: {}", child_id);
        let started = child.start().await;
        let handle: Self = started.clone().into();
        trace!(
            "Child actor {} started, adding to parent {} children map",
            child_id,
            self.0.address.id()
        );
        self.adopted().insert(handle.clone());

        // Ask the supervising actor's own task to record the child. The map
        // written just above is shared by every clone of this handle, so the
        // actor's task can already see the child; the registry is what carries
        // the restart policy, reports termination, and survives this handle
        // being dropped.
        self.send(RegisterSupervisedChild {
            child: child_id,
            handle,
            // No blueprint: a child adopted this way cannot be recreated, so it
            // is reported when it terminates but never restarted.
            spawner: None,
            restart_policy,
            // Moot rather than omitted: without a blueprint the decision layer
            // forgets this child before the limiter is ever consulted.
            limiter: None,
            // A bare handle has no receiver for status changes.
            status: None,
            // Nothing to report back. Every child registered here carries a
            // freshly minted identifier, so registration cannot collide.
            outcome: None,
        })
        .await;

        Ok(started)
    }

    /// Sends `signal` to the actor and waits for its task to finish.
    ///
    /// The shared body of [`stop`](ActorHandleInterface::stop) and
    /// [`stop_for_parent_shutdown`](Self::stop_for_parent_shutdown). Written
    /// once so the two stops cannot drift apart: they must differ only in the
    /// message sent, because that message is the sole thing that decides which
    /// [`TerminationReason`](crate::actor::TerminationReason) the actor records.
    async fn stop_with_signal<M: ActonMessage + 'static>(&self, signal: M) -> anyhow::Result<()> {
        let tracker = &self.0.tracker;
        // A builder registers its handle before start. Stop must also work
        // when that builder still owns a full inbox, or before_start is
        // suspended. Closing serializes with start's conditional registration.
        tracker.close();
        if tracker.is_empty() {
            self.outbox().close();
            if let Some(root) = self.root() {
                root.retire();
            }
            return Ok(());
        }

        trace!(actor = %self.0.address.id(), signal = ?signal, "Sending stop signal");
        // An actor that is already on its way down has closed its mailbox and
        // needs no second word.
        self.send_while_open(signal).await;

        // Wait for the actor's main task and any tracked tasks to finish.
        tracker.wait().await;

        trace!(actor = %self.0.address.id(), "Actor terminated successfully.");
        Ok(())
    }

    /// Sends one of the framework's own signals, unless this actor's mailbox
    /// has closed.
    ///
    /// For what only matters to an actor that is there to act on it. An actor
    /// that is on its way down has closed its mailbox and will act on nothing
    /// more, so that is no failed delivery to report as an error.
    pub(crate) async fn send_while_open<M: ActonMessage + 'static>(&self, signal: M) {
        if self.create_envelope(None).try_send(signal).await.is_err() {
            trace!(actor = %self.0.address.id(), "Already stopping");
        }
    }

    /// Stops this actor because the supervisor above it is shutting down.
    ///
    /// Identical to [`stop`](ActorHandleInterface::stop) in every observable
    /// respect except the termination reason the actor records:
    /// [`ParentShutdown`] rather than [`Normal`]. Restarts are never warranted
    /// for the former, which is what keeps a supervisor from restarting the very
    /// children it is in the middle of stopping.
    ///
    /// Crate-internal: only a genuine framework-driven cascade may claim this
    /// reason. Callers reaching for a stop should use
    /// [`stop`](ActorHandleInterface::stop).
    ///
    /// [`ParentShutdown`]: crate::actor::TerminationReason::ParentShutdown
    /// [`Normal`]: crate::actor::TerminationReason::Normal
    pub(crate) async fn stop_for_parent_shutdown(&self) -> anyhow::Result<()> {
        self.stop_with_signal(CascadeTerminate).await
    }
}

impl SupervisorHandle {
    /// Starts a child under this actor's supervision and records how to rebuild
    /// it.
    ///
    /// Unlike [`start_child`](ActorHandle::start_child), which takes an actor you
    /// built yourself, this stores a blueprint: the configuration plus your `configure`
    /// closure, re-applied to a fresh actor on every start. That is what lets the
    /// supervisor recreate the child later.
    ///
    /// The child is built and started here, then registered by asking the
    /// supervising actor to record it. This resolves once that actor has done so.
    ///
    /// # Deadlock
    ///
    /// Do **not** call this on your own handle from inside your own message
    /// handler. Registration is a message, and your actor cannot process it
    /// until your handler returns, so the wait would never end.
    ///
    /// To supervise from inside your own handler, use
    /// [`ManagedActor::supervise_deferred`] on the actor the handler is given.
    /// It records the child synchronously and leaves the start to the message
    /// loop, so there is no acknowledgement to wait for. Two other things work:
    ///
    /// - Start children before the supervisor begins handling messages — build
    ///   and supervise them during setup, ahead of `start()`.
    /// - Supervise through a handle held outside the handler, from a task or
    ///   `main` that is not the supervisor's own message loop.
    ///
    /// [`ManagedActor::supervise_deferred`]: crate::actor::ManagedActor::supervise_deferred
    ///
    /// # The child's role
    ///
    /// A child whose configuration names a supervision strategy is a supervisor
    /// itself. The compiler reads that off `config`, so where the model has to
    /// be spelled out the second place stays open: `supervise_with::<Model, _>`.
    ///
    /// # Why the `runtime` argument
    ///
    /// Creating an actor requires the runtime that owns the broker and the
    /// cancellation hierarchy, and a handle does not carry one. The
    /// `ManagedActor` form takes no `runtime` because it already has its own.
    ///
    /// # Errors
    ///
    /// - [`SupervisionError::DuplicateChild`] if this actor already supervises
    ///   that identifier. The freshly started child is stopped before returning.
    /// - [`SupervisionError::SupervisorStopped`] if the supervising actor stops
    ///   before recording the registration.
    /// - [`SupervisionError::RegistrationLost`] if the supervisor's task ends
    ///   with the registration still unprocessed.
    pub async fn supervise_with<S: Default + Send + Debug + 'static, R: ActorRole>(
        &self,
        runtime: &ActorRuntime,
        config: ActorConfig<R>,
        configure: impl Fn(&mut ManagedActor<Idle, S, R>) + Send + Sync + 'static,
    ) -> Result<SupervisedChild<R>, SupervisionError> {
        // Read before the configuration is consumed. The supervisor resolves the
        // fallback on its own task, because it is the only side that knows what
        // a child which set nothing should inherit.
        let limiter = config.restart_limiter_config().cloned();
        let spawner: Arc<dyn ChildSpawner> =
            Arc::new(TypedSpawner::<S, _, _>::new(config, configure));

        let child_id = spawner.child_id().clone();
        let restart_policy = spawner.restart_policy();
        let handle = spawner.spawn(runtime.clone(), self.clone().into()).await?;

        let (status, mut receiver) = status_channel(&child_id, Some(handle.clone()));
        let outcome: RegistrationOutcome = Arc::new(SetOnce::new());

        self.send(RegisterSupervisedChild {
            child: child_id.clone(),
            handle: handle.clone(),
            spawner: Some(spawner),
            restart_policy,
            limiter,
            status: Some(status),
            outcome: Some(Arc::clone(&outcome)),
        })
        .await;

        // Two ways this can end, and one of them always happens. Without both
        // the caller could wait forever on a cell the supervisor is no longer
        // able to fill.
        let result = {
            let closed = async {
                // Only completes when every sender is gone, which means the
                // supervisor dropped the registration without recording it.
                while receiver.changed().await.is_ok() {}
            };

            futures_util::select_biased! {
                answer = outcome.wait().fuse() => answer.clone(),
                () = closed.fuse() => outcome.get().map_or_else(
                    || Err(SupervisionError::RegistrationLost { child: child_id.clone() }),
                    Clone::clone,
                ),
            }
        };

        if let Err(error) = result {
            // Nothing is supervising this child, so it must not be left running.
            let _ = handle.stop().await;
            return Err(error);
        }

        Ok(SupervisedChild::new(child_id, self.id(), receiver))
    }
}

impl ActorHandle {
    /// Stops a supervised child and removes it from supervision.
    ///
    /// **The child is stopped.** If you want it to carry on running without a
    /// supervisor, use [`release`](Self::release) instead:
    ///
    /// | | slot retired | child stopped |
    /// |---|---|---|
    /// | `unsupervise` | yes | **yes** |
    /// | [`release`](Self::release) | yes | **no** |
    ///
    /// Returns once the child really has stopped, not merely once the
    /// supervisor has forgotten it. The stop happens here rather than on the
    /// supervisor's task, which is what lets that be true without stalling the
    /// supervisor's message loop.
    ///
    /// The child's IPC names are removed, since it is no longer there to answer
    /// them.
    ///
    /// Carries the same deadlock caveat as
    /// [`supervise_with`](SupervisorHandle::supervise_with): do not call it on your own
    /// handle from inside your own handler. Unlike registration, releasing has
    /// no synchronous counterpart yet — the restart engine lands one.
    ///
    /// # Errors
    ///
    /// - [`SupervisionError::UnknownChild`] if that child is not supervised.
    /// - [`SupervisionError::SupervisorStopped`] if the supervisor stops first.
    /// - [`SupervisionError::ReleaseLost`] if the supervisor's task ends with
    ///   the request still unprocessed.
    pub async fn unsupervise(&self, child: &Ern) -> Result<(), SupervisionError> {
        let released = self.retire_child(child, true).await?;

        // Stopped by the caller rather than by the supervisor, deliberately.
        // The supervisor's side of this is synchronous bookkeeping; awaiting a
        // child's shutdown there would stall its message loop. Doing it here
        // also means this call does not return until the child really has
        // stopped, which is what its name promises.
        if let Some(handle) = released {
            let _ = handle.stop().await;
        }

        Ok(())
    }

    /// Removes a child from supervision and leaves it running.
    ///
    /// The other half of [`unsupervise`](Self::unsupervise). Both retire the
    /// child's slot and free its name; they differ in what happens to the actor
    /// afterwards, and that is the whole of the difference:
    ///
    /// | | slot retired | child stopped |
    /// |---|---|---|
    /// | [`unsupervise`](Self::unsupervise) | yes | **yes** |
    /// | `release` | yes | **no** |
    ///
    /// Use this for "stop supervising this, but keep it serving": the child
    /// carries on with no supervisor, and the returned handle is how you reach
    /// it. Nothing will restart it, and nothing will stop it when its former
    /// supervisor stops.
    ///
    /// Its IPC names are left in place, because it is still there to answer
    /// them. `unsupervise` removes them, because it is not.
    ///
    /// # Returns
    ///
    /// The released child's handle, or `None` when the supervisor held none,
    /// which means the child was already down.
    ///
    /// # Errors
    ///
    /// - [`SupervisionError::UnknownChild`] if that child is not supervised.
    /// - [`SupervisionError::SupervisorStopped`] if the supervisor stops first.
    /// - [`SupervisionError::ReleaseLost`] if the supervisor's task ends with
    ///   the request still unprocessed.
    pub async fn release(&self, child: &Ern) -> Result<Option<Self>, SupervisionError> {
        self.retire_child(child, false).await
    }

    /// Asks the supervisor to retire a child, and waits for its answer.
    ///
    /// The shared half of [`unsupervise`](Self::unsupervise) and
    /// [`release`](Self::release). `stopping` tells the supervisor which of the
    /// two is happening, which it needs for one decision only: whether the
    /// child should keep answering to its IPC names.
    async fn retire_child(
        &self,
        child: &Ern,
        stopping: bool,
    ) -> Result<Option<Self>, SupervisionError> {
        let outcome: ReleaseOutcome = Arc::new(SetOnce::new());
        // The caller keeps the receiver; the sender rides along inside the
        // message. An actor that stops without processing the message drops the
        // envelope, and that is the only signal the caller gets — a supervisor
        // terminating normally never cancels its own token.
        let (liveness, mut alive) = watch::channel(());

        self.send(UnregisterSupervisedChild {
            child: child.clone(),
            stopping,
            outcome: Arc::clone(&outcome),
            liveness,
        })
        .await;

        futures_util::select_biased! {
            answer = outcome.wait().fuse() => answer.clone(),
            () = async { while alive.changed().await.is_ok() {} }.fuse() => {
                // The message was handled and then dropped, which closes the
                // channel too. Check the cell before concluding it was lost.
                outcome.get().map_or_else(
                    || Err(SupervisionError::ReleaseLost { child: child.clone() }),
                    Clone::clone,
                )
            }
        }
    }
}

/// Implements the `Broadcaster` trait, allowing broadcasting via the associated broker.
impl Broadcaster for ActorHandle {
    /// Sends a message to the associated system broker for broadcasting.
    ///
    /// The system broker can route by payload type alone. Custom brokers
    /// still receive a full [`BrokerRequest`].
    ///
    /// # Arguments
    ///
    /// * `message`: The message payload (must implement `ActonMessage`) to be broadcast.
    fn broadcast(&self, message: impl ActonMessage) -> impl Future<Output = ()> + Send + Sync + '_ {
        trace!("Attempting broadcast via handle: {}", self.0.address.id());
        async move {
            if let Some(broker) = self.broker() {
                // Only Broker::initialize wires a handle to its own mailbox.
                // Calls on that handle point at its pre-wiring clone. Calls on
                // a regular actor point at the wired handle itself. Compare
                // mailboxes, since custom brokers may have the very same name.
                if self.outbox().same_channel(broker.outbox())
                    || broker
                        .broker()
                        .is_some_and(|next| next.outbox().same_channel(broker.outbox()))
                {
                    broker
                        .send(super::broker::Publication(Arc::new(message)))
                        .await;
                } else {
                    broker.send(BrokerRequest::new(message)).await;
                }
            } else {
                // Log an error if no broker is configured for this actor handle.
                error!(
                    "No broker configured for actor handle {}, cannot broadcast.",
                    self.0.address.id()
                );
            }
        }
    }
}

impl ActorHandle {
    /// Only a full mailbox needs to keep the envelope and tracing span
    /// across a suspension. Direct sends have no cancellation token.
    #[instrument(name = "send", skip(self, message), fields(message_type = std::any::type_name_of_val(&message)))]
    fn admit(&self, message: impl ActonMessage) -> Option<impl Future<Output = ()> + '_> {
        use crate::runtime::mpsc::error::TrySendError;

        let channel = self.outbox();
        let envelope = Envelope::direct(crate::message::Payload::local(message));
        match channel.try_send(envelope) {
            Ok(()) => None,
            Err(TrySendError::Closed(_)) => {
                self.report_closed();
                None
            }
            Err(TrySendError::Full(pending)) => Some(
                channel
                    .send(pending)
                    .map(|result| {
                        if result.is_err() {
                            self.report_closed();
                        }
                    })
                    .in_current_span(),
            ),
        }
    }

    fn report_closed(&self) {
        error!(sender = %self.0.address.id(), error = %crate::common::MessageError::ChannelClosed, "Message delivery failed");
    }
}

/// Implements the core interface for interacting with an actor.
impl ActorHandleInterface for ActorHandle {
    /// A direct send uses the same mailbox for delivery and replies.
    async fn send(&self, message: impl ActonMessage) {
        if let Some(wait) = self.admit(message) {
            wait.await;
        }
    }

    /// Returns the [`MessageAddress`] for this actor, used for sending replies.
    #[inline]
    fn reply_address(&self) -> MessageAddress {
        self.0.address.clone()
    }

    /// Creates an [`OutboundEnvelope`] for sending a message from this actor.
    ///
    /// # Arguments
    ///
    /// * `recipient_address`: An optional [`MessageAddress`] specifying the recipient.
    ///   If `None`, the envelope is created without a specific recipient (e.g., for broadcasting
    ///   or when the recipient is set later).
    ///
    /// # Returns
    ///
    /// An [`OutboundEnvelope`] with the `return_address` set to this actor's address.
    #[instrument(skip(self))]
    fn create_envelope(&self, recipient_address: Option<MessageAddress>) -> OutboundEnvelope {
        let return_address = self.reply_address();
        trace!(
            sender = %return_address.name(),
            recipient = ?recipient_address.as_ref().map(MessageAddress::name),
            "Creating envelope"
        );
        if let Some(recipient) = recipient_address {
            OutboundEnvelope::new_with_recipient(return_address, recipient, NEVER.clone())
        } else {
            OutboundEnvelope::new(return_address, NEVER.clone())
        }
    }

    /// Returns a reference to the map of children supervised through this
    /// actor's handles.
    ///
    /// Every clone of a handle shares one map, so a child adopted through any
    /// clone — including one obtained after the actor started, or the handle
    /// living inside the actor's own message handler — appears here.
    ///
    /// This is still not the supervisor's roster: children the framework
    /// started from a blueprint are recorded by the actor's own task and are
    /// not inserted here, and nothing is ever removed from this map, so a
    /// child that has since stopped still appears.
    ///
    /// The handles stored here name one incarnation. If a child is restarted,
    /// the handle kept here goes stale. Use
    /// [`SupervisedChild`](crate::actor::SupervisedChild) for a reference that
    /// follows restarts.
    ///
    /// This call materializes the shared map if needed. Small families can
    /// use [`find_child`](Self::find_child) to avoid it on an uncontended lookup.
    #[inline]
    fn children(&self) -> &DashMap<String, ActorHandle> {
        self.adopted().index()
    }

    /// Searches for a child supervised through this actor's handles by its
    /// identifier.
    ///
    /// Subject to the same coverage and staleness caveats as
    /// [`children`](Self::children).
    ///
    /// # Arguments
    ///
    /// * `ern`: The [`Ern`] of the child actor to find.
    ///
    /// # Returns
    ///
    /// * `Some(ActorHandle)`: If a child with the matching `Ern` was supervised
    ///   through this handle or any clone of it.
    /// * `None`: Otherwise.
    #[instrument(skip(self))]
    fn find_child(&self, ern: &Ern) -> Option<Self> {
        trace!("Searching for child with ERN: {}", ern);
        self.family().get()?.find(ern)
    }

    /// Returns a clone of the actor's task tracker.
    ///
    /// The tracker can be used to monitor the actor's main task.
    #[inline]
    fn tracker(&self) -> TaskTracker {
        self.0.tracker.clone()
    }

    /// Returns a clone of the actor's unique Entity Resource Name (`Ern`).
    #[inline]
    fn id(&self) -> Ern {
        self.0.address.id().clone()
    }

    /// Returns the actor's root name (the first part of its `Ern`) as a String.
    #[inline]
    fn name(&self) -> String {
        self.0.address.id().root().to_string()
    }

    /// Returns a clone of this `ActorHandle`.
    #[inline]
    fn clone_ref(&self) -> ActorHandle {
        self.clone()
    }

    /// Sends a [`SystemSignal::Terminate`] message to the actor and waits for its task to complete.
    ///
    /// This initiates a graceful shutdown of the actor. It sends the `Terminate` signal
    /// to the actor's inbox and then waits on the actor's `TaskTracker` until the main
    /// task (and potentially associated tasks) have finished execution.
    ///
    /// The actor's `wake` loop is responsible for handling the `Terminate` signal,
    /// potentially running `before_stop` and `after_stop` hooks, and stopping child actors.
    ///
    /// # Returns
    ///
    /// An `anyhow::Result<()>` indicating success or failure. Failure typically occurs
    /// if sending the `Terminate` signal to the actor's inbox fails (e.g., if the channel
    /// is already closed).
    #[instrument(skip(self))]
    async fn stop(&self) -> anyhow::Result<()> {
        self.stop_with_signal(SystemSignal::Terminate).await
    }

    /// Sends a boxed message to the actor.
    ///
    /// This method accepts a boxed trait object, converts it to an Arc, and sends it
    /// to the actor's inbox. This is primarily used for IPC scenarios where messages
    /// are deserialized into trait objects at runtime.
    ///
    /// # Arguments
    ///
    /// * `message`: A boxed message implementing `ActonMessage + Send + Sync`.
    ///
    /// # Returns
    ///
    /// `Ok(())` if the message was successfully queued for delivery, or an error
    /// if the send failed (e.g., channel closed).
    #[cfg(feature = "ipc")]
    #[instrument(skip(self, message))]
    fn send_boxed(
        &self,
        message: Box<dyn ActonMessage + Send + Sync>,
    ) -> impl Future<Output = anyhow::Result<()>> + Send + Sync + '_ {
        use std::sync::Arc;
        async move {
            let envelope = self.create_envelope(Some(self.reply_address()));
            trace!(recipient = %self.0.address.id(), "Sending boxed message via IPC");
            // Convert Box to Arc for the internal send mechanism
            let arc_message: Arc<dyn ActonMessage + Send + Sync> = Arc::from(message);
            envelope.send_arc(arc_message).await;
            Ok(())
        }
    }

    /// Sends a boxed message to the actor with a custom reply-to address.
    ///
    /// This method is used for IPC request-response patterns where responses
    /// should be routed back to a temporary IPC proxy channel rather than
    /// another actor.
    ///
    /// When the target actor calls `reply_envelope.send(response)`, the response
    /// will be delivered to the specified `reply_to` address.
    ///
    /// # Arguments
    ///
    /// * `message`: A boxed message implementing `ActonMessage + Send + Sync`.
    /// * `reply_to`: The [`MessageAddress`] where responses should be sent.
    ///
    /// # Returns
    ///
    /// `Ok(())` if the message was successfully queued for delivery, or an error
    /// if the send failed (e.g., channel closed).
    #[cfg(feature = "ipc")]
    #[instrument(skip(self, message, reply_to))]
    fn send_boxed_with_reply_to(
        &self,
        message: Box<dyn ActonMessage + Send + Sync>,
        reply_to: MessageAddress,
    ) -> impl Future<Output = anyhow::Result<()>> + Send + Sync + '_ {
        use std::sync::Arc;
        async move {
            // Create envelope with the custom reply-to address as sender
            // and self (target actor) as recipient
            let envelope = OutboundEnvelope::new_with_recipient(
                reply_to,             // The reply-to address (IPC proxy)
                self.reply_address(), // The recipient (target actor)
                NEVER.clone(),
            );
            trace!(
                recipient = %self.0.address.id(),
                reply_to = ?envelope.return_address.name(),
                "Sending boxed message with custom reply-to via IPC"
            );
            // Convert Box to Arc for the internal send mechanism
            let arc_message: Arc<dyn ActonMessage + Send + Sync> = Arc::from(message);
            envelope.send_arc(arc_message).await;
            Ok(())
        }
    }

    /// Tries to send a boxed message without blocking (backpressure-aware).
    ///
    /// This method attempts to send a message but returns immediately with an error
    /// if the target actor's inbox is full.
    ///
    /// # Arguments
    ///
    /// * `message`: A boxed message implementing `ActonMessage + Send + Sync`.
    ///
    /// # Returns
    ///
    /// `Ok(())` if the message was successfully queued, or an `IpcError` if
    /// the actor's inbox is full (`TargetBusy`) or the channel is closed.
    #[cfg(feature = "ipc")]
    #[instrument(skip(self, message))]
    fn try_send_boxed(
        &self,
        message: Box<dyn ActonMessage + Send + Sync>,
    ) -> Result<(), crate::common::ipc::IpcError> {
        use std::sync::Arc;
        let envelope = self.create_envelope(Some(self.reply_address()));
        trace!(recipient = %self.0.address.id(), "Trying to send boxed message via IPC (backpressure-aware)");
        // Convert Box to Arc for the internal send mechanism
        let arc_message: Arc<dyn ActonMessage + Send + Sync> = Arc::from(message);
        envelope.try_send_arc(arc_message)
    }

    /// Tries to send a boxed message with a custom reply-to address without blocking.
    ///
    /// This method is the backpressure-aware variant of `send_boxed_with_reply_to`.
    /// It returns immediately with an error if the target actor's inbox is full.
    ///
    /// # Arguments
    ///
    /// * `message`: A boxed message implementing `ActonMessage + Send + Sync`.
    /// * `reply_to`: The [`MessageAddress`] where responses should be sent.
    ///
    /// # Returns
    ///
    /// `Ok(())` if the message was successfully queued, or an `IpcError` if
    /// the actor's inbox is full (`TargetBusy`) or the channel is closed.
    #[cfg(feature = "ipc")]
    #[instrument(skip(self, message, reply_to))]
    fn try_send_boxed_with_reply_to(
        &self,
        message: Box<dyn ActonMessage + Send + Sync>,
        reply_to: MessageAddress,
    ) -> Result<(), crate::common::ipc::IpcError> {
        use std::sync::Arc;
        // Create envelope with the custom reply-to address as sender
        // and self (target actor) as recipient
        let envelope = OutboundEnvelope::new_with_recipient(
            reply_to,             // The reply-to address (IPC proxy)
            self.reply_address(), // The recipient (target actor)
            NEVER.clone(),
        );
        trace!(
            recipient = %self.0.address.id(),
            reply_to = ?envelope.return_address.name(),
            "Trying to send boxed message with custom reply-to via IPC (backpressure-aware)"
        );
        // Convert Box to Arc for the internal send mechanism
        let arc_message: Arc<dyn ActonMessage + Send + Sync> = Arc::from(message);
        envelope.try_send_arc(arc_message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::ManualClock;

    pub(super) fn handle(name: &str) -> ActorHandle {
        let id = Ern::with_root(name).expect("a plain name is a valid root");
        ActorHandle::new(id, mpsc::channel(1).0)
    }

    #[test]
    fn a_handle_is_one_pointer() {
        assert_eq!(size_of::<ActorHandle>(), size_of::<usize>());
        assert_eq!(size_of::<Option<ActorHandle>>(), size_of::<usize>());
    }

    #[test]
    fn a_handle_with_its_own_clock_shares_the_children() {
        let parent = handle("parent");
        let timed = parent.with_clock(Arc::new(ManualClock::new()));
        let twice = timed.with_clock(Arc::new(ManualClock::new()));

        twice.children().insert("child".into(), handle("child"));

        assert_eq!(twice, parent);
        assert!(parent.children().contains_key("child"));
        assert!(timed.children().contains_key("child"));
        assert!(!Arc::ptr_eq(&timed.clock(), &parent.clock()));
    }

    #[test]
    fn changing_a_shared_handle_leaves_its_clones_alone() {
        let first = handle("first");
        let mut second = first.clone();
        let broker = handle("broker");
        second.set_broker(broker.clone());

        assert!(first.broker().is_none());
        assert_eq!(second.broker(), Some(&broker));
        assert_eq!(second, first);
    }

    #[test]
    fn a_handle_that_is_its_own_broker_is_freed() {
        let mut broker = handle("broker");
        let first = Arc::downgrade(&broker.0);
        broker.set_broker(broker.clone());
        let second = Arc::downgrade(&broker.0);
        drop(broker);

        assert!(first.upgrade().is_none());
        assert!(second.upgrade().is_none());
    }

    #[test]
    fn a_family_is_freed_with_its_last_handle() {
        let parent = handle("parent");
        let child = handle("child");
        let kept = Arc::downgrade(&child.0);
        parent.children().insert("child".into(), child);
        drop(parent.with_clock(Arc::new(ManualClock::new())));

        assert!(kept.upgrade().is_some());
        drop(parent);
        assert!(kept.upgrade().is_none());
    }
}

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

use std::any::{Any, TypeId};
use std::fmt::Debug;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use crate::runtime::task::TaskTracker;
use futures_util::future::join_all;
use futures_util::stream::{FuturesUnordered, StreamExt};
use futures_util::FutureExt;
use tracing::{error, instrument, trace, Instrument};

use crate::actor::{ActorRole, ManagedActor, TerminationReason};
use crate::common::config::CONFIG;
use crate::common::OutboundEnvelope;
use crate::message::{CascadeTerminate, ChildTerminated, RemoveAllSubscriptions, SystemSignal};
use crate::traits::ActorHandleInterface;
use pending::{Failure, Pending};

/// Type-state marker for a [`ManagedActor`] that is actively running and processing messages.
///
/// When a `ManagedActor` is in the `Started` state, its main asynchronous task (`wake`)
/// is running, receiving messages from its inbox and dispatching them to the appropriate
/// handlers registered during the [`Idle`](super::Idle) state.
///
/// Actors in this state can create message envelopes using methods like [`ManagedActor::new_envelope`]
/// and [`ManagedActor::new_parent_envelope`]. Interaction typically occurs via the actor's
/// [`ActorHandle`](crate::common::ActorHandle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)] // Add common derives
pub struct Started;

mod panic_helpers {
    use std::any::Any;

    /// Extracts a human-readable message from a panic payload.
    pub(super) fn extract_panic_message(payload: &Box<dyn Any + Send>) -> String {
        payload.downcast_ref::<&str>().map_or_else(
            || {
                payload.downcast_ref::<String>().map_or_else(
                    || format!("Panic with payload type: {:?}", (**payload).type_id()),
                    Clone::clone,
                )
            },
            |s| (*s).to_string(),
        )
    }

    /// Logs a panic that occurred in a handler.
    #[cfg(feature = "catch-handler-panics")]
    pub(super) fn log_handler_panic(
        actor_id: &acton_ern::Ern,
        message_type_id: std::any::TypeId,
        panic_payload: &Box<dyn Any + Send>,
        context: &str,
    ) {
        let panic_msg = extract_panic_message(panic_payload);
        tracing::error!(
            actor_id = %actor_id,
            message_type = ?message_type_id,
            panic_message = %panic_msg,
            "{context}"
        );
    }

    /// Logs a panic that occurred in an error handler.
    #[cfg(feature = "catch-handler-panics")]
    pub(super) fn log_error_handler_panic(
        actor_id: &acton_ern::Ern,
        message_type_id: std::any::TypeId,
        error_type_id: std::any::TypeId,
        panic_payload: &Box<dyn Any + Send>,
        context: &str,
    ) {
        let panic_msg = extract_panic_message(panic_payload);
        tracing::error!(
            actor_id = %actor_id,
            message_type = ?message_type_id,
            error_type = ?error_type_id,
            panic_message = %panic_msg,
            "{context}"
        );
    }

    /// Logs a panic that occurred in a lifecycle hook.
    #[cfg(feature = "catch-handler-panics")]
    pub(super) fn log_lifecycle_panic(
        actor_id: &acton_ern::Ern,
        panic_payload: &Box<dyn Any + Send>,
        context: &str,
    ) {
        let panic_msg = extract_panic_message(panic_payload);
        tracing::error!(actor_id = %actor_id, panic_message = %panic_msg, "{context}");
    }
}

#[cfg(feature = "catch-handler-panics")]
use panic_helpers::{log_error_handler_panic, log_handler_panic, log_lifecycle_panic};

/// Runs a lifecycle hook with optional panic protection.
/// Uses two-layer `catch_unwind` because hooks take `&self` (shared ref), which
/// requires `State: Sync` for a merged async block to be `Send`.
macro_rules! run_lifecycle_hook {
    ($self:expr, $hook:ident, $hook_name:literal) => {{
        if let Some(hook) = $self.handlers.$hook() {
            #[cfg(feature = "catch-handler-panics")]
            {
                let hook_result = std::panic::catch_unwind(AssertUnwindSafe(|| hook($self)));
                match hook_result {
                    Ok(future) => {
                        if let Err(ref panic_payload) =
                            AssertUnwindSafe(future).catch_unwind().await
                        {
                            log_lifecycle_panic(
                                $self.id(),
                                panic_payload,
                                concat!("Panic in ", $hook_name, " lifecycle hook"),
                            );
                        }
                    }
                    Err(ref panic_payload) => {
                        log_lifecycle_panic(
                            $self.id(),
                            panic_payload,
                            concat!("Panic in ", $hook_name, " lifecycle hook"),
                        );
                    }
                }
            }
            #[cfg(not(feature = "catch-handler-panics"))]
            {
                hook($self).await;
            }
        }
    }};
}

mod driver;
mod pending;

/// Implements methods specific to a `ManagedActor` in the `Started` state.
impl<Actor: Default + Send + Debug + 'static, R: ActorRole> ManagedActor<Started, Actor, R> {
    /// Uses this actor's mailbox as the return address.
    ///
    /// With no explicit recipient, a send goes to this actor. Returns
    /// `None` if the actor has no cancellation token.
    pub fn new_envelope(&self) -> Option<OutboundEnvelope> {
        self.cancellation_token.clone().map(|cancellation_token| {
            OutboundEnvelope::new(self.handle.reply_address(), cancellation_token)
        })
    }

    /// Addresses the parent and directs replies to this actor's mailbox.
    ///
    /// Returns `None` if this actor has no parent or no cancellation token.
    pub fn new_parent_envelope(&self) -> Option<OutboundEnvelope> {
        let cancellation_token = self.cancellation_token.clone()?;
        self.parent.as_ref().map(|parent_handle| {
            OutboundEnvelope::new_with_recipient(
                self.handle.reply_address(),
                parent_handle.reply_address(),
                cancellation_token,
            )
        })
    }

    /// Handles an error from a fallible handler, invoking the error handler if registered.
    async fn handle_fallible_error(&mut self, failure: Failure) {
        let Failure {
            mut envelope,
            message: message_type_id,
            error_type: error_type_id,
            error: err,
        } = failure;
        // Held for the call, which borrows this actor mutably.
        let handlers = Arc::clone(&self.handlers);
        if let Some(handler) = handlers.recovery((message_type_id, error_type_id)) {
            #[cfg(feature = "catch-handler-panics")]
            {
                let result =
                    AssertUnwindSafe(async { handler(self, &mut envelope, err.as_ref()).await })
                        .catch_unwind()
                        .await;
                if let Err(ref panic_payload) = result {
                    log_error_handler_panic(
                        self.id(),
                        message_type_id,
                        error_type_id,
                        panic_payload,
                        "Panic in error handler",
                    );
                }
            }
            #[cfg(not(feature = "catch-handler-panics"))]
            {
                handler(self, &mut envelope, err.as_ref()).await;
            }
        } else {
            error!(
                actor_id = %self.id(),
                message_type = ?message_type_id,
                error = ?err,
                "Unhandled error from message handler"
            );
        }
    }

    /// Drains all in-flight read-only handler futures, then dispatches any errors
    /// their fallible handlers returned.
    ///
    /// Read-only handler futures run concurrently and cannot access the actor mutably,
    /// so a failing `try_act_on` handler cannot invoke its registered error handler
    /// directly. Instead, each completed fallible future carries its error context
    /// back here, where the actor loop has exclusive (`&mut`) access, and the errors
    /// are routed through [`handle_fallible_error`](Self::handle_fallible_error)
    /// exactly like the `try_mutate_on` path. All concurrent handlers are drained
    /// before any error handler runs, preserving read-only handler concurrency.
    async fn flush_read_only_handlers(&mut self, reads: &mut FuturesUnordered<Pending>) {
        let mut deferred_errors = Vec::new();
        while let Some(outcome) = reads.next().await {
            if let Some(failure) = outcome.failure(self.id()) {
                deferred_errors.push(failure);
            }
        }
        for failure in deferred_errors {
            // Only a failed read needs storage for asynchronous recovery.
            Box::pin(self.handle_fallible_error(failure)).await;
        }
    }

    // wake() and terminate() are internal implementation details (`pub(crate)` or private)
    // and do not require public documentation.
    pub(crate) fn wake(&mut self) -> impl Future<Output = ()> + Send + use<'_, Actor, R> {
        // The attribute macro keeps room for a second copy of the span.
        self.live().instrument(tracing::info_span!("wake"))
    }

    /// Handles messages until the actor stops, then stops what is left of it.
    async fn live(&mut self) {
        // With `catch-handler-panics` enabled, panics are caught (and logged) at each
        // handler dispatch site, so the message loop itself cannot unwind and the
        // actor keeps running after a panicking handler.
        #[cfg(feature = "catch-handler-panics")]
        let termination_reason = self.run_message_loop().await;

        // Without `catch-handler-panics`, a panicking handler unwinds the message
        // loop. Catch it here, at the actor-task boundary, so the actor terminates
        // cleanly and its parent is notified with `TerminationReason::Panic`.
        //
        // `AssertUnwindSafe` is sound here because the actor never processes another
        // message after the catch: only the shutdown path below runs (broker
        // cleanup, terminate children, `after_stop` hook, parent notification) and
        // then the task exits, dropping the actor state. The one piece of user code
        // that still observes the post-panic state is the `after_stop` hook — see
        // the cleanup guard below, which keeps a panic there from swallowing the
        // parent notification.
        #[cfg(not(feature = "catch-handler-panics"))]
        let termination_reason = match AssertUnwindSafe(self.run_message_loop())
            .catch_unwind()
            .await
        {
            Ok(reason) => reason,
            Err(panic_payload) => {
                let panic_msg = panic_helpers::extract_panic_message(&panic_payload);
                error!(
                    actor_id = %self.id(),
                    panic_message = %panic_msg,
                    "Actor terminated due to panic in message handler"
                );
                TerminationReason::Panic(panic_msg)
            }
        };

        // Cleanup reuses the space occupied by the completed message loop.
        self.finish(termination_reason).await;
    }

    /// Cleans up after the message loop and tells the parent why it ended.
    async fn finish(&mut self, termination_reason: TerminationReason) {
        trace!(
            "Message loop finished for actor: {}. Initiating final termination.",
            self.id()
        );

        // The cleanup runs user code (`after_stop`) against whatever state the
        // terminated actor was left in — after a caught handler panic, that
        // includes state the handler abandoned mid-mutation. Guard the whole
        // cleanup so a second panic there cannot swallow the parent notification:
        // the notification below is sent regardless, a handler panic's reason is
        // preserved over a subsequent cleanup panic, and a cleanup panic during an
        // otherwise clean termination is reported as `Panic` itself.
        #[cfg(not(feature = "catch-handler-panics"))]
        let termination_reason = match AssertUnwindSafe(self.shutdown_cleanup())
            .catch_unwind()
            .await
        {
            Ok(()) => termination_reason,
            Err(panic_payload) => {
                let panic_msg = panic_helpers::extract_panic_message(&panic_payload);
                error!(
                    actor_id = %self.id(),
                    panic_message = %panic_msg,
                    "Panic during actor shutdown cleanup; parent notification is still sent"
                );
                if matches!(termination_reason, TerminationReason::Panic(_)) {
                    termination_reason
                } else {
                    TerminationReason::Panic(panic_msg)
                }
            }
        };

        // With `catch-handler-panics` enabled, `run_lifecycle_hook!` already
        // catches and logs hook panics, so the cleanup cannot unwind.
        #[cfg(feature = "catch-handler-panics")]
        self.shutdown_cleanup().await;

        // Notify parent of termination if we have a parent
        // We extract everything we need before the await to avoid holding &self across await
        if let Some(parent) = &self.parent {
            let notification =
                ChildTerminated::new(self.id.clone(), termination_reason, self.restart_policy);

            trace!(
                "Notifying parent {} of child {} termination: {:?}",
                parent.id(),
                self.id(),
                notification
            );

            // Clone the parent handle to avoid borrowing self across await
            let parent_clone = parent.clone();
            parent_clone.send(notification).await;
        }

        trace!("Actor {} stopped.", self.id());
    }

    /// Runs the actor's message loop until it terminates, returning the reason.
    ///
    /// Encapsulating the loop lets [`wake`](Self::wake) wrap it in `catch_unwind`
    /// when `catch-handler-panics` is disabled, so a panicking handler still
    /// produces a parent notification.
    async fn run_message_loop(&mut self) -> TerminationReason {
        run_lifecycle_hook!(self, after_start, "after_start");
        driver::run(self).await
    }

    /// Final cleanup shared by every termination path: purge this actor's broker
    /// subscriptions, stop its children, and run the `after_stop` hook.
    ///
    /// With `catch-handler-panics` disabled this also runs after a panic
    /// termination, so a panicked actor's broker subscriptions do not leak.
    async fn shutdown_cleanup(&mut self) {
        // Disable restarts and settle pending starts before stopping a child.
        // A leaf needs no registry. Adopted children awaiting registration
        // and late arrivals still participate in the shutdown below.
        if self.supervision.has_registry() {
            self.supervision_mut().begin_shutdown();
            self.cancel_unfinished_children();
        }

        // Stop accepting new messages on every termination path. The graceful
        // path has already closed the inbox; closing again is a no-op, but the
        // panic and cancellation paths reach here with it still open.
        //
        // This is also what tells an in-flight start task that there is nobody
        // to hand its child to, which is its cue to stop that child rather than
        // drop the only handle to it. Closed before the drain below, so a start
        // that has not delivered yet cannot land in a queue nothing will read.
        self.inbox.close();

        // A tracked root retires its own entries in every built-in broker
        // at task exit. Its slot also rejects delayed subscriptions. Other
        // actors and custom brokers still need the explicit cleanup message.
        let tracked = self.registration.is_some()
            && self
                .broker
                .outbox()
                .same_channel(self.runtime.0.broker.outbox());
        if !tracked && !self.broker.outbox().is_closed() {
            trace!(
                "Unsubscribing actor {} from all broker subscriptions.",
                self.id()
            );
            let unsubscription = RemoveAllSubscriptions {
                subscriber: self.handle.clone(),
            };
            self.broker.send(unsubscription).await;
        }

        // Nothing can be building a child by the time the inbox is drained.
        // Every start task has either delivered its child or, finding the inbox
        // closed just above, stopped it. Without this the drain would be racing
        // a writer, and a report that landed after it would take the only handle
        // to a running actor down with the queue.
        debug_assert!(
            self.inbox.is_closed(),
            "the inbox must be closed first, or a start delivering into it can never finish"
        );
        if let Some(start_tasks) = self.start_tasks.get() {
            await_start_tasks(start_tasks, self.id()).await;
        }

        // A start that *did* deliver, just before the loop exited, is sitting in
        // the closed inbox right now holding a running child. Nobody is adding
        // to that queue any more, so what is in it is all there will be.
        let late_arrivals = self.take_late_started_children();

        // Ahead of the stops, so that no name outlives the mailbox it points at.
        // A cascading shutdown never reaches the terminal-state sweep — the
        // registry is already `shutting_down`, so every termination reads as
        // expected and no slot reaches `Down` — and without this a supervisor
        // that stops inside a still-running system leaves its children's names
        // pointing at dead mailboxes.
        #[cfg(feature = "ipc")]
        self.forget_children_ipc_names();

        let children = self.shutdown_child_handles(late_arrivals);
        if !children.is_empty() {
            // Only a parent needs space for concurrent child shutdown.
            Box::pin(terminate_children(children, self.id())).await;
        }
        run_lifecycle_hook!(self, after_stop, "after_stop");
    }
}

/// Waits out the start tasks a supervisor still has in flight.
///
/// This is what makes the inbox drain that follows it sound rather than merely
/// likely. A start task ends in one of two states — it delivered its child, or
/// it found nobody to deliver to and stopped the child itself — and only once
/// every task has reached one of them is it true that no further report can
/// arrive. Draining a queue somebody may still be writing to would leave
/// exactly the gap this closes.
///
/// **The inbox must already be closed.** That is what turns a delivery waiting
/// for capacity into a failed one; waiting first would mean waiting on tasks
/// that are waiting on this actor.
///
/// Waiting is possible at all only because start tasks are tracked separately
/// from the actor's own message loop. `wait()` completes when the tracker is
/// closed and empty, and this runs *inside* the loop's task — on the handle's
/// tracker it would be waiting for itself.
///
/// Bounded by the shutdown deadline, like every other wait on the way down. A
/// start that overruns it is not abandoned: that task still holds its child and
/// still stops it once it finds the inbox closed. What is lost is only this
/// actor's chance to stop it first.
///
/// A standalone async function for the same reason [`terminate_children`] is
/// one: an `async fn(&self)` on the actor yields a future holding `&Self`, which
/// is `Send` only if the user's model is `Sync`. `TaskTracker` and `Ern` are
/// both `Sync`, so borrowing them individually costs nothing.
async fn await_start_tasks(start_tasks: &TaskTracker, actor: &acton_ern::Ern) {
    start_tasks.close();
    if start_tasks.is_empty() {
        return;
    }

    let deadline = Duration::from_millis(CONFIG.timeouts.actor_shutdown);
    trace!(
        "Actor {actor} is waiting for {} in-flight child start(s)",
        start_tasks.len()
    );

    if crate::runtime::time::timeout(deadline, start_tasks.wait())
        .await
        .is_err()
    {
        error!(
            "Actor {actor} stopped with {} child start(s) still in flight after {} ms; each remaining task stops its own child",
            start_tasks.len(),
            CONFIG.timeouts.actor_shutdown
        );
    }
}

/// The loop itself only produces these four reasons. A panic is caught at
/// the task boundary, so a draining actor need not reserve space for a panic
/// message across each turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopExit {
    Normal,
    ParentShutdown,
    Escalated,
    InboxClosed,
}

impl From<LoopExit> for TerminationReason {
    fn from(exit: LoopExit) -> Self {
        match exit {
            LoopExit::Normal => Self::Normal,
            LoopExit::ParentShutdown => Self::ParentShutdown,
            LoopExit::Escalated => Self::Escalated,
            LoopExit::InboxClosed => Self::InboxClosed,
        }
    }
}

/// The termination reason a graceful stop signal calls for, or `None` if this
/// message is not a stop signal at all.
///
/// The one place the two stops are told apart. A cascade is the framework
/// stopping a child because the supervisor above it is going away, which
/// [`RestartPolicy::should_restart`](crate::actor::RestartPolicy::should_restart)
/// never warrants a restart from; a `SystemSignal::Terminate` is someone calling
/// `stop()`, which a `Permanent` child legitimately is restarted from. Recording
/// `Normal` for both is what would make a supervisor restart the very children
/// it is shutting down.
///
/// Pure, and takes `&dyn Any` rather than an envelope, so the mapping can be
/// tested without a running actor.
fn graceful_stop_reason(type_id: TypeId, message: &dyn Any) -> Option<LoopExit> {
    if type_id == TypeId::of::<CascadeTerminate>() {
        return Some(LoopExit::ParentShutdown);
    }

    match message.downcast_ref::<SystemSignal>() {
        Some(SystemSignal::Terminate) => Some(LoopExit::Normal),
        _ => None,
    }
}

/// Result of attempting to stop a single child actor.
enum ChildStopResult {
    /// Child stopped successfully
    Success,
    /// Child stop returned an error
    Error { child_id: String, error: String },
    /// Child stop timed out
    Timeout { child_id: String },
}

/// Terminates the given child actors concurrently.
///
/// Takes an owned list rather than reading it from a handle, because the set of
/// children to stop is the union of two views that can disagree — see
/// `ManagedActor::shutdown_child_handles`.
///
/// This is a standalone async function to avoid the `&mut self` / `&self` async borrow
/// checker constraints that would require `State: Sync`.
///
/// Timeout and error results are aggregated to avoid log flooding when many children
/// fail simultaneously.
#[instrument(skip(children))]
async fn terminate_children(children: Vec<crate::common::ActorHandle>, actor_id: &acton_ern::Ern) {
    use crate::runtime::time::timeout;
    use std::time::Duration;

    trace!("Terminating children for actor: {}", actor_id);

    let timeout_ms = CONFIG.timeouts.actor_shutdown;

    let stop_futures = children.into_iter().map(|child_handle| {
        async move {
            trace!("Sending stop signal to child: {}", child_handle.id());
            // Not `stop()`: this is a cascade, so the child must record
            // `ParentShutdown` rather than `Normal`. Otherwise a `Permanent`
            // child reads as a normal termination worth restarting, and a
            // supervisor shutting down restarts the children it is stopping.
            let stop_res = timeout(
                Duration::from_millis(timeout_ms),
                child_handle.stop_for_parent_shutdown(),
            )
            .await;
            match stop_res {
                Ok(Ok(())) => {
                    trace!(
                        "Stop signal sent to and child {} shut down successfully.",
                        child_handle.id()
                    );
                    ChildStopResult::Success
                }
                Ok(Err(e)) => {
                    trace!(
                        "Stop signal to child {} returned error: {:?}",
                        child_handle.id(),
                        e
                    );
                    ChildStopResult::Error {
                        child_id: child_handle.id().to_string(),
                        error: format!("{e:?}"),
                    }
                }
                Err(_) => {
                    trace!(
                        "Shutdown timeout for child {} after {} ms",
                        child_handle.id(),
                        timeout_ms
                    );
                    ChildStopResult::Timeout {
                        child_id: child_handle.id().to_string(),
                    }
                }
            }
        }
    });

    let results = join_all(stop_futures).await;

    // Aggregate and log failures
    let mut timeout_children: Vec<&str> = Vec::new();
    let mut error_children: Vec<(&str, &str)> = Vec::new();

    for result in &results {
        match result {
            ChildStopResult::Success => {}
            ChildStopResult::Timeout { child_id } => {
                timeout_children.push(child_id);
            }
            ChildStopResult::Error { child_id, error } => {
                error_children.push((child_id, error));
            }
        }
    }

    if !timeout_children.is_empty() {
        tracing::error!(
            "Shutdown timeout ({} ms) for {} child(ren) of actor {}: [{}]",
            timeout_ms,
            timeout_children.len(),
            actor_id,
            timeout_children.join(", ")
        );
    }

    if !error_children.is_empty() {
        tracing::error!(
            "Shutdown errors for {} child(ren) of actor {}: [{}]",
            error_children.len(),
            actor_id,
            error_children
                .iter()
                .map(|(id, err)| format!("{id}: {err}"))
                .collect::<Vec<_>>()
                .join("; ")
        );
    }

    trace!("All children stopped for actor: {}.", actor_id);
}

/// Returns the user's message type while retaining private IPC context in the envelope.
fn dispatch_message_type(message: &dyn crate::traits::ActonMessage) -> TypeId {
    dispatch_message_payload(message).type_id()
}

/// Borrows the user payload without discarding trusted routing context.
fn dispatch_message_payload(
    message: &dyn crate::traits::ActonMessage,
) -> &dyn crate::traits::ActonMessage {
    #[cfg(feature = "ipc")]
    let message = crate::common::ipc::security::message_payload(message);
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn a_leaf_can_stop_without_allocating_a_supervision_registry() {
        let mut runtime = crate::common::ActorRuntime::default();
        let mut leaf: ManagedActor<Started, ()> = runtime.new_actor::<()>().into();
        assert!(!leaf.supervision.has_registry());
        leaf.shutdown_cleanup().await;
        assert!(leaf.inbox.is_closed());
        assert!(!leaf.supervision.has_registry());
    }

    /// A cascade is the one thing that must never read as restartable.
    #[test]
    fn a_cascade_terminate_maps_to_parent_shutdown() {
        let signal: &dyn Any = &CascadeTerminate;
        assert_eq!(
            graceful_stop_reason(TypeId::of::<CascadeTerminate>(), signal).map(Into::into),
            Some(TerminationReason::ParentShutdown)
        );
    }

    /// The regression guard: an ordinary `stop()` stays restartable.
    #[test]
    fn a_terminate_signal_maps_to_normal() {
        let signal: &dyn Any = &SystemSignal::Terminate;
        assert_eq!(
            graceful_stop_reason(TypeId::of::<SystemSignal>(), signal).map(Into::into),
            Some(TerminationReason::Normal)
        );
    }

    /// Anything else is not a stop signal and must not end the message loop.
    #[test]
    fn an_unrelated_message_is_not_a_stop_signal() {
        let message: &dyn Any = &42_u32;
        assert_eq!(graceful_stop_reason(TypeId::of::<u32>(), message), None);
    }
}

//! The hosted scheduler tracks readiness. The portable executor accounts for each event,
//! flushes pending work and carries the stop reason through a graceful drain.

use crate::runtime::time::{sleep_until, Duration, Instant};
#[cfg(feature = "catch-handler-panics")]
use futures_util::FutureExt;
use std::any::TypeId;
use std::fmt::Debug;
use std::future::{poll_fn, Future};
use std::pin::{pin, Pin};
use std::sync::Arc;
use std::task::Poll;

use crate::runtime::sync::WaitForCancellationFutureOwned;
use acton_executor::{Driver, Turn};
use tracing::trace;

use super::super::behavior::Handlers;
use super::pending::Pending;
use super::reads::Reads;
use super::LoopExit;
use super::{dispatch_message_payload, graceful_stop_reason, Started};
#[cfg(feature = "catch-handler-panics")]
use super::{log_lifecycle_panic, AssertUnwindSafe};
use crate::actor::{ActorRole, ManagedActor, TerminationReason};
use crate::common::config::CONFIG;
use crate::common::Envelope;
use crate::message::{
    BrokerRequestEnvelope, ChildTerminated, RegisterSupervisedChild, RestartDue,
    SupervisedChildStarted, UnregisterSupervisedChild,
};

enum Interrupt {
    Cancelled,
    Flush,
    Closed,
}

struct ManagedDriver<'a, Model: Default + Send + Debug + 'static, R: ActorRole> {
    actor: &'a mut ManagedActor<Started, Model, R>,
    handlers: &'a Handlers<Model, R>,
    /// Read-only work in flight. Most actors never have any, so the set is
    /// made by the first one that does.
    reads: Option<Box<Reads>>,
    /// Only actors with asynchronous read handlers track the flush clock.
    last_flush: Option<Instant>,
    cancelled: WaitForCancellationFutureOwned,
}

pub(super) async fn run<Model: Default + Send + Debug + 'static, R: ActorRole>(
    actor: &mut ManagedActor<Started, Model, R>,
) -> TerminationReason {
    let Some(token) = actor.cancellation_token.clone() else {
        panic!("ManagedActor in Started state must always have a cancellation_token");
    };
    let budget = actor.turn_budget();
    // Held for the whole loop, because handling a message borrows the actor.
    let handlers = Arc::clone(&actor.handlers);
    let mut driver = ManagedDriver {
        actor,
        handlers: &handlers,
        reads: None,
        last_flush: handlers.may_queue_reads().then(Instant::now),
        cancelled: token.cancelled_owned(),
    };
    acton_executor::run(&mut driver, budget).await.into()
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> Driver for ManagedDriver<'_, Model, R> {
    type Exit = LoopExit;

    #[inline]
    async fn turn(&mut self) -> Turn<Self::Exit> {
        // A handler may have registered a child and no more mail may arrive.
        // Launch before waiting, also after private supervision messages.
        if self.actor.supervision.has_pending_starts() {
            self.actor.launch_pending_starts();
        }

        let mut envelope = match self.receive().await {
            Ok(message) => message,
            Err(Interrupt::Cancelled) => {
                trace!(
                    "Forceful cancellation triggered for actor: {}",
                    self.actor.id()
                );
                return Turn::Stop(self.actor.cancellation_reason());
            }
            Err(Interrupt::Flush) => return Turn::Flush,
            Err(Interrupt::Closed) => return Turn::Closed(LoopExit::InboxClosed),
        };

        let Some(type_id) = delivery_type(&mut envelope) else {
            return Turn::Continue;
        };
        let reactor = self.handlers.reactor(type_id);
        // Only ChildTerminated can have both a user handler and an
        // internal restart decision. Other supervision notices are private.
        if (reactor.is_none() || type_id == TypeId::of::<ChildTerminated>())
            && self.handle_supervision(type_id, &envelope)
        {
            return Turn::Continue;
        }

        if let Some(reactor) = reactor {
            let writes = reactor.is_mutable();
            if writes && self.last_flush.is_some() {
                self.flush().await;
            }
            // A caller may have lost access while previous reads finished.
            #[cfg(feature = "ipc")]
            if writes && revoked(&envelope) {
                return Turn::Continue;
            }
            if let Some(pending) = Pending::start(self.actor, reactor, type_id, envelope) {
                if writes {
                    if let Some(failure) = pending.await.failure(self.actor.id()) {
                        // Keep recovery off the common path.
                        Box::pin(self.actor.handle_fallible_error(failure)).await;
                    }
                } else {
                    let reads = self.reads.get_or_insert_default();
                    if reads.push(pending) >= CONFIG.limits.concurrent_handlers_high_water_mark {
                        return Turn::Flush;
                    }
                    if reads.deadline.is_none() {
                        let last = self.last_flush.expect("an asynchronous read handler");
                        let wait = Duration::from_millis(CONFIG.timeouts.read_only_handler_flush);
                        reads.deadline = Some(sleep_until(last + wait));
                    }
                }
            }
        } else if let Some(reason) = graceful_stop_reason(
            type_id,
            dispatch_message_payload(envelope.message.as_ref()).as_any(),
        ) {
            return Turn::Drain(reason);
        } else {
            trace!(
                "No handler found for message type {type_id:?} for actor {}",
                self.actor.id()
            );
        }
        Turn::Continue
    }

    async fn yield_now(&mut self) {
        // Requeue at the tail so other ready tasks can make progress.
        crate::runtime::task::yield_now().await;
    }

    async fn flush(&mut self) {
        if let Some(reads) = &mut self.reads {
            if !reads.is_empty() {
                // Recovery has exclusive access only after all reads finish.
                for failure in reads.drain(self.actor.id()).await {
                    Box::pin(self.actor.handle_fallible_error(failure)).await;
                }
            }
            reads.deadline = None;
        }
        if let Some(last_flush) = &mut self.last_flush {
            *last_flush = Instant::now();
        }
    }

    async fn close(&mut self, reason: &Self::Exit) {
        trace!(
            "Stop signal ({reason:?}) received for actor: {}. Closing inbox.",
            self.actor.id()
        );
        run_lifecycle_hook!(self.actor, before_stop, "before_stop");
        // Keep receiving what was accepted before the close. The executor
        // returns this reason at EOF unless a forceful shutdown intervenes.
        self.actor.inbox.close();
    }
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> ManagedActor<Started, Model, R> {
    /// Why this actor's token was cancelled.
    ///
    /// A supervisor cancels its own token when it gives up on a child. Any
    /// other cancellation comes from above, and one that ends the whole
    /// runtime counts even if this actor gave up as well: nothing may be
    /// started again then.
    fn cancellation_reason(&self) -> LoopExit {
        let runtime_ended = self.runtime.0.cancellation_token.is_cancelled();
        if self.supervision.has_given_up() && !runtime_ended {
            LoopExit::Escalated
        } else {
            LoopExit::ParentShutdown
        }
    }
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> ManagedDriver<'_, Model, R> {
    /// Preserve cancellation, flush and mail priority, in that order. The
    /// atomic flag suffices while mail is ready. Register a cancellation
    /// waker only when parking. Registration rechecks the flag under lock.
    async fn receive(&mut self) -> Result<Envelope, Interrupt> {
        let token = self
            .actor
            .cancellation_token
            .as_ref()
            .expect("started actor");
        let mut cancelled = Pin::new(&mut self.cancelled);
        let reads = &mut self.reads;
        let mut receive = pin!(self.actor.inbox.recv());
        poll_fn(|cx| {
            if token.is_cancelled() {
                return Poll::Ready(Err(Interrupt::Cancelled));
            }
            if reads
                .as_mut()
                .and_then(|r| r.deadline.as_mut())
                .is_some_and(|due| Pin::new(due).poll(cx).is_ready())
            {
                return Poll::Ready(Err(Interrupt::Flush));
            }
            match receive.as_mut().poll(cx) {
                Poll::Ready(Some(envelope)) => Poll::Ready(Ok(envelope)),
                Poll::Ready(None) => Poll::Ready(Err(Interrupt::Closed)),
                Poll::Pending => {
                    if let Some(batch) = reads {
                        batch.park();
                    }
                    cancelled
                        .as_mut()
                        .poll(cx)
                        .map(|()| Err(Interrupt::Cancelled))
                }
            }
        })
        .await
    }

    /// Returns true for private notices. Public termination notices also go
    /// through user dispatch, after the restart decision is visible.
    fn handle_supervision(&mut self, type_id: TypeId, envelope: &Envelope) -> bool {
        let payload = || dispatch_message_payload(envelope.message.as_ref()).as_any();
        if type_id == TypeId::of::<RegisterSupervisedChild>() {
            if let Some(registration) = payload().downcast_ref() {
                self.actor.register_supervised_child(registration);
            }
        } else if type_id == TypeId::of::<SupervisedChildStarted>() {
            if let Some(started) = payload().downcast_ref() {
                self.actor.record_started_child(started);
            }
        } else if type_id == TypeId::of::<UnregisterSupervisedChild>() {
            if let Some(release) = payload().downcast_ref() {
                self.actor.unregister_supervised_child(release);
            }
        } else if type_id == TypeId::of::<RestartDue>() {
            if let Some(due) = payload().downcast_ref() {
                self.actor.record_restart_due(due);
            }
        } else {
            if type_id == TypeId::of::<ChildTerminated>() {
                if let Some(notice) = payload().downcast_ref() {
                    self.actor.record_child_terminated(notice);
                }
            }
            return false;
        }
        true
    }
}

/// Ordinary mail needs a single type lookup. Unwrap at most one broker
/// envelope and leave trusted IPC context attached to the delivery.
#[inline]
fn delivery_type(envelope: &mut Envelope) -> Option<TypeId> {
    let mut id = envelope.message.as_ref().type_id();
    if id == TypeId::of::<BrokerRequestEnvelope>() {
        let request = envelope
            .message
            .as_ref()
            .as_any()
            .downcast_ref::<BrokerRequestEnvelope>()?;
        envelope.message = crate::message::Payload::Shared(request.message.clone());
        id = envelope.message.as_ref().type_id();
    }
    #[cfg(feature = "ipc")]
    if let Some((payload, context)) =
        crate::common::ipc::security::routed_message(envelope.message.as_ref())
    {
        return (!context.is_revoked()).then(|| payload.type_id());
    }
    Some(id)
}

#[cfg(feature = "ipc")]
fn revoked(envelope: &Envelope) -> bool {
    use crate::common::ipc::security::{message_context, IpcConnectionContext};
    message_context(envelope.message.as_ref()).is_some_and(IpcConnectionContext::is_revoked)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Waker};

    use super::*;
    use crate::actor::{ActorConfig, Idle};
    use crate::message::SystemSignal;
    use crate::prelude::{ActorHandleInterface, ActorRuntime, Reply, TurnBudget};

    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn cancellation_wins_even_when_mail_is_already_ready() {
        let runtime = ActorRuntime::default();
        let mut idle = ManagedActor::<Idle, usize>::new(
            &runtime,
            &ActorConfig::new(acton_ern::Ern::default(), None),
        );
        idle.mutate_on_sync::<u8>(|actor, _| actor.model += 1);
        let sender = idle.handle().clone();
        sender.send(1_u8).await;
        sender.send(SystemSignal::Terminate).await;
        let mut actor: ManagedActor<Started, usize> = idle.into();
        actor.cancellation_token.as_ref().unwrap().cancel();
        assert_eq!(run(&mut actor).await, TerminationReason::ParentShutdown);
        assert_eq!(actor.model, 0);
    }

    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn cancellation_wakes_an_actor_parked_after_draining_ready_mail() {
        #[derive(Default)]
        struct WakeCount(AtomicUsize);

        impl std::task::Wake for WakeCount {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let runtime = ActorRuntime::default();
        let mut idle = ManagedActor::<Idle, usize>::new(
            &runtime,
            &ActorConfig::new(acton_ern::Ern::default(), None),
        );
        idle.mutate_on_sync::<u8>(|actor, _| actor.model += 1);
        idle.handle().send(1_u8).await;
        let mut actor: ManagedActor<Started, usize> = idle.into();
        let token = actor.cancellation_token.clone().unwrap();
        let wakes = Arc::new(WakeCount::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        {
            let mut task = pin!(run(&mut actor));
            assert!(task.as_mut().poll(&mut cx).is_pending());
            assert_eq!(wakes.0.load(Ordering::Relaxed), 0);
            token.cancel();
            assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
            assert_eq!(
                task.as_mut().poll(&mut cx),
                Poll::Ready(TerminationReason::ParentShutdown)
            );
        }
        assert_eq!(actor.model, 1);
    }

    // Poll the real driver against a pre-filled inbox. No thread timing or
    // specific scheduling order is needed to observe the boundaries.
    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn ignored_envelopes_and_the_stop_signal_count_toward_the_limit() {
        let budget = TurnBudget::new(2).unwrap();
        let config = ActorConfig::new_with_name("budget")
            .unwrap()
            .with_turn_budget(budget);
        let runtime = ActorRuntime::default();
        let mut idle = ManagedActor::<Idle, ()>::new(&runtime, &config);
        let count = Arc::new(AtomicUsize::new(0));
        let handled = count.clone();
        idle.mutate_on::<u32>(move |_, _| {
            handled.fetch_add(1, Ordering::Relaxed);
            Reply::ready()
        });

        let sender = idle.handle().clone();
        sender.send(0_u8).await;
        sender.send(1_u32).await;
        sender.send(2_u32).await;
        sender.send(SystemSignal::Terminate).await;
        sender.send(3_u32).await;
        let mut actor: ManagedActor<Started, ()> = idle.into();
        assert_eq!(actor.turn_budget(), budget);
        let mut task = pin!(run(&mut actor));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(task.as_mut().poll(&mut cx).is_pending());
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert!(task.as_mut().poll(&mut cx).is_pending());
        assert_eq!(count.load(Ordering::Relaxed), 2);
        assert!(sender.outbox().is_closed());
        assert_eq!(
            task.as_mut().poll(&mut cx),
            Poll::Ready(TerminationReason::Normal)
        );
        assert_eq!(count.load(Ordering::Relaxed), 3);
    }

    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn a_yield_between_a_read_and_a_write_preserves_the_read_barrier() {
        let config = ActorConfig::new_with_name("barrier")
            .unwrap()
            .with_turn_budget(TurnBudget::new(1).unwrap());
        let runtime = ActorRuntime::default();
        let mut idle = ManagedActor::<Idle, usize>::new(&runtime, &config);
        let reads_done = Arc::new(AtomicUsize::new(0));
        let finished = reads_done.clone();
        idle.act_on::<u8>(move |_, _| {
            let finished = finished.clone();
            Reply::pending(async move {
                crate::runtime::task::yield_now().await;
                finished.fetch_add(1, Ordering::Relaxed);
            })
        });
        idle.mutate_on::<u32>(move |actor, _| {
            actor.model = reads_done.load(Ordering::Relaxed);
            Reply::ready()
        });

        let sender = idle.handle().clone();
        sender.send(1_u8).await;
        sender.send(2_u8).await;
        sender.send(3_u32).await;
        sender.send(SystemSignal::Terminate).await;
        let mut actor: ManagedActor<Started, usize> = idle.into();
        assert_eq!(run(&mut actor).await, TerminationReason::Normal);
        assert_eq!(actor.model, 2);
    }

    #[acton_test::prelude::acton_test]
    async fn a_supervisor_that_gave_up_says_so_unless_the_whole_runtime_ends() {
        let runtime = ActorRuntime::default();
        let started = |gave_up: bool| {
            let mut actor: ManagedActor<Started, ()> = ManagedActor::<Idle, ()>::new(
                &runtime,
                &ActorConfig::new(acton_ern::Ern::default(), None),
            )
            .into();
            if gave_up {
                actor.supervision_mut().give_up();
            }
            actor
        };
        let cancel = |actor: &ManagedActor<Started, ()>| {
            actor.cancellation_token.as_ref().unwrap().cancel();
        };

        let mut tired = started(true);
        cancel(&tired);
        assert_eq!(run(&mut tired).await, TerminationReason::Escalated);

        let mut cancelled = started(false);
        cancel(&cancelled);
        let reason = run(&mut cancelled).await;
        assert_eq!(reason, TerminationReason::ParentShutdown);

        let mut both = started(true);
        runtime.0.cancellation_token.cancel();
        assert_eq!(run(&mut both).await, TerminationReason::ParentShutdown);
    }
}

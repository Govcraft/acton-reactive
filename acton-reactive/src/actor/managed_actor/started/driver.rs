//! The hosted scheduler tracks readiness. The portable executor accounts for each event,
//! flushes pending work and carries the stop reason through a graceful drain.

use crate::runtime::time::{sleep_until, Duration, Instant, Sleep};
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
use futures_util::stream::FuturesUnordered;
use tracing::trace;

use super::super::behavior::Handlers;
use super::Pending;
use super::{dispatch_message_payload, dispatch_message_type, graceful_stop_reason, Started};
#[cfg(feature = "catch-handler-panics")]
use super::{log_lifecycle_panic, AssertUnwindSafe};
use crate::actor::{ActorRole, ManagedActor, TerminationReason};
use crate::common::config::CONFIG;
use crate::common::Envelope;
use crate::message::{
    BrokerRequestEnvelope, ChildTerminated, RegisterSupervisedChild, RestartDue,
    SupervisedChildStarted, UnregisterSupervisedChild,
};

type Reads = FuturesUnordered<Pending>;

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
    reads: Option<Reads>,
    /// Only actors with asynchronous read handlers track the flush clock.
    last_flush: Option<Instant>,
    /// When that work is flushed at the latest, set while there is any. On
    /// the heap, as most actors never need it.
    flush_due: Option<Pin<Box<Sleep>>>,
    cancelled: Pin<&'a mut WaitForCancellationFutureOwned>,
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
        flush_due: None,
        cancelled: pin!(token.cancelled_owned()),
    };
    acton_executor::run(&mut driver, budget).await
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> Driver for ManagedDriver<'_, Model, R> {
    type Exit = TerminationReason;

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
            Err(Interrupt::Closed) => return Turn::Closed(TerminationReason::InboxClosed),
        };

        // Preserve the routing addresses when unwrapping a broker message.
        if let Some(request) = envelope
            .message
            .as_ref()
            .as_any()
            .downcast_ref::<BrokerRequestEnvelope>()
        {
            envelope.message = crate::message::Payload::Shared(request.message.clone());
        }
        #[cfg(feature = "ipc")]
        if revoked(&envelope) {
            return Turn::Continue;
        }
        let type_id = dispatch_message_type(envelope.message.as_ref());
        if self.handle_supervision(type_id, &envelope) {
            return Turn::Continue;
        }

        if let Some(reactor) = self.handlers.reactor(type_id) {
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
                    let reads = self.reads.get_or_insert_with(Reads::new);
                    reads.push(pending);
                    if reads.len() >= CONFIG.limits.concurrent_handlers_high_water_mark {
                        return Turn::Flush;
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
        if let Some(reads) = self.reads.as_mut().filter(|reads| !reads.is_empty()) {
            // On the heap, so that waiting for mail does not reserve room for it.
            Box::pin(self.actor.flush_read_only_handlers(reads)).await;
        }
        if let Some(last_flush) = &mut self.last_flush {
            *last_flush = Instant::now();
        }
        self.flush_due = None;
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
    fn cancellation_reason(&self) -> TerminationReason {
        let runtime_ended = self.runtime.0.cancellation_token.is_cancelled();
        if self.supervision.has_given_up() && !runtime_ended {
            TerminationReason::Escalated
        } else {
            TerminationReason::ParentShutdown
        }
    }
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> ManagedDriver<'_, Model, R> {
    /// Preserve cancellation, flush and mail priority, in that order. The
    /// atomic flag suffices while mail is ready. Register a cancellation
    /// waker only when parking. Registration rechecks the flag under lock.
    async fn receive(&mut self) -> Result<Envelope, Interrupt> {
        if let Some(last) = self.last_flush {
            if self.flush_due.is_none() && self.is_reading() {
                let wait = Duration::from_millis(CONFIG.timeouts.read_only_handler_flush);
                self.flush_due = Some(Box::pin(sleep_until(last + wait)));
            }
        }
        let token = self
            .actor
            .cancellation_token
            .as_ref()
            .expect("started actor");
        let cancelled = &mut self.cancelled;
        let deadline = &mut self.flush_due;
        let mut receive = pin!(self.actor.inbox.recv());
        poll_fn(|cx| {
            if token.is_cancelled() {
                return Poll::Ready(Err(Interrupt::Cancelled));
            }
            if deadline
                .as_mut()
                .is_some_and(|due| due.as_mut().poll(cx).is_ready())
            {
                return Poll::Ready(Err(Interrupt::Flush));
            }
            match receive.as_mut().poll(cx) {
                Poll::Ready(Some(envelope)) => Poll::Ready(Ok(envelope)),
                Poll::Ready(None) => Poll::Ready(Err(Interrupt::Closed)),
                Poll::Pending => cancelled
                    .as_mut()
                    .poll(cx)
                    .map(|()| Err(Interrupt::Cancelled)),
            }
        })
        .await
    }

    /// Whether read-only work is still in flight.
    fn is_reading(&self) -> bool {
        self.reads.as_ref().is_some_and(|reads| !reads.is_empty())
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

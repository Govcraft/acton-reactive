//! The actor invokes each handler exactly once. Only a handler that returns
//! a future needs to stay in the driver or the concurrent read set.
use std::any::TypeId;
use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

#[cfg(feature = "catch-handler-panics")]
use std::panic::{catch_unwind, AssertUnwindSafe};

#[cfg(feature = "catch-handler-panics")]
use super::log_handler_panic;
use super::{ActorRole, ManagedActor, Started};
use crate::common::{Envelope, FutureBox, FutureBoxResult, ReactorItem};
use crate::message::MessageAddress;

enum Work {
    Infallible {
        future: FutureBox,
        // Keep an unanswered mutable request open until the handler
        // finishes, even when it did not capture its reply address.
        _reply: Option<MessageAddress>,
    },
    Fallible {
        future: FutureBoxResult,
        // Recovery sees the original message and routing context.
        envelope: Option<Envelope>,
    },
}

pub(super) struct Pending {
    message: TypeId,
    work: Work,
}

pub(super) struct Failure {
    pub(super) envelope: Envelope,
    pub(super) message: TypeId,
    pub(super) error_type: TypeId,
    pub(super) error: Box<dyn std::error::Error + Send + Sync>,
}

pub(super) enum Completion {
    Done,
    Failed(Failure),
    #[cfg(feature = "catch-handler-panics")]
    Panicked(TypeId, Box<dyn std::any::Any + Send>),
}

impl Completion {
    /// The driver already owns the actor's name. Look it up on failure
    /// instead of cloning it for every concurrent read.
    pub(super) fn failure(self, actor: &acton_ern::Ern) -> Option<Failure> {
        #[cfg(not(feature = "catch-handler-panics"))]
        let _ = actor;
        match self {
            Self::Done => None,
            Self::Failed(failure) => Some(failure),
            #[cfg(feature = "catch-handler-panics")]
            Self::Panicked(message, payload) => {
                log_handler_panic(
                    actor,
                    message,
                    &payload,
                    "Panic while polling message handler",
                );
                None
            }
        }
    }
}

impl Pending {
    #[cfg(test)]
    pub(super) fn read(message: TypeId, future: FutureBox) -> Self {
        Self {
            message,
            work: Work::Infallible {
                future,
                _reply: None,
            },
        }
    }

    /// Catch a panic during invocation separately from a panic during a poll.
    /// This also covers synchronous handlers, which never enter the read set.
    pub(super) fn start<Model: Default + Send + Debug + 'static, R: ActorRole>(
        actor: &mut ManagedActor<Started, Model, R>,
        reactor: &ReactorItem<Model, R>,
        message: TypeId,
        mut envelope: Envelope,
    ) -> Option<Self> {
        let invoke = || match reactor {
            ReactorItem::MutableSync(handler) => {
                handler(actor, envelope);
                None
            }
            ReactorItem::ReadOnlySync(handler) => {
                handler(actor, envelope);
                None
            }
            ReactorItem::Mutable(handler) => Some(Work::Infallible {
                _reply: envelope.reply_to.clone(),
                future: handler(actor, envelope),
            }),
            ReactorItem::ReadOnly(handler) => Some(Work::Infallible {
                future: handler(actor, envelope),
                _reply: None,
            }),
            ReactorItem::MutableFallible(handler) => Some(Work::Fallible {
                future: handler(actor, &mut envelope),
                envelope: Some(envelope),
            }),
            ReactorItem::ReadOnlyFallible(handler) => Some(Work::Fallible {
                future: handler(actor, &mut envelope),
                envelope: Some(envelope),
            }),
        };
        #[cfg(feature = "catch-handler-panics")]
        let work = match catch_unwind(AssertUnwindSafe(invoke)) {
            Ok(work) => work?,
            Err(payload) => {
                log_handler_panic(
                    actor.id(),
                    message,
                    &payload,
                    "Panic invoking message handler",
                );
                return None;
            }
        };
        #[cfg(not(feature = "catch-handler-panics"))]
        let work = invoke()?;
        Some(Self { message, work })
    }

    fn poll_handler(&mut self, cx: &mut Context<'_>) -> Poll<Completion> {
        match &mut self.work {
            Work::Infallible { future, .. } => future.as_mut().poll(cx).map(|()| Completion::Done),
            Work::Fallible { future, envelope } => {
                future.as_mut().poll(cx).map(|result| match result {
                    Ok(_) => Completion::Done,
                    Err((error, error_type)) => Completion::Failed(Failure {
                        envelope: envelope.take().expect("polled a completed handler"),
                        message: self.message,
                        error_type,
                        error,
                    }),
                })
            }
        }
    }
}

// The user's future is already pinned and boxed. Storing Pending directly in
// the read batch avoids a second boxed future for every read.
impl Future for Pending {
    type Output = Completion;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Completion> {
        #[cfg(feature = "catch-handler-panics")]
        {
            catch_unwind(AssertUnwindSafe(|| self.poll_handler(cx)))
                .unwrap_or_else(|panic| Poll::Ready(Completion::Panicked(self.message, panic)))
        }
        #[cfg(not(feature = "catch-handler-panics"))]
        self.poll_handler(cx)
    }
}

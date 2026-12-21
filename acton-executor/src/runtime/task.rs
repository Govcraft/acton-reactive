//! Independently scheduled work and its result.

use core::future::{poll_fn, Future};
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use super::pool::Ticket;
pub use super::tracker::TaskTracker;

/// A task that ended without returning its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinError {
    /// The task was aborted, or its executor shut down.
    Cancelled,
    /// The task unwound during a poll or cleanup.
    Panicked,
}

impl JoinError {
    /// Whether the executor cancelled the task.
    pub const fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    /// Whether the task panicked.
    pub const fn is_panic(&self) -> bool {
        matches!(self, Self::Panicked)
    }
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "task cancelled",
            Self::Panicked => "task panicked",
        })
    }
}

impl std::error::Error for JoinError {}

// There is only one joiner. A detached task holds a weak reference so
// dropping the handle immediately releases its waker and any stored output.
enum Outcome<T> {
    Pending(Option<Waker>),
    Finished(Result<T, JoinError>),
    Taken,
}

type Completion<T> = Mutex<Outcome<T>>;

/// Await the outcome, or drop the handle to detach the task.
///
/// Calling [`Self::abort`] requests cancellation at the next scheduling
/// opportunity. It cannot preempt an active poll. A task that finishes
/// during that poll can still return its output.
pub struct JoinHandle<T> {
    ticket: Arc<Ticket>,
    outcome: Arc<Completion<T>>,
}

impl<T> fmt::Debug for JoinHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinHandle")
            .field("finished", &self.is_finished())
            .finish_non_exhaustive()
    }
}

impl<T> JoinHandle<T> {
    /// Requests cancellation. Await the handle to wait for destruction.
    pub fn abort(&self) {
        self.ticket.abort();
    }

    /// Whether the future has been dropped after completion or cancellation.
    pub fn is_finished(&self) -> bool {
        !matches!(
            *self.outcome.lock().unwrap_or_else(PoisonError::into_inner),
            Outcome::Pending(_)
        )
    }
}

impl<T> Future for JoinHandle<T> {
    type Output = Result<T, JoinError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // Cloning, dropping or invoking a foreign waker can reenter the runtime.
        let wake = cx.waker().clone();
        let mut state = self.outcome.lock().unwrap_or_else(PoisonError::into_inner);
        if let Outcome::Pending(waiter) = &mut *state {
            let previous = waiter.replace(wake);
            drop(state);
            drop(previous);
            super::hint_handoff();
            Poll::Pending
        } else if let Outcome::Finished(result) = core::mem::replace(&mut *state, Outcome::Taken) {
            Poll::Ready(result)
        } else {
            drop(state);
            panic!("polled a completed join handle")
        }
    }
}

pub(super) trait Runnable: Send {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()>;
    fn finish(self: Box<Self>, outcome: Result<(), JoinError>);
}

struct Owned<F: Future> {
    future: Pin<Box<F>>,
    output: Option<F::Output>,
    reply: Weak<Completion<F::Output>>,
}

impl<F> Runnable for Owned<F>
where
    F: Future + Send,
    F::Output: Send,
{
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        self.output = Some(core::task::ready!(self.future.as_mut().poll(cx)));
        Poll::Ready(())
    }

    fn finish(self: Box<Self>, outcome: Result<(), JoinError>) {
        let Self {
            future,
            output,
            reply,
        } = *self;
        let result = if catch_unwind(AssertUnwindSafe(|| drop(future))).is_ok() {
            outcome.and_then(|()| output.ok_or(JoinError::Cancelled))
        } else {
            Err(JoinError::Panicked)
        };
        if let Some(reply) = reply.upgrade() {
            let previous = {
                let mut state = reply.lock().unwrap_or_else(PoisonError::into_inner);
                core::mem::replace(&mut *state, Outcome::Finished(result))
            };
            if let Outcome::Pending(Some(wake)) = previous {
                super::hint_handoff();
                wake.wake();
            }
        }
    }
}

pub(super) fn prepare<F>(
    ticket: Arc<Ticket>,
    future: F,
) -> (Box<dyn Runnable>, JoinHandle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let outcome = Arc::new(Mutex::new(Outcome::Pending(None)));
    let task = Owned {
        future: Box::pin(future),
        output: None,
        reply: Arc::downgrade(&outcome),
    };
    let handle = JoinHandle { ticket, outcome };
    (Box::new(task), handle)
}

/// Yields the current turn. A runnable peer can take the next turn.
pub async fn yield_now() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await;
}

/// Runs a synchronous operation on a separate shared pool. Once a call
/// starts it must return on its own, even if the join handle is cancelled.
///
/// A target without threads has no separate pool. The operation then runs
/// as a task on the caller's runtime and holds its driving thread until
/// it returns.
pub fn spawn_blocking<F, T>(operation: F) -> JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    static BLOCKING: std::sync::LazyLock<super::Runtime> = std::sync::LazyLock::new(|| {
        super::Builder::new_multi_thread()
            .thread_name("acton-blocking")
            .build()
            .unwrap_or_else(|e| panic!("cannot start blocking workers: {e}"))
    });
    if super::THREADS {
        BLOCKING.spawn(async move { operation() })
    } else {
        super::spawn(async move { operation() })
    }
}

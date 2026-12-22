//! Independently scheduled work and its result.

use core::cell::Cell;
use core::future::{poll_fn, Future};
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use futures_task::{waker_ref, ArcWake};
use pin_project_lite::pin_project;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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

// A task has one joiner. Once it is gone, stale task wakers must not
// keep its waiter or the result alive.
enum Outcome<T> {
    Pending(Option<Waker>),
    Finished(Result<T, JoinError>),
    Taken,
}

struct Completion<T> {
    ticket: Ticket,
    outcome: Mutex<Outcome<T>>,
}

impl<T> Completion<T> {
    fn lock(&self) -> MutexGuard<'_, Outcome<T>> {
        self.outcome.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

// Only this thread can observe this marker. The task holds its Completion
// through the poll, so its address uniquely identifies the active job.
// A cross-thread wake still goes through the pool.
thread_local! {
    static POLLING: Cell<(*const (), bool)> = const { Cell::new((core::ptr::null(), false)) };
}

struct PollScope((*const (), bool));

impl Drop for PollScope {
    fn drop(&mut self) {
        POLLING.set(self.0);
    }
}

impl<T: Send> ArcWake for Completion<T> {
    fn wake_by_ref(task: &Arc<Self>) {
        let id = Arc::as_ptr(task).cast();
        if POLLING.get().0 == id {
            POLLING.set((id, true));
            return;
        }
        task.ticket.notify(false);
    }
}

/// Await the outcome, or drop the handle to detach the task.
///
/// Calling [`Self::abort`] requests cancellation at the next scheduling
/// opportunity. It cannot preempt an active poll. A task that finishes
/// during that poll can still return its output.
pub struct JoinHandle<T>(Option<Arc<Completion<T>>>);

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
        if let Some(task) = &self.0 {
            task.ticket.notify(true);
        }
    }

    /// Whether the future has been dropped after completion or cancellation.
    pub fn is_finished(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|task| !matches!(*task.lock(), Outcome::Pending(_)))
    }
}

impl<T> Drop for JoinHandle<T> {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            // A detached task can still run. Release foreign wakers and
            // any unclaimed result outside the mutex.
            let old = core::mem::replace(&mut *task.lock(), Outcome::Taken);
            drop(old);
        }
    }
}

impl<T> Future for JoinHandle<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // Cloning, dropping or invoking a foreign waker can reenter the runtime.
        let wake = cx.waker().clone();
        let task = self.0.as_ref().expect("polled a completed join handle");
        let mut state = task.lock();
        if let Outcome::Pending(waiter) = &mut *state {
            let previous = waiter.replace(wake);
            drop(state);
            drop(previous);
            super::hint_handoff();
            Poll::Pending
        } else if let Outcome::Finished(result) = core::mem::replace(&mut *state, Outcome::Taken) {
            drop(state);
            self.0 = None;
            Poll::Ready(result)
        } else {
            drop(state);
            panic!("polled a completed join handle")
        }
    }
}

trait Runnable: Send {
    fn ticket(&self) -> &Ticket;
    fn poll(self: Pin<&mut Self>, notified: &mut bool) -> Poll<()>;
    fn finish(self: Pin<Box<Self>>, outcome: Result<(), JoinError>) -> Option<Waker>;
}

pin_project! {
    // Pin the whole job once. The output and join state can be taken
    // independently while the future stays in place through destruction.
    struct Owned<F: Future> {
        #[pin]
        future: F,
        output: Option<F::Output>,
        reply: Option<Arc<Completion<F::Output>>>,
    }
}

impl<F> Runnable for Owned<F>
where
    F: Future + Send,
    F::Output: Send + 'static,
{
    fn ticket(&self) -> &Ticket {
        &self
            .reply
            .as_ref()
            .expect("a parked task has join state")
            .ticket
    }

    fn poll(self: Pin<&mut Self>, notified: &mut bool) -> Poll<()> {
        let this = self.project();
        let task = this.reply.as_ref().expect("a running task has join state");
        // The task already owns the strong reference for this poll. Only
        // a future that saves a clone needs another reference of its own.
        let waker = waker_ref(task);
        let id = Arc::as_ptr(task).cast();
        let _scope = PollScope(POLLING.replace((id, false)));
        match this.future.poll(&mut Context::from_waker(&waker)) {
            Poll::Pending => {
                *notified = POLLING.get().1;
                Poll::Pending
            }
            Poll::Ready(value) => {
                *this.output = Some(value);
                Poll::Ready(())
            }
        }
    }

    fn finish(mut self: Pin<Box<Self>>, outcome: Result<(), JoinError>) -> Option<Waker> {
        let this = self.as_mut().project();
        let output = this.output.take();
        let reply = this.reply.take()?;
        let result = if catch_unwind(AssertUnwindSafe(|| drop(self))).is_ok() {
            outcome.and_then(|()| output.ok_or(JoinError::Cancelled))
        } else {
            Err(JoinError::Panicked)
        };
        let mut state = reply.lock();
        if let Outcome::Pending(waiter) = &mut *state {
            let wake = waiter.take();
            *state = Outcome::Finished(result);
            wake
        } else {
            None
        }
    }
}

pub(super) struct Job {
    future: Pin<Box<dyn Runnable>>,
}

impl Job {
    pub(super) fn ticket(&self) -> &Ticket {
        self.future.ticket()
    }

    pub(super) fn poll(&mut self, notified: &mut bool) -> Poll<()> {
        self.future.as_mut().poll(notified)
    }

    pub(super) fn finish(self, result: Result<(), JoinError>) {
        // Dropping an unclaimed output or waking a foreign joiner can panic.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if let Some(waiter) = self.future.finish(result) {
                super::hint_handoff();
                waiter.wake();
            }
        }));
    }
}

pub(super) fn prepare<F>(ticket: Ticket, future: F) -> (Job, JoinHandle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let task = Arc::new(Completion {
        ticket,
        outcome: Mutex::new(Outcome::Pending(None)),
    });
    let job = Job {
        future: Box::pin(Owned {
            future,
            output: None,
            reply: Some(task.clone()),
        }),
    };
    (job, JoinHandle(Some(task)))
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

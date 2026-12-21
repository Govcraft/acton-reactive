//! A standalone, single-threaded scheduler for independently woken futures.
//!
//! Wakers can cross threads. Task ownership and polling stay with one runner.
//! Each tick scans at most the fixed number of slots and polls at most one
//! ready future. The scheduler never scans the contents of a pending future.

mod signal;
mod task;

use core::{
    error::Error,
    fmt,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use signal::{AtomicBool, Ordering, Signal};
use task::Runnable;

pub use signal::Parker;
pub use task::Task;

/// Static wake storage for up to `N` concurrent tasks.
///
/// Only wake signals have static lifetime. Futures, outputs and the runner
/// can live on the stack. One [`Runner`] may use these slots at a time.
/// A waker retained after cancellation can at most request a spurious poll
/// of a later occupant. It never contains a reference to a future.
///
/// ```
/// use acton_executor::{Scheduler, Task};
/// use core::pin::pin;
///
/// static SCHEDULER: Scheduler<2> = Scheduler::new();
/// let mut first = pin!(Task::new(async { 40 }));
/// let mut second = pin!(Task::new(async { 2 }));
/// {
///     let mut runner = SCHEDULER.try_start().unwrap();
///     runner.spawn(first.as_mut()).unwrap();
///     runner.spawn(second.as_mut()).unwrap();
///     runner.run().unwrap();
/// }
/// assert_eq!(first.as_mut().take_output().unwrap() + second.as_mut().take_output().unwrap(), 42);
/// ```
pub struct Scheduler<const N: usize> {
    claimed: AtomicBool,
    signals: [Signal; N],
}

impl<const N: usize> Scheduler<N> {
    /// Creates an event-driven scheduler. Capacity must be positive.
    ///
    /// Without a [`Parker`], [`Runner::run`] returns [`Idle`] if all remaining
    /// tasks are waiting for external events. The runner is still usable.
    pub const fn new() -> Self {
        assert!(N > 0, "a scheduler needs at least one task slot");
        Self {
            claimed: AtomicBool::new(false),
            signals: [const { Signal::new(None) }; N],
        }
    }

    /// Creates a scheduler that can sleep until an interrupt or thread wakes it.
    pub const fn with_parker(parker: &'static dyn Parker) -> Self {
        let mut scheduler = Self::new();
        let mut index = 0;
        while index < N {
            scheduler.signals[index].parker = Some(parker);
            index += 1;
        }
        scheduler
    }

    /// Claims the scheduler until the runner is dropped.
    pub fn try_start<'tasks>(&'static self) -> Result<Runner<'tasks, N>, Busy> {
        self.claimed
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| Busy)?;
        Ok(Runner {
            tasks: [const { None }; N],
            next: 0,
            owner: Lease(self),
        })
    }
}

impl<const N: usize> Default for Scheduler<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Another runner still owns the scheduler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy;

impl fmt::Display for Busy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("drop the current runner before starting another")
    }
}

impl Error for Busy {}

/// Pending tasks need an external wake and this scheduler has no [`Parker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Idle;

impl fmt::Display for Idle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("tasks are waiting for an event, resume the runner after a wake")
    }
}

impl Error for Idle {}

/// A task could not be registered. The caller retains its storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnError {
    /// The fixed set of task slots is occupied.
    Full,
    /// The future has already completed or been cancelled.
    Finished,
}

impl fmt::Display for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Full => "scheduler is full, run a task to completion or increase capacity",
            Self::Finished => "task already finished, supply a new future",
        })
    }
}

impl Error for SpawnError {}

struct Lease<const N: usize>(&'static Scheduler<N>);

impl<const N: usize> Drop for Lease<N> {
    fn drop(&mut self) {
        self.0.claimed.store(false, Ordering::Release);
    }
}

struct Entry<'a> {
    signal: &'static Signal,
    task: Pin<&'a mut dyn Runnable>,
}

impl Drop for Entry<'_> {
    fn drop(&mut self) {
        // The destructor of a future may itself wake this slot or its peers.
        self.signal.retire();
        self.task.as_mut().cancel();
    }
}

/// Exclusive polling authority for one set of scoped tasks.
///
/// Declare tasks before the runner so they outlive its borrows. Dropping the
/// runner cancels unfinished tasks immediately. For graceful actor shutdown,
/// close admission and keep driving the runner until every task has exited.
pub struct Runner<'tasks, const N: usize> {
    tasks: [Option<Entry<'tasks>>; N],
    next: usize,
    // Rust drops fields in declaration order. Release the lease last, after
    // removing every old task, including on unwinding.
    owner: Lease<N>,
}

impl<'tasks, const N: usize> Runner<'tasks, N> {
    /// Registers a pinned future for its first poll. No task is polled inline.
    ///
    /// A future may borrow local data. It need not be `Send` or `'static`.
    pub fn spawn<F: Future>(&mut self, task: Pin<&'tasks mut Task<F>>) -> Result<(), SpawnError> {
        if !task.is_live() {
            return Err(SpawnError::Finished);
        }
        let index = self
            .tasks
            .iter()
            .position(Option::is_none)
            .ok_or(SpawnError::Full)?;
        let signal = &self.owner.0.signals[index];
        signal.activate();
        self.tasks[index] = Some(Entry { signal, task });
        Ok(())
    }

    /// Returns the number of active tasks, including those waiting for a wake.
    pub fn len(&self) -> usize {
        self.tasks.iter().flatten().count()
    }

    /// Returns true if no tasks remain.
    pub fn is_empty(&self) -> bool {
        self.tasks.iter().all(Option::is_none)
    }

    /// Polls at most one ready task in round-robin order.
    ///
    /// Returns false when no runnable task was observed. A wake can arrive
    /// immediately afterwards. Use [`Self::is_empty`] to distinguish completion.
    pub fn tick(&mut self) -> bool {
        for _ in 0..N {
            let index = self.next;
            self.next = if index + 1 == N { 0 } else { index + 1 };
            // Take ownership while polling. A panic retires only this entry,
            // even if the caller catches the unwind and reuses the runner.
            let Some(mut entry) = self.tasks[index].take_if(|entry| entry.signal.take_ready())
            else {
                continue;
            };
            let waker = cocorico::waker::<Signal>(entry.signal);
            let mut cx = Context::from_waker(&waker);
            if entry.task.as_mut().poll(&mut cx).is_pending() {
                self.tasks[index] = Some(entry);
            }
            return true;
        }
        false
    }

    /// Runs ready tasks until all finish or the remaining tasks are asleep.
    /// For always-ready workloads, use [`Self::tick`] to bound each step.
    pub fn run_until_idle(&mut self) -> Poll<()> {
        while self.tick() {}
        if self.is_empty() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    /// Drives the tasks to completion, parking on external events as needed.
    /// Without a [`Parker`], returns [`Idle`] when suspended tasks need a wake.
    pub fn run(&mut self) -> Result<(), Idle> {
        while self.run_until_idle().is_pending() {
            self.owner.0.signals[0].parker.ok_or(Idle)?.park();
        }
        Ok(())
    }

    /// Drops unfinished futures in place and frees their slots for new tasks.
    /// Completed outputs remain in the original task storage.
    pub fn cancel_all(&mut self) {
        for slot in &mut self.tasks {
            drop(slot.take());
        }
    }
}

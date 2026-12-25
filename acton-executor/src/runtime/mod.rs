//! Acton's hosted runtime for owned tasks, deadlines and actor communication.
//!
//! Use [`Runtime`] when the application owns the lifetime of its workers.
//! [`block_on`] and [`spawn`] also work in synchronous programs and in
//! foreign executors through a lazy process-wide runtime. The portable
//! [`crate::Scheduler`] remains available without this feature.
//!
//! A WebAssembly module without threads has no workers and no timer thread.
//! Its tasks and timers make progress only while a thread drives the
//! runtime, for example inside [`block_on`].

use core::cell::{Cell, RefCell};
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::task::{Wake, Waker};
use std::{fmt, io, thread};

pub mod mpsc;
mod pool;
pub mod sync;
pub mod task;
pub mod time;
mod tracker;
mod waiters;

use pool::Pool;
use task::JoinHandle;
use time::{Duration, Instant};

/// Whether this target can start threads. A WebAssembly module cannot
/// unless it is built for a threaded WASI target.
const THREADS: bool = !cfg!(all(
    target_family = "wasm",
    any(target_os = "unknown", not(target_feature = "atomics"))
));

/// An integration guard. Its destructor restores the caller's execution context.
pub trait ContextGuard {}
impl<T> ContextGuard for T {}

/// An optional context installed for the duration of each worker and root poll loop.
///
/// Adapters use this to make foreign I/O drivers available to Acton tasks.
pub trait ThreadContext: Send + Sync + 'static {
    /// Enters the context on the calling thread.
    fn enter(&self) -> Box<dyn ContextGuard + '_>;
}

/// Configures how owned tasks are scheduled.
pub struct Builder {
    workers: usize,
    name: String,
    context: Option<Arc<dyn ThreadContext>>,
}

impl Builder {
    /// Polls owned tasks on the thread running [`Runtime::block_on`].
    pub fn new_current_thread() -> Self {
        Self {
            workers: 0,
            name: "acton".into(),
            context: None,
        }
    }

    /// Runs owned tasks on a worker pool sized to available parallelism.
    ///
    /// A target without threads cannot start a pool. The runtime then polls
    /// tasks on the thread that drives it, as [`Self::new_current_thread`] does.
    pub fn new_multi_thread() -> Self {
        Self {
            workers: thread::available_parallelism().map_or(1, usize::from),
            ..Self::new_current_thread()
        }
    }

    /// Selects the number of pool threads. Use [`Self::new_current_thread`]
    /// for a scheduler with no background workers. A target without threads
    /// ignores the count.
    #[must_use]
    pub fn worker_threads(mut self, workers: usize) -> Self {
        assert!(workers > 0, "a worker pool needs at least one worker");
        self.workers = workers;
        self
    }

    /// Sets the name prefix used when creating worker threads.
    #[must_use]
    pub fn thread_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Installs an integration context for workers and root futures.
    #[must_use]
    pub fn thread_context(mut self, context: impl ThreadContext) -> Self {
        self.context = Some(Arc::new(context));
        self
    }

    /// Starts the workers. Failure stops any threads already created.
    pub fn build(self) -> io::Result<Runtime> {
        let workers = pool_size(self.workers, THREADS);
        let mut runtime = Runtime {
            handle: Handle(Arc::new(Pool::new(workers))),
            threads: Vec::new(),
            context: self.context,
        };
        for index in 0..workers {
            let handle = runtime.handle.clone();
            let context = runtime.context.clone();
            let thread = thread::Builder::new()
                .name(format!("{}-{index}", self.name))
                .spawn(move || {
                    let _scope = handle.enter();
                    let _guard = context.as_ref().map(|c| c.enter());
                    handle.0.worker(index);
                })?;
            runtime.threads.push(thread);
        }
        Ok(runtime)
    }
}

/// Returns how many workers to start. Without threads the driving thread
/// is the only one that can poll a task.
const fn pool_size(requested: usize, threads: bool) -> usize {
    if threads {
        requested
    } else {
        0
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Handle>> = const { RefCell::new(None) };
    // A hint belongs to this poll on this thread. A different driver
    // sharing the same pool must not consume it.
    static HANDOFF: Cell<bool> = const { Cell::new(false) };
    // Set while a mailbox wakes a sender whose reader still has mail in hand.
    static PATIENT: Cell<bool> = const { Cell::new(false) };
}

static DEFAULT: LazyLock<Runtime> = LazyLock::new(|| {
    Runtime::new().unwrap_or_else(|e| panic!("cannot start the shared Acton runtime: {e}"))
});

struct Scope(Option<Handle>);

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.replace(self.0.take());
    }
}

/// A clonable submission handle. Keeping it does not prevent owner shutdown.
#[derive(Clone)]
pub struct Handle(Arc<Pool>);

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle").finish_non_exhaustive()
    }
}

impl Handle {
    fn enter(&self) -> Scope {
        Scope(CURRENT.replace(Some(self.clone())))
    }

    /// Returns the runtime driving the caller, if any.
    pub fn try_current() -> Option<Self> {
        CURRENT.with_borrow(Clone::clone)
    }

    /// Returns the active runtime or the process-wide runtime for foreign callers.
    pub fn current() -> Self {
        Self::try_current().unwrap_or_else(|| DEFAULT.handle.clone())
    }

    /// Queues a future on this runtime. A stopped runtime cancels it immediately.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.0.spawn(future)
    }
}

/// Owns the scheduler and worker threads. Drop cancels unfinished futures,
/// wakes their joiners and stops the workers. Complete graceful actor
/// shutdown before dropping the runtime.
pub struct Runtime {
    handle: Handle,
    threads: Vec<thread::JoinHandle<()>>,
    context: Option<Arc<dyn ThreadContext>>,
}

impl Runtime {
    /// Constructs a worker pool with default settings. A target without
    /// threads has no pool. See [`Builder::new_multi_thread`].
    pub fn new() -> io::Result<Self> {
        Builder::new_multi_thread().build()
    }

    /// Returns a handle for submitting work from any thread.
    pub const fn handle(&self) -> &Handle {
        &self.handle
    }

    /// Submits a task on this runtime.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.handle.spawn(future)
    }

    /// Runs a borrowed, possibly non-`Send` future to completion on the caller.
    ///
    /// A current-thread runtime also services queued tasks while this call
    /// runs. It accepts a single driver at a time. Blocking an existing Acton
    /// worker or nesting this method would prevent unrelated tasks progressing.
    ///
    /// # Panics
    ///
    /// Panics if called from inside an Acton runtime. On a target without
    /// threads it also panics when no task is ready and no timer is armed,
    /// because nothing could wake the caller.
    pub fn block_on<F: Future>(&self, root: F) -> F::Output {
        assert!(
            Handle::try_current().is_none(),
            "cannot block inside an Acton runtime"
        );
        let _scope = self.handle.enter();
        let _guard = self.context.as_ref().map(|c| c.enter());
        let pool = &self.handle.0;
        let driver = self.threads.is_empty().then(|| pool.register_driver());
        let signal = Arc::new(Root {
            thread: thread::current(),
            ready: AtomicBool::new(true),
        });
        let wake = Waker::from(Arc::clone(&signal));
        let mut cx = Context::from_waker(&wake);
        let mut root = pin!(root);
        let mut burst = Burst::default();
        loop {
            if signal.ready.swap(false, Ordering::Acquire) {
                if let Poll::Ready(value) = burst.poll(|| root.as_mut().poll(&mut cx)) {
                    return value;
                }
                if pool.can_handoff && burst.should_wait() {
                    wait_for_handoff(&signal.ready);
                }
            }
            if driver.is_some() && pool.tick() {
                continue;
            }
            if !signal.ready.load(Ordering::Acquire) {
                if THREADS {
                    thread::park();
                } else {
                    // No timer thread or peer exists to unpark this one.
                    time::sleep_until_alarm();
                }
            }
        }
    }
}

/// The most task polls one [`Runtime::turn`] makes before it hands control
/// back, so a task that always has more to do cannot hold the host.
const TURN_BUDGET: usize = 256;

type Hook = Arc<dyn Fn() + Send + Sync>;

impl Runtime {
    /// Runs the tasks that are ready, without ever waiting.
    ///
    /// Use this when a host event loop owns the thread and must not be
    /// blocked, such as a browser. The return value says when the host
    /// should call again:
    ///
    /// * `Some(Duration::ZERO)`: more tasks are ready. Call again as soon as
    ///   the host has had a chance to run its own work.
    /// * `Some(delay)`: nothing is ready. A timer needs a turn after `delay`.
    /// * `None`: nothing is ready and no timer needs a turn. The callback
    ///   installed with [`Self::on_wake`] reports the next reason to call.
    ///
    /// On a target without threads a turn also fires the timers that are
    /// due, for every runtime in the process. Elsewhere the timer thread
    /// does that and wakes the tasks, so a delay is never returned. A
    /// runtime with worker threads polls its own tasks and always returns
    /// `None`.
    ///
    /// # Panics
    ///
    /// Panics if called from inside an Acton runtime, or while another
    /// thread is driving this one.
    pub fn turn(&self) -> Option<Duration> {
        assert!(
            Handle::try_current().is_none(),
            "cannot take a turn inside an Acton runtime"
        );
        if !self.threads.is_empty() {
            return None;
        }
        let _scope = self.handle.enter();
        let _guard = self.context.as_ref().map(|c| c.enter());
        let pool = &self.handle.0;
        let driver = pool.register_driver();
        let mut budget = TURN_BUDGET;
        let wait = loop {
            while budget > 0 && pool.tick() {
                budget -= 1;
            }
            if THREADS {
                break None;
            }
            match time::fire_due() {
                // The tasks it woke run now, or in the next turn once
                // the budget is spent.
                time::Alarms::Fired => {}
                time::Alarms::Wait(delay) => break Some(delay),
                time::Alarms::Idle => break None,
            }
        };
        // Ready tasks outrank the clock. They are left when the budget
        // ran out, or when another thread woke one after the last poll.
        if driver.finish() {
            Some(Duration::ZERO)
        } else {
            wait
        }
    }

    /// Installs the callback that asks the host for a [`Self::turn`].
    ///
    /// It runs when a task becomes ready while nothing is driving this
    /// runtime, for example because a callback outside any turn sent a
    /// message or spawned a task. It runs at most once until the next turn
    /// begins, and never during a turn, because a turn reports remaining
    /// work through its return value. On a target without threads it also
    /// runs when a timer is armed outside a turn and is due before the
    /// delay the last turn returned.
    ///
    /// The callback may run on any thread that wakes a task. It must only
    /// schedule the turn. Calling [`Self::turn`] from inside it would
    /// re-enter the code that woke the task. A later call replaces the
    /// callback. A runtime with worker threads never calls it.
    pub fn on_wake(&self, hook: impl Fn() + Send + Sync + 'static) {
        let hook: Hook = Arc::new(hook);
        if !THREADS {
            time::set_host(Arc::clone(&hook));
        }
        self.handle.0.set_hook(hook);
    }
}

/// Takes one [`Runtime::turn`] of the process-wide runtime.
///
/// That runtime has worker threads wherever the target can start them, and
/// then this returns `None` at once. It is meant for a target without
/// threads, where a host event loop drives [`spawn`]ed tasks and timers.
pub fn turn() -> Option<Duration> {
    DEFAULT.turn()
}

/// Installs the [`Runtime::on_wake`] callback of the process-wide runtime.
pub fn on_wake(hook: impl Fn() + Send + Sync + 'static) {
    DEFAULT.on_wake(hook);
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.handle.0.stop();
        // The owner itself can be moved into a task. Never join that worker.
        let current = thread::current().id();
        for worker in self.threads.drain(..) {
            if worker.thread().id() != current {
                let _ = worker.join();
            }
        }
    }
}

/// Wakes a task that can wait for the calling worker's poll to end.
///
/// A sender blocked on a full mailbox only refills it. While its reader holds
/// more mail, waking a sleeping worker for every freed slot costs a kernel
/// round trip for each message. The task is still queued at once, so any
/// worker that is looking for work takes it. The caller takes it itself when
/// its own poll ends. Outside a worker this is an ordinary wake.
fn wake_patiently(wake: Waker) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PATIENT.set(false);
        }
    }
    PATIENT.set(true);
    let _reset = Reset;
    wake.wake();
}

// A pending join or single-slot receive and the matching delivery are
// likely to hand work straight back. Bulk sends and detached tasks are not.
fn hint_handoff() {
    HANDOFF.set(true);
}

// Skip the kernel round trip when a peer is about to hand work back.
// The first idle wait and isolated I/O wakes go straight to sleep.
#[derive(Default)]
struct Burst {
    last: Option<Instant>,
    hinted: bool,
}

impl Burst {
    fn poll<T>(&mut self, poll: impl FnOnce() -> T) -> T {
        HANDOFF.set(false);
        let result = poll();
        self.hinted = HANDOFF.get();
        result
    }

    fn should_wait(&mut self) -> bool {
        self.hinted && self.is_active(Instant::now())
    }

    fn is_active(&mut self, now: Instant) -> bool {
        self.last
            .replace(now)
            .is_some_and(|last| now.duration_since(last) < Duration::from_micros(32))
    }
}

fn wait_for_handoff(ready: &AtomicBool) {
    // This is only a hint. The caller always checks its authoritative
    // predicate again with acquire ordering or under the queue lock.
    // Cover a short request through a relay, with a fixed cap even if
    // the peer is descheduled. A clock read on each pass costs extra.
    const MAX_SPINS: usize = 288;
    for _ in 0..MAX_SPINS {
        if ready.load(Ordering::Relaxed) {
            return;
        }
        core::hint::spin_loop();
    }
}

struct Root {
    thread: thread::Thread,
    ready: AtomicBool,
}

impl Wake for Root {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.ready.store(true, Ordering::Release);
        self.thread.unpark();
    }
}

/// Runs a borrowed future to completion using the process-wide runtime.
pub fn block_on<F: Future>(future: F) -> F::Output {
    DEFAULT.block_on(future)
}

/// Submits a task to the active runtime or the shared runtime for foreign callers.
pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    Handle::current().spawn(future)
}

#[cfg(test)]
mod tests {
    use super::{mpsc, Burst, Context, Duration, Future, Instant, Poll, Waker};
    use core::pin::pin;

    #[test]
    fn a_pool_keeps_its_requested_size_only_where_threads_can_start() {
        assert_eq!(super::pool_size(4, true), 4);
        assert_eq!(super::pool_size(0, true), 0);
        assert_eq!(super::pool_size(4, false), 0);
        assert_eq!(super::pool_size(0, false), 0);
    }

    #[test]
    fn handoff_hints_follow_one_poll_and_only_a_waiting_reader() {
        let mut cx = Context::from_waker(Waker::noop());
        let mut burst = Burst::default();
        for capacity in [1, 64] {
            let (tx, mut rx) = mpsc::channel(capacity);
            burst.poll(|| tx.try_send(1)).unwrap();
            assert!(!burst.hinted);
            assert_eq!(rx.try_recv().unwrap(), 1);

            let mut read = pin!(rx.recv());
            assert!(burst.poll(|| read.as_mut().poll(&mut cx)).is_pending());
            assert_eq!(burst.hinted, capacity == 1);
            burst.poll(|| tx.try_send(2)).unwrap();
            assert_eq!(burst.hinted, capacity == 1);
            assert_eq!(
                burst.poll(|| read.as_mut().poll(&mut cx)),
                Poll::Ready(Some(2))
            );
            assert!(!burst.hinted);
        }
    }

    #[test]
    fn a_join_hints_at_a_handoff_only_while_a_waiter_is_registered() {
        let rt = super::Builder::new_current_thread().build().unwrap();
        let mut burst = Burst::default();
        let mut cx = Context::from_waker(Waker::noop());
        for detached in [false, true] {
            let handle = burst.poll(|| rt.spawn(async { 42 }));
            assert!(!burst.hinted);
            let mut handle = Box::pin(handle);
            assert!(burst.poll(|| handle.as_mut().poll(&mut cx)).is_pending());
            assert!(burst.hinted);
            if detached {
                drop(handle);
            }
            assert!(burst.poll(|| rt.handle.0.tick()));
            assert_eq!(burst.hinted, !detached);
        }
    }

    #[test]
    fn the_first_idle_wait_and_the_first_after_a_pause_park_immediately() {
        let start = Instant::now();
        let mut burst = Burst::default();
        assert!(!burst.is_active(start));
        assert!(burst.is_active(start + Duration::from_micros(1)));
        assert!(!burst.is_active(start + Duration::from_millis(1)));
        assert!(burst.is_active(start + Duration::from_micros(1_001)));
    }
}

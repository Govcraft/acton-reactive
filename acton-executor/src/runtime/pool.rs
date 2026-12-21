use std::collections::VecDeque;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Instant;

use super::task::{self, JoinError, JoinHandle, Runnable};
use super::{wait_for_handoff, Burst};

// Reuse storage, never an identity. A handle or waker can outlive the job
// and must not signal the next occupant of its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    slot: usize,
    generation: u64,
}

pub(super) struct Ticket {
    key: Key,
    pool: Weak<Pool>,
}

impl Ticket {
    fn notify(&self, abort: bool) {
        if let Some(pool) = self.pool.upgrade() {
            pool.signal(self.key, abort);
        }
    }

    pub(super) fn abort(&self) {
        self.notify(true);
    }
}

impl Wake for Ticket {
    fn wake(self: Arc<Self>) {
        self.notify(false);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.notify(false);
    }
}

struct Job {
    future: Box<dyn Runnable>,
    waker: Waker,
}

impl Job {
    fn finish(self, result: Result<(), JoinError>) {
        // Dropping an unclaimed output or waking a foreign joiner can panic.
        let _ = catch_unwind(AssertUnwindSafe(|| self.future.finish(result)));
    }
}

// A running job is owned by exactly one worker. Wakes during its poll set
// ready, but only the returning worker is allowed to put it on the queue.
struct Entry {
    generation: u64,
    job: Option<Job>,
    ready: bool,
    cancelled: bool,
}

struct Turn {
    key: Key,
    job: Job,
    cancelled: bool,
}

#[derive(Default)]
struct Queue {
    next: u64,
    ready: VecDeque<Key>,
    tasks: Vec<Option<Entry>>,
    free: Vec<usize>,
    stopped: bool,
    driver: Option<Thread>,
    // Tasks stay FIFO. The most recently parked thread is most likely
    // to still have a short wake latency and the relevant data in cache.
    sleepers: Vec<usize>,
    // At most one idle worker is already on its way to the queue. It
    // brings up the next one before polling if parallel work remains.
    waking: Option<usize>,
    // Only the sole worker can be between finishing a task and parking.
    searching: bool,
}

impl Queue {
    fn reserve(&mut self) -> Key {
        let generation = self.next;
        self.next = generation.checked_add(1).expect("task IDs exhausted");
        let slot = self.free.pop().unwrap_or(self.tasks.len());
        Key { slot, generation }
    }

    fn insert(&mut self, key: Key, job: Job) {
        let entry = Some(Entry {
            generation: key.generation,
            job: Some(job),
            ready: true,
            cancelled: false,
        });
        if key.slot == self.tasks.len() {
            self.tasks.push(entry);
        } else {
            self.tasks[key.slot] = entry;
        }
        self.ready.push_back(key);
    }

    fn lookup(&mut self, key: Key) -> Option<&mut Entry> {
        self.tasks
            .get_mut(key.slot)?
            .as_mut()
            .filter(|entry| entry.generation == key.generation)
    }

    fn release(&mut self, key: Key) {
        // A running job keeps its slot until this call, except when
        // shutdown drains the entire table while the worker is polling.
        if self.lookup(key).is_some() {
            self.tasks[key.slot] = None;
            self.free.push(key.slot);
        }
    }

    fn take(&mut self) -> Option<Turn> {
        let key = self.ready.pop_front()?;
        let entry = self.lookup(key)?;
        entry.ready = false;
        Some(Turn {
            key,
            job: entry.job.take()?,
            cancelled: entry.cancelled,
        })
    }
}

pub(super) struct Pool {
    queue: Mutex<Queue>,
    work: Box<[Condvar]>,
    can_handoff: bool,
    submitted: AtomicBool,
    available: AtomicBool,
}

impl Pool {
    pub(super) fn new(workers: usize) -> Self {
        Self {
            queue: Mutex::new(Queue {
                sleepers: Vec::with_capacity(workers),
                ..Queue::default()
            }),
            // A single worker can hand work back to its driver directly. With
            // peers the next job may run elsewhere. On one CPU only sleeping
            // lets the other side make progress.
            can_handoff: workers == 1 && thread::available_parallelism().is_ok_and(|n| n.get() > 1),
            submitted: AtomicBool::new(false),
            available: AtomicBool::new(false),
            work: (0..workers).map(|_| Condvar::new()).collect(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn notify(&self, mut queue: MutexGuard<'_, Queue>) {
        if queue.ready.is_empty() || queue.waking.is_some() {
            return;
        }
        if queue.searching {
            self.available.store(true, Ordering::Relaxed);
        } else if let Some(worker) = queue.sleepers.pop() {
            queue.waking = Some(worker);
            drop(queue);
            self.work[worker].notify_one();
        } else if let Some(driver) = queue.driver.clone() {
            drop(queue);
            driver.unpark();
        }
    }

    pub(super) fn spawn<F>(self: &Arc<Self>, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let mut queue = self.lock();
        let key = queue.reserve();
        let ticket = Arc::new(Ticket {
            key,
            pool: Arc::downgrade(self),
        });
        let (future, handle) = task::prepare(Arc::clone(&ticket), future);
        let job = Job {
            future,
            waker: Waker::from(ticket),
        };
        if queue.stopped {
            drop(queue);
            job.finish(Err(JoinError::Cancelled));
        } else {
            queue.insert(key, job);
            if self.can_handoff {
                self.submitted.store(true, Ordering::Relaxed);
            }
            self.notify(queue);
        }
        handle
    }

    // This hint can be consumed by any driver. Correctness always rests
    // on the root waker. Channel traffic alone does not set the hint.
    pub(super) fn take_submission_hint(&self) -> bool {
        self.can_handoff && self.submitted.swap(false, Ordering::Relaxed)
    }

    fn signal(&self, key: Key, abort: bool) {
        let mut queue = self.lock();
        let Some(entry) = queue.lookup(key) else {
            return;
        };
        entry.cancelled |= abort;
        if entry.ready {
            return;
        }
        entry.ready = true;
        if entry.job.is_some() {
            queue.ready.push_back(key);
            self.notify(queue);
        }
    }

    // A worker exclusively owns the job until it is released or requeued.
    // No user polling, waking or destruction is done under the queue lock.
    // Returns true when this turn finished the job.
    fn run(&self, mut turn: Turn) -> bool {
        let result = if turn.cancelled {
            Err(JoinError::Cancelled)
        } else {
            let mut cx = Context::from_waker(&turn.job.waker);
            catch_unwind(AssertUnwindSafe(|| turn.job.future.poll(&mut cx)))
                .map_err(|_| JoinError::Panicked)
        };
        let mut queue = self.lock();
        if result == Ok(Poll::Pending) {
            if let Some(entry) = queue.lookup(turn.key) {
                entry.job = Some(turn.job);
                if entry.ready {
                    queue.ready.push_back(turn.key);
                    // This worker is returning to the queue. There is no
                    // parallel work to offer if this is the only ready job.
                    if queue.ready.len() > 1 {
                        self.notify(queue);
                    }
                }
                return false;
            }
        }
        // Shutdown can remove a task while its worker is polling.
        queue.release(turn.key);
        drop(queue);
        turn.job.finish(match result {
            Ok(Poll::Ready(())) => Ok(()),
            Ok(Poll::Pending) => Err(JoinError::Cancelled),
            Err(err) => Err(err),
        });
        true
    }

    pub(super) fn tick(&self) -> bool {
        let turn = self.lock().take();
        turn.is_some_and(|turn| {
            self.run(turn);
            true
        })
    }

    pub(super) fn worker(&self, index: usize) {
        let mut burst = Burst::default();
        let mut completed = false;
        while let Some(turn) = self.next_turn(index, &mut burst, completed) {
            completed = self.run(turn);
        }
    }

    fn next_turn(&self, index: usize, burst: &mut Burst, completed: bool) -> Option<Turn> {
        let mut queue = self.lock();
        // In a single-worker pool only this thread can take the next
        // job. Advertise that we are looking before releasing the lock.
        // Recheck the actual queue under the lock before committing to park.
        if self.can_handoff
            && completed
            && queue.ready.is_empty()
            && !queue.stopped
            && burst.is_active(Instant::now())
        {
            queue.searching = true;
            self.available.store(false, Ordering::Relaxed);
            drop(queue);
            wait_for_handoff(&self.available);
            queue = self.lock();
            queue.searching = false;
        }
        loop {
            if queue.stopped {
                return None;
            }
            if let Some(turn) = queue.take() {
                self.notify(queue);
                return Some(turn);
            }
            // A selected worker may lose the job to an active peer. The
            // same mutex protects its next registration and the wake target.
            queue.sleepers.push(index);
            queue = self.work[index]
                .wait_while(queue, |q| !q.stopped && q.waking != Some(index))
                .unwrap_or_else(PoisonError::into_inner);
            queue.waking = None;
        }
    }

    pub(super) fn stop(&self) {
        let mut queue = self.lock();
        queue.stopped = true;
        queue.ready.clear();
        let tasks = core::mem::take(&mut queue.tasks);
        drop(queue);
        for waiter in &self.work {
            waiter.notify_all();
        }
        for entry in tasks.into_iter().flatten() {
            if let Some(job) = entry.job {
                job.finish(Err(JoinError::Cancelled));
            }
        }
    }

    pub(super) fn register_driver(&self) -> Driver<'_> {
        let mut queue = self.lock();
        assert!(
            queue.driver.is_none(),
            "another thread is already driving this runtime"
        );
        queue.driver = Some(thread::current());
        drop(queue);
        Driver(self)
    }
}

pub(super) struct Driver<'a>(&'a Pool);

impl Drop for Driver<'_> {
    fn drop(&mut self) {
        self.0.lock().driver = None;
    }
}

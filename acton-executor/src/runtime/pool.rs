use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use super::task::{self, JoinError, JoinHandle, Runnable};

// Keys live for one runtime and are never recycled. Wakers do not own tasks.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct Key(u64);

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
    tasks: HashMap<Key, Entry>,
    stopped: bool,
    driver: Option<Thread>,
    // Tasks stay FIFO. The most recently parked thread is most likely
    // to still have a short wake latency and the relevant data in cache.
    sleepers: Vec<usize>,
    // At most one idle worker is already on its way to the queue. It
    // brings up the next one before polling if parallel work remains.
    waking: Option<usize>,
}

impl Queue {
    fn take(&mut self) -> Option<Turn> {
        let key = self.ready.pop_front()?;
        let entry = self.tasks.get_mut(&key)?;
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
}

impl Pool {
    pub(super) fn new(workers: usize) -> Self {
        Self {
            queue: Mutex::new(Queue {
                sleepers: Vec::with_capacity(workers),
                ..Queue::default()
            }),
            work: (0..workers).map(|_| Condvar::new()).collect(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn notify(&self, mut queue: MutexGuard<'_, Queue>) {
        if queue.waking.is_some() {
            return;
        }
        if let Some(worker) = queue.sleepers.pop() {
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
        let key = Key(queue.next);
        queue.next = queue
            .next
            .checked_add(1)
            .unwrap_or_else(|| panic!("task IDs exhausted"));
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
            queue.tasks.insert(
                key,
                Entry {
                    job: Some(job),
                    ready: true,
                    cancelled: false,
                },
            );
            queue.ready.push_back(key);
            self.notify(queue);
        }
        handle
    }

    fn signal(&self, key: Key, abort: bool) {
        let mut queue = self.lock();
        let Some(entry) = queue.tasks.get_mut(&key) else {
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
    fn run(&self, mut turn: Turn) {
        let result = if turn.cancelled {
            Err(JoinError::Cancelled)
        } else {
            let mut cx = Context::from_waker(&turn.job.waker);
            catch_unwind(AssertUnwindSafe(|| turn.job.future.poll(&mut cx)))
                .map_err(|_| JoinError::Panicked)
        };
        let mut queue = self.lock();
        if result == Ok(Poll::Pending) {
            if let Some(entry) = queue.tasks.get_mut(&turn.key) {
                entry.job = Some(turn.job);
                if entry.ready {
                    queue.ready.push_back(turn.key);
                    // This worker is returning to the queue. There is no
                    // parallel work to offer if this is the only ready job.
                    if queue.ready.len() > 1 {
                        self.notify(queue);
                    }
                }
                return;
            }
        }
        // Shutdown can remove a task while its worker is polling.
        queue.tasks.remove(&turn.key);
        drop(queue);
        turn.job.finish(match result {
            Ok(Poll::Ready(())) => Ok(()),
            Ok(Poll::Pending) => Err(JoinError::Cancelled),
            Err(err) => Err(err),
        });
    }

    pub(super) fn tick(&self) -> bool {
        let turn = self.lock().take();
        turn.is_some_and(|turn| {
            self.run(turn);
            true
        })
    }

    pub(super) fn worker(&self, index: usize) {
        loop {
            let mut queue = self.lock();
            // The wake destination and idle stack change under the same lock.
            // A selected worker may lose the job to a busy peer. In that
            // case it registers afresh on the next trip around the loop.
            if queue.ready.is_empty() && !queue.stopped {
                queue.sleepers.push(index);
                queue = self.work[index]
                    .wait_while(queue, |q| !q.stopped && q.waking != Some(index))
                    .unwrap_or_else(PoisonError::into_inner);
                queue.waking = None;
            }
            if queue.stopped {
                return;
            }
            let turn = queue.take();
            if queue.ready.is_empty() {
                drop(queue);
            } else {
                self.notify(queue);
            }
            if let Some(turn) = turn {
                self.run(turn);
            }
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
        for entry in tasks.into_values() {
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

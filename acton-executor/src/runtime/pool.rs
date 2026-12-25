use slab::Slab;
use std::collections::VecDeque;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::task::Poll;
use std::thread::{self, Thread};

use super::task::{self, Job, JoinError, JoinHandle};
use super::{wait_for_handoff, Burst, Hook};

thread_local! {
    // The pool this thread works for. A worker always returns to its queue
    // before it parks, so it can vouch for a job that it leaves there.
    static WORKING_FOR: core::cell::Cell<*const Pool> = const { core::cell::Cell::new(core::ptr::null()) };
}

// Reuse storage, never an identity. A handle or waker can outlive the job
// and must not signal the next occupant of its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    slot: usize,
    generation: u64,
}

pub(super) struct Ticket {
    // Only a parked job can move. Read and update the slot under the
    // queue lock, so a concurrent wake always finds its current index.
    slot: AtomicUsize,
    generation: u64,
    pool: Weak<Pool>,
}

impl Ticket {
    pub(super) fn notify(&self, abort: bool) {
        if let Some(pool) = self.pool.upgrade() {
            pool.signal(self, abort);
        }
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
    // A slot on this FIFO cannot be released until a worker takes it.
    // Only external tickets and running turns need the generation as well.
    ready: VecDeque<usize>,
    tasks: Slab<Entry>,
    // Zero keeps modest bursts warm. After a large one, compact only
    // when the population drops by another factor of eight.
    trim_below: usize,
    stopped: bool,
    driver: Option<Thread>,
    // Tasks stay FIFO. The most recently parked thread is most likely
    // to still have a short wake latency and the relevant data in cache.
    sleepers: Vec<usize>,
    // At most one idle worker is already on its way to the queue. It
    // brings up the next one before polling if parallel work remains.
    waking: Option<usize>,
    // At most one idle worker checks for an immediate handoff. It can
    // take one job without a condvar notification.
    searching: bool,
    // A host that drives this pool in turns. It is told once that work
    // arrived while no driver was registered, then not again until the
    // next driver has looked at the queue.
    hook: Option<Hook>,
    summoned: bool,
}

impl Queue {
    fn reserve(&mut self) -> Key {
        let generation = self.next;
        self.next = generation.checked_add(1).expect("task IDs exhausted");
        let slot = self.tasks.vacant_key();
        Key { slot, generation }
    }

    fn insert(&mut self, key: Key, job: Job) {
        let slot = self.tasks.insert(Entry {
            generation: key.generation,
            job: Some(job),
            ready: true,
            cancelled: false,
        });
        debug_assert_eq!(slot, key.slot);
        if self.tasks.len() > 512 {
            self.trim_below = self.trim_below.max(self.tasks.len() / 8 + 1);
        }
        self.ready.push_back(slot);
    }

    fn lookup(&mut self, key: Key) -> Option<&mut Entry> {
        self.tasks
            .get_mut(key.slot)
            .filter(|entry| entry.generation == key.generation)
    }

    fn release(&mut self, key: Key) {
        // A running job keeps its slot until this call, except when
        // shutdown drains the entire table while the worker is polling.
        if self.lookup(key).is_some() {
            self.tasks.remove(key.slot);
            // Never move queued or running jobs.
            if self.tasks.len() < self.trim_below && self.ready.is_empty() {
                self.tasks.compact(|entry, _, slot| {
                    let Some(job) = &entry.job else {
                        return false;
                    };
                    job.ticket().slot.store(slot, Ordering::Relaxed);
                    true
                });
                self.trim_below = if self.tasks.capacity() > 64 {
                    self.tasks.len() / 8 + 1
                } else {
                    0
                };
                self.ready.shrink_to(64);
            }
        }
    }

    fn take(&mut self) -> Option<Turn> {
        let slot = self.ready.pop_front()?;
        let entry = &mut self.tasks[slot];
        entry.ready = false;
        Some(Turn {
            key: Key {
                slot,
                generation: entry.generation,
            },
            job: entry.job.take()?,
            cancelled: entry.cancelled,
        })
    }
}

pub(super) struct Pool {
    queue: Mutex<Queue>,
    work: Box<[Condvar]>,
    pub(super) can_handoff: bool,
    available: AtomicBool,
}

impl Pool {
    pub(super) fn new(workers: usize) -> Self {
        Self {
            queue: Mutex::new(Queue {
                sleepers: Vec::with_capacity(workers),
                ..Queue::default()
            }),
            // A current-thread driver must poll its own jobs. On a single
            // CPU, parking lets the other thread make progress.
            can_handoff: workers > 0 && thread::available_parallelism().is_ok_and(|n| n.get() > 1),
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
            // A second job can already run in parallel.
            if queue.ready.len() == 1 {
                return;
            }
        }
        if let Some(worker) = queue.sleepers.pop() {
            queue.waking = Some(worker);
            drop(queue);
            self.work[worker].notify_one();
        } else if let Some(driver) = &queue.driver {
            // A sole driver checks the FIFO before parking and after
            // every turn. Only the first job can find it asleep.
            if queue.ready.len() > 1 {
                return;
            }
            let driver = driver.clone();
            drop(queue);
            driver.unpark();
        } else {
            self.summon(queue);
        }
    }

    // Workers find queued jobs themselves. Only a pool that depends on a
    // host for every poll has anyone to tell.
    fn summon(&self, mut queue: MutexGuard<'_, Queue>) {
        if queue.summoned || !self.work.is_empty() {
            return;
        }
        let Some(hook) = queue.hook.clone() else {
            return;
        };
        queue.summoned = true;
        // The host may spawn or take a turn from inside the call.
        drop(queue);
        hook();
    }

    pub(super) fn set_hook(&self, hook: Hook) {
        let mut queue = self.lock();
        queue.hook = Some(hook);
        // Work queued before the host arrived has not been announced.
        queue.summoned = false;
        if queue.driver.is_none() && !queue.ready.is_empty() {
            self.summon(queue);
        }
    }

    pub(super) fn spawn<F>(self: &Arc<Self>, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let mut queue = self.lock();
        let key = queue.reserve();
        let ticket = Ticket {
            slot: AtomicUsize::new(key.slot),
            generation: key.generation,
            pool: Arc::downgrade(self),
        };
        let (job, handle) = task::prepare(ticket, future);
        if queue.stopped {
            drop(queue);
            job.finish(Err(JoinError::Cancelled));
        } else {
            queue.insert(key, job);
            self.notify(queue);
        }
        handle
    }

    fn signal(&self, ticket: &Ticket, abort: bool) {
        let mut queue = self.lock();
        let key = Key {
            slot: ticket.slot.load(Ordering::Relaxed),
            generation: ticket.generation,
        };
        let Some(entry) = queue.lookup(key) else {
            return;
        };
        entry.cancelled |= abort;
        if entry.ready {
            return;
        }
        entry.ready = true;
        if entry.job.is_some() {
            queue.ready.push_back(key.slot);
            // See `wake_patiently`. This worker reaches the queue before it
            // parks and brings up a peer then if work remains.
            if super::PATIENT.get() && core::ptr::eq(WORKING_FOR.get(), self) {
                return;
            }
            self.notify(queue);
        }
    }

    // A worker exclusively owns the job until it is released or requeued.
    // No user polling, waking or destruction is done under the queue lock.
    // Once a pending job is back in the table the worker can claim the
    // next FIFO entry without competing for the queue lock a second time.
    fn run(&self, mut turn: Turn) -> Option<MutexGuard<'_, Queue>> {
        let mut notified = false;
        let result = if turn.cancelled {
            Err(JoinError::Cancelled)
        } else {
            catch_unwind(AssertUnwindSafe(|| turn.job.poll(&mut notified)))
                .map_err(|_| JoinError::Panicked)
        };
        let mut queue = self.lock();
        if result == Ok(Poll::Pending) {
            if let Some(entry) = queue.lookup(turn.key) {
                entry.job = Some(turn.job);
                // Merge self-wakes with notifications from other threads.
                entry.ready |= notified;
                if entry.ready {
                    queue.ready.push_back(turn.key.slot);
                }
                return Some(queue);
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
        None
    }

    pub(super) fn tick(&self) -> bool {
        let turn = self.lock().take();
        turn.is_some_and(|turn| {
            // A sole driver returns to its caller after exactly one job.
            drop(self.run(turn));
            true
        })
    }

    pub(super) fn worker(&self, index: usize) {
        WORKING_FOR.set(self);
        let mut burst = Burst::default();
        let mut next = self.next_turn(index, &mut burst, None);
        while let Some(turn) = next {
            let returned = burst.poll(|| self.run(turn));
            next = self.next_turn(index, &mut burst, returned);
        }
    }

    fn next_turn<'a>(
        &'a self,
        index: usize,
        burst: &mut Burst,
        returned: Option<MutexGuard<'a, Queue>>,
    ) -> Option<Turn> {
        let mut queue = returned.unwrap_or_else(|| self.lock());
        // Reserve the search under the queue lock. Peers can still take
        // work, so always recheck the queue before deciding to park.
        if self.can_handoff
            && !queue.searching
            && queue.ready.is_empty()
            && !queue.stopped
            && burst.should_wait()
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
        for (_, entry) in tasks {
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
        queue.summoned = false;
        drop(queue);
        Driver(self)
    }
}

pub(super) struct Driver<'a>(&'a Pool);

impl Driver<'_> {
    /// Ends a turn and reports whether a job is still ready. The caller
    /// passes that on to its host, so the host is not told a second time.
    pub(super) fn finish(self) -> bool {
        let mut queue = self.0.lock();
        let more = !queue.ready.is_empty();
        queue.summoned = more;
        more
    }
}

impl Drop for Driver<'_> {
    fn drop(&mut self) {
        let mut queue = self.0.lock();
        queue.driver = None;
        // A wake that found this driver registered was not announced.
        if !queue.ready.is_empty() {
            self.0.summon(queue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    #[test]
    fn a_parked_task_can_move_and_still_receive_its_original_wake() {
        let pool = Arc::new(Pool::new(0));
        let stale = pool.spawn(ready(()));
        for _ in 0..1024 {
            drop(pool.spawn(ready(())));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let mut first = true;
        let survivor = pool.spawn(std::future::poll_fn(move |cx| {
            if std::mem::take(&mut first) {
                tx.send(cx.waker().clone()).unwrap();
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        }));
        let aborted = pool.spawn(pending::<()>());
        // The last completion finds an empty FIFO and two parked tasks.
        drop(pool.spawn(ready(())));
        while pool.tick() {}
        assert!(pool.lock().tasks.capacity() < 64);
        stale.abort();
        assert!(!pool.tick());
        let wake = rx.try_recv().unwrap();
        wake.wake_by_ref();
        assert!(pool.tick());
        assert!(survivor.is_finished());
        assert!(!aborted.is_finished());
        let next = pool.spawn(pending::<()>());
        assert!(pool.tick());
        wake.wake();
        assert!(!pool.tick());
        aborted.abort();
        assert!(pool.tick());
        assert!(aborted.is_finished());
        assert!(!next.is_finished());
        pool.stop();
    }

    #[test]
    fn trimming_a_burst_preserves_live_slots_and_rejects_stale_tickets() {
        let pool = Arc::new(Pool::new(0));
        let first = pool.spawn(pending::<()>());
        let retired = pool.spawn(ready(()));
        for _ in 0..2048 {
            drop(pool.spawn(ready(())));
        }
        let last = pool.spawn(pending::<()>());
        while pool.tick() {}
        assert_eq!(pool.lock().tasks.len(), 2);
        assert!(!first.is_finished());
        assert!(!last.is_finished());

        last.abort();
        assert!(pool.tick());
        assert!(last.is_finished());
        assert!(pool.lock().tasks.capacity() < 512);
        let replacement = pool.spawn(pending::<()>());
        assert!(pool.tick());
        retired.abort();
        assert!(!pool.tick());
        assert!(!replacement.is_finished());
        first.abort();
        assert!(pool.tick());
        assert!(first.is_finished());
        assert!(!replacement.is_finished());
        pool.stop();
        assert!(replacement.is_finished());
        assert!(pool.spawn(ready(())).is_finished());
    }
}

//! Drive arbitrary borrowed futures without an async runtime.

use std::{
    cell::{Cell, RefCell},
    future::{pending, poll_fn, ready},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::pin,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, OnceLock,
    },
    task::{Poll, Waker},
    thread,
    time::Duration,
};

use acton_executor::{Busy, Idle, Parker, Scheduler, SpawnError, Task};

#[test]
fn local_tasks_keep_their_outputs_and_a_full_scheduler_can_be_reused() {
    static SCHEDULER: Scheduler<1> = Scheduler::new();
    let calls = Rc::new(Cell::new(0));
    let mut first = pin!(Task::new(async {
        calls.set(calls.get() + 1);
        40
    }));
    let mut second = pin!(Task::new(ready(2_u8)));
    {
        let mut scheduler = SCHEDULER.try_start().unwrap();
        assert!(matches!(SCHEDULER.try_start(), Err(Busy)));
        assert!(!scheduler.tick());
        assert_eq!(scheduler.run(), Ok(()));
        scheduler.spawn(first.as_mut()).unwrap();
        assert_eq!(calls.get(), 0);
        assert_eq!(scheduler.spawn(second.as_mut()), Err(SpawnError::Full));
        assert_eq!(scheduler.len(), 1);
        assert!(scheduler.tick());
        assert!(scheduler.is_empty());
        assert_eq!(calls.get(), 1);
    }
    {
        let mut scheduler = SCHEDULER.try_start().unwrap();
        assert_eq!(scheduler.spawn(first.as_mut()), Err(SpawnError::Finished));
        scheduler.spawn(second.as_mut()).unwrap();
        scheduler.run().unwrap();
    }
    assert_eq!(first.as_mut().take_output(), Some(40));
    assert_eq!(first.as_mut().take_output(), None);
    assert_eq!(second.as_mut().take_output(), Some(2));
}

#[test]
fn a_polling_task_can_wake_itself_without_starving_ready_peers() {
    static SCHEDULER: Scheduler<3> = Scheduler::new();
    let trace = RefCell::new(Vec::new());
    let mut rounds = 0;
    let mut busy = pin!(Task::new(poll_fn(|cx| {
        trace.borrow_mut().push('a');
        rounds += 1;
        if rounds == 4 {
            Poll::Ready(())
        } else {
            for _ in 0..100 {
                cx.waker().wake_by_ref();
            }
            Poll::Pending
        }
    })));
    let mut once = pin!(Task::new(async { trace.borrow_mut().push('b') }));
    let mut twice = pin!(Task::new(async { trace.borrow_mut().push('c') }));
    let mut scheduler = SCHEDULER.try_start().unwrap();
    scheduler.spawn(busy.as_mut()).unwrap();
    scheduler.spawn(once.as_mut()).unwrap();
    scheduler.spawn(twice.as_mut()).unwrap();
    assert!(scheduler.tick());
    assert_eq!(&*trace.borrow(), &['a']);
    scheduler.run().unwrap();
    assert_eq!(&*trace.borrow(), &['a', 'b', 'c', 'a', 'a', 'a']);
}

#[test]
fn only_the_woken_future_runs_and_notifications_coalesce() {
    static SCHEDULER: Scheduler<2> = Scheduler::new();
    let wake = RefCell::new(None);
    let polls = Cell::new(0);
    let mut sleeper = pin!(Task::new(poll_fn(|cx| {
        polls.set(polls.get() + 1);
        *wake.borrow_mut() = Some(cx.waker().clone());
        Poll::<()>::Pending
    })));
    let untouched = Cell::new(0);
    let mut peer = pin!(Task::new(poll_fn(|_| {
        untouched.set(untouched.get() + 1);
        Poll::<()>::Pending
    })));
    let mut scheduler = SCHEDULER.try_start().unwrap();
    scheduler.spawn(sleeper.as_mut()).unwrap();
    scheduler.spawn(peer.as_mut()).unwrap();
    assert_eq!(scheduler.run_until_idle(), Poll::Pending);
    assert_eq!(scheduler.run(), Err(Idle));
    for _ in 0..128 {
        assert!(!scheduler.tick());
        wake.borrow().as_ref().unwrap().wake_by_ref();
        for _ in 0..3 {
            wake.borrow().as_ref().unwrap().wake_by_ref();
        }
        assert!(scheduler.tick());
    }
    assert!(!scheduler.tick());
    assert_eq!((polls.get(), untouched.get()), (129, 1));
    assert_eq!(scheduler.len(), 2);
}

struct DropSignal<'a> {
    drops: &'a Cell<usize>,
    wake: &'a RefCell<Option<Waker>>,
}

impl Drop for DropSignal<'_> {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        if let Some(waker) = &*self.wake.borrow() {
            waker.wake_by_ref();
        }
    }
}

#[test]
fn cancellation_drops_pinned_futures_once_even_before_first_poll() {
    static SCHEDULER: Scheduler<2> = Scheduler::new();
    let wake = RefCell::new(None);
    let drops = Cell::new(0);
    let watch = || DropSignal {
        drops: &drops,
        wake: &wake,
    };
    let first_watch = watch();
    let mut first = pin!(Task::new(async {
        let _guard = first_watch;
        poll_fn(|cx| {
            *wake.borrow_mut() = Some(cx.waker().clone());
            Poll::<()>::Pending
        })
        .await;
    }));
    let next_watch = watch();
    let mut unpolled = pin!(Task::new(async {
        let _guard = next_watch;
        pending::<()>().await;
    }));
    let mut replacement = pin!(Task::new(ready(42)));
    {
        let mut scheduler = SCHEDULER.try_start().unwrap();
        scheduler.spawn(first.as_mut()).unwrap();
        scheduler.spawn(unpolled.as_mut()).unwrap();
        assert!(scheduler.tick());
        scheduler.cancel_all();
        scheduler.cancel_all();
        assert_eq!(drops.get(), 2);
        assert!(scheduler.is_empty());
        wake.borrow().as_ref().unwrap().wake_by_ref();
        assert!(!scheduler.tick());
        scheduler.spawn(replacement.as_mut()).unwrap();
        wake.borrow_mut().take().unwrap().wake();
        scheduler.run().unwrap();
    }
    assert_eq!(drops.get(), 2);
    assert_eq!(first.as_mut().take_output(), None);
    assert_eq!(unpolled.as_mut().take_output(), None);
    assert_eq!(replacement.as_mut().take_output(), Some(42));
}

#[test]
fn a_retained_waker_cannot_access_a_cancelled_scope() {
    static SCHEDULER: Scheduler<1> = Scheduler::new();
    let saved = RefCell::new(None);
    let drops = Cell::new(0);
    {
        let guard = DropSignal {
            drops: &drops,
            wake: &saved,
        };
        let mut task = pin!(Task::new(async {
            let _guard = guard;
            poll_fn(|cx| {
                *saved.borrow_mut() = Some(cx.waker().clone());
                Poll::<()>::Pending
            })
            .await;
        }));
        let mut scheduler = SCHEDULER.try_start().unwrap();
        scheduler.spawn(task.as_mut()).unwrap();
        assert_eq!(scheduler.run(), Err(Idle));
    }
    assert_eq!(drops.get(), 1);
    let late = saved.take().unwrap();
    let mut replacement = pin!(Task::new(pending::<()>()));
    let mut scheduler = SCHEDULER.try_start().unwrap();
    scheduler.spawn(replacement.as_mut()).unwrap();
    assert_eq!(scheduler.run(), Err(Idle));
    thread::spawn(move || late.wake()).join().unwrap();
    assert_eq!(scheduler.run(), Err(Idle));
    assert_eq!(scheduler.len(), 1);
    assert_eq!(drops.get(), 1);
}

#[test]
fn unwinding_a_poll_retires_only_the_panicking_future() {
    static SCHEDULER: Scheduler<2> = Scheduler::new();
    let mut bad = pin!(Task::new(poll_fn(|cx| -> Poll<()> {
        cx.waker().wake_by_ref();
        panic!("expected task failure");
    })));
    let mut good = pin!(Task::new(ready(7)));
    {
        let mut scheduler = SCHEDULER.try_start().unwrap();
        scheduler.spawn(bad.as_mut()).unwrap();
        scheduler.spawn(good.as_mut()).unwrap();
        assert!(catch_unwind(AssertUnwindSafe(|| scheduler.tick())).is_err());
        assert_eq!(scheduler.len(), 1);
        scheduler.run().unwrap();
    }
    assert_eq!(good.as_mut().take_output(), Some(7));
    let mut next = SCHEDULER.try_start().unwrap();
    assert_eq!(next.spawn(bad.as_mut()), Err(SpawnError::Finished));
}

struct Interrupt {
    wake: OnceLock<Waker>,
    notified: AtomicBool,
    parks: AtomicUsize,
}

impl Parker for Interrupt {
    fn unpark(&self) {
        self.notified.store(true, Ordering::Release);
    }

    fn park(&self) {
        // The event arrives after the last idle check and just before sleep.
        assert_eq!(self.parks.fetch_add(1, Ordering::Relaxed), 0);
        self.wake.get().unwrap().wake_by_ref();
        assert!(self.notified.swap(false, Ordering::Acquire));
    }
}

#[test]
fn wake_in_the_idle_to_sleep_window_resumes_the_runner() {
    static EVENT: Interrupt = Interrupt {
        wake: OnceLock::new(),
        notified: AtomicBool::new(false),
        parks: AtomicUsize::new(0),
    };
    static SCHEDULER: Scheduler<1> = Scheduler::with_parker(&EVENT);
    let mut future = pin!(Task::new(poll_fn(|cx| {
        if EVENT.wake.set(cx.waker().clone()).is_ok() {
            Poll::Pending
        } else {
            Poll::Ready(55)
        }
    })));
    {
        let mut scheduler = SCHEDULER.try_start().unwrap();
        scheduler.spawn(future.as_mut()).unwrap();
        scheduler.run().unwrap();
    }
    assert_eq!(future.as_mut().take_output(), Some(55));
    assert_eq!(EVENT.parks.load(Ordering::Relaxed), 1);
}

#[test]
fn a_wake_from_another_thread_during_poll_is_not_lost() {
    static SCHEDULER: Scheduler<1> = Scheduler::new();
    let (tx, rx) = mpsc::sync_channel::<Waker>(0);
    let published = Arc::new(AtomicUsize::new(0));
    let remote = published.clone();
    let worker = thread::spawn(move || {
        for n in 1..=500 {
            let wake = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            remote.store(n, Ordering::Relaxed);
            wake.wake();
        }
    });
    let mut n = 0;
    let mut task = pin!(Task::new(poll_fn(|cx| {
        assert_eq!(published.load(Ordering::Relaxed), n);
        if n == 500 {
            return Poll::Ready(n);
        }
        n += 1;
        tx.send(cx.waker().clone()).unwrap();
        Poll::Pending
    })));
    {
        let mut scheduler = SCHEDULER.try_start().unwrap();
        scheduler.spawn(task.as_mut()).unwrap();
        let start = std::time::Instant::now();
        while scheduler.run_until_idle().is_pending() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::yield_now();
        }
    }
    worker.join().unwrap();
    assert_eq!(task.as_mut().take_output(), Some(500));
}

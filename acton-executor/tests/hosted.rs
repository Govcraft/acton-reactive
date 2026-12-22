//! Acton's standard-library host, with no external runtime.
#![cfg(feature = "std")]

use acton_executor::runtime::{
    self, mpsc,
    task::{self, JoinError, TaskTracker},
    time::{interval, sleep, sleep_until, timeout, timeout_at, Elapsed, Timeout},
    Builder, Handle, Runtime,
};
use std::{
    cell::Cell,
    future::{pending, poll_fn, ready, Future},
    pin::pin,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(5);
fn local() -> Runtime {
    Builder::new_current_thread().build().unwrap()
}

#[test]
fn current_thread_services_owned_tasks_and_a_borrowed_root_across_calls() {
    let rt = local();
    let caller = thread::current().id();
    let result = Rc::new(Cell::new(0));
    let mut spawned = None;
    rt.block_on(async {
        assert!(Handle::try_current().is_some());
        result.set(35);
        spawned = Some(runtime::spawn(async move {
            assert_eq!(thread::current().id(), caller);
            let nested = runtime::spawn(async { 7 });
            nested.await.unwrap()
        }));
    });
    let child = spawned.unwrap();
    assert!(!child.is_finished());
    assert!(Handle::try_current().is_none());
    rt.block_on(async {
        result.set(result.get() + child.await.unwrap());
    });
    assert_eq!(result.get(), 42);
}

#[test]
fn two_workers_can_poll_independent_tasks_simultaneously() {
    let rt = Builder::new_multi_thread()
        .worker_threads(2)
        .build()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel();
    let first = rt.spawn(async move {
        tx.send(thread::current().id()).unwrap();
        wait.recv_timeout(LIMIT).unwrap();
    });
    let id = rx.recv_timeout(LIMIT).unwrap();
    let peer = rt.spawn(async move {
        let me = thread::current().id();
        go.send(()).unwrap();
        me
    });
    assert_ne!(id, rt.block_on(peer).unwrap());
    rt.block_on(first).unwrap();
}

#[test]
fn repeated_bursts_use_all_workers_and_resume_yielding_jobs() {
    let rt = Builder::new_multi_thread()
        .worker_threads(4)
        .build()
        .unwrap();
    let (started, arrivals) = std::sync::mpsc::channel();
    for _ in 0..16 {
        let mut jobs = Vec::new();
        for _ in 0..4 {
            let (release, gate) = std::sync::mpsc::channel();
            let signal = started.clone();
            let job = rt.spawn(async move {
                task::yield_now().await;
                signal.send(thread::current().id()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
                task::yield_now().await;
            });
            jobs.push((release, job));
        }
        let mut workers = Vec::new();
        for _ in 0..4 {
            let worker = arrivals.recv_timeout(LIMIT).unwrap();
            assert!(!workers.contains(&worker));
            workers.push(worker);
        }
        for (release, job) in jobs {
            release.send(()).unwrap();
            assert_eq!(rt.block_on(timeout(LIMIT, job)), Ok(Ok(())));
        }
    }
}

#[test]
fn two_drivers_can_share_one_worker_across_bursts_and_idle_wakes() {
    let rt = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let rt = &rt;
        let start = &start;
        for id in 0..2 {
            scope.spawn(move || {
                start.wait();
                rt.block_on(timeout(LIMIT, async {
                    for round in 0..512 {
                        let value = (id, round);
                        assert_eq!(rt.spawn(ready(value)).await, Ok(value));
                        if round % 32 == 0 {
                            let (tx, mut rx) = mpsc::channel(1);
                            let receiver = rt.spawn(async move { rx.recv().await });
                            task::yield_now().await;
                            tx.send(value).await.unwrap();
                            assert_eq!(receiver.await, Ok(Some(value)));
                            let cancelled = rt.spawn(pending::<()>());
                            cancelled.abort();
                            assert_eq!(cancelled.await, Err(JoinError::Cancelled));
                        }
                    }
                }))
                .unwrap();
            });
        }
    });
}

#[test]
fn concurrent_callers_receive_their_own_replies_across_worker_handoffs() {
    // Mix a steady stream of short exchanges with abandoned requests.
    // Closing one reply channel must not strand another driver or the server.
    for workers in [1, 4] {
        let rt = Builder::new_multi_thread()
            .worker_threads(workers)
            .build()
            .unwrap();
        let (requests, mut inbox) = mpsc::channel::<(usize, mpsc::Sender<usize>)>(2);
        let server = rt.spawn(async move {
            let mut delivered = 0;
            while let Some((value, reply)) = inbox.recv().await {
                if reply.try_send(value).is_ok() {
                    delivered += 1;
                }
            }
            delivered
        });
        let start = Barrier::new(4);
        thread::scope(|scope| {
            let (start, rt, requests) = (&start, &rt, &requests);
            for client in 0..4 {
                scope.spawn(move || {
                    start.wait();
                    rt.block_on(timeout(LIMIT, async {
                        for turn in 0..256 {
                            let value = client * 256 + turn;
                            let (reply, mut pending) = mpsc::channel(1);
                            if turn % 16 == 0 {
                                pending.close();
                            }
                            requests.send((value, reply)).await.unwrap();
                            let expected = (turn % 16 != 0).then_some(value);
                            assert_eq!(pending.recv().await, expected);
                        }
                    }))
                    .unwrap();
                });
            }
        });
        drop(requests);
        assert_eq!(rt.block_on(timeout(LIMIT, server)), Ok(Ok(4 * 240)));
    }
}

#[test]
fn remote_spawns_wake_a_parked_current_thread_driver() {
    let rt = local();
    let (tx, rx) = mpsc::channel(1);
    let handle = rt.handle().clone();
    let barrier = Arc::new(Barrier::new(2));
    let go = barrier.clone();
    let other = thread::spawn(move || {
        go.wait();
        drop(handle.spawn(async move { tx.send(42).await.unwrap() }));
    });
    let mut rx = rx;
    rt.block_on(async move {
        barrier.wait();
        assert_eq!(timeout(LIMIT, rx.recv()).await, Ok(Some(42)));
        assert_eq!(rx.recv().await, None);
    });
    other.join().unwrap();
}

#[test]
fn concurrent_wakes_never_create_overlapping_polls_or_lose_the_last_wake() {
    let rt = Builder::new_multi_thread()
        .worker_threads(4)
        .build()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel::<Waker>(0);
    let remote = thread::spawn(move || {
        for _ in 0..512 {
            let waker = rx.recv_timeout(LIMIT).unwrap();
            waker.wake_by_ref();
            waker.wake();
        }
    });
    let mut count = 0;
    let job = rt.spawn(poll_fn(move |cx| {
        if count == 512 {
            return Poll::Ready(count);
        }
        count += 1;
        tx.send(cx.waker().clone()).unwrap();
        Poll::Pending
    }));
    assert_eq!(rt.block_on(timeout(LIMIT, job)), Ok(Ok(512)));
    remote.join().unwrap();
}

#[test]
fn retained_wakers_and_abort_handles_cannot_reach_a_later_task() {
    let rt = local();
    let mut original = rt.spawn(poll_fn(|cx| Poll::Ready(cx.waker().clone())));
    let stale = rt.block_on(&mut original).unwrap();

    let polls = Arc::new(AtomicUsize::new(0));
    let observed = polls.clone();
    let replacement = rt.spawn(poll_fn(move |_| {
        observed.fetch_add(1, Ordering::Relaxed);
        Poll::<()>::Pending
    }));
    rt.block_on(task::yield_now());
    assert_eq!(polls.load(Ordering::Relaxed), 1);
    stale.wake();
    rt.block_on(task::yield_now());
    assert_eq!(polls.load(Ordering::Relaxed), 1);
    original.abort();
    rt.block_on(task::yield_now());
    assert!(!replacement.is_finished());
    replacement.abort();
    assert_eq!(rt.block_on(replacement), Err(JoinError::Cancelled));
}

#[test]
fn ready_tasks_take_turns_and_duplicate_wakes_coalesce() {
    let rt = local();
    let events = Arc::new(Mutex::new(Vec::new()));
    let log = events.clone();
    let mut polls = 0;
    let task = rt.spawn(poll_fn(move |cx| {
        polls += 1;
        log.lock().unwrap().push('A');
        if polls == 1 {
            for _ in 0..8 {
                cx.waker().wake_by_ref();
            }
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }));
    let log = events.clone();
    drop(rt.spawn(async move { log.lock().unwrap().push('B') }));
    rt.block_on(task).unwrap();
    assert_eq!(*events.lock().unwrap(), ['A', 'B', 'A']);
}

#[test]
fn a_worker_returns_a_self_waking_job_to_the_back_of_the_fifo() {
    let rt = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    let first = rt.spawn(async {
        for i in 0..32 {
            let peer = runtime::spawn(ready(i));
            task::yield_now().await;
            assert!(peer.is_finished());
            assert_eq!(peer.await, Ok(i));
        }
    });
    assert_eq!(rt.block_on(timeout(LIMIT, first)), Ok(Ok(())));
}

#[test]
fn waking_a_matching_task_in_another_pool_is_not_a_self_wake() {
    let first = local();
    let second = local();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut sent = false;
    let target = first.spawn(poll_fn(move |cx| {
        if sent {
            return Poll::Ready(42);
        }
        tx.send(cx.waker().clone()).unwrap();
        sent = true;
        Poll::Pending
    }));
    first.turn();
    let other = rx.try_recv().unwrap();
    let source = second.spawn(async move { other.wake() });
    second.block_on(source).unwrap();
    first.turn();
    assert!(target.is_finished());
    assert_eq!(first.block_on(target), Ok(42));
}

#[test]
fn self_wakes_do_not_override_an_abort_during_the_poll() {
    let rt = local();
    let (tx, rx) = std::sync::mpsc::channel::<Arc<task::JoinHandle<()>>>();
    let job = Arc::new(rt.spawn(poll_fn(move |cx| {
        cx.waker().wake_by_ref();
        rx.try_recv().unwrap().abort();
        cx.waker().wake_by_ref();
        Poll::Pending
    })));
    tx.send(job.clone()).unwrap();
    rt.turn();
    let job = Arc::try_unwrap(job).unwrap();
    assert!(job.is_finished());
    assert_eq!(rt.block_on(job), Err(JoinError::Cancelled));
}

#[test]
fn a_group_counts_its_task_through_destruction_even_before_the_first_poll() {
    struct CheckCount(TaskTracker);
    impl Drop for CheckCount {
        fn drop(&mut self) {
            assert_eq!(self.0.len(), 1);
        }
    }

    let rt = local();
    let group = TaskTracker::new();
    let guard = CheckCount(group.clone());
    let job = group.spawn_on(
        async move {
            pending::<()>().await;
            drop(guard);
        },
        rt.handle(),
    );
    group.close();
    job.abort();
    assert_eq!(rt.block_on(job), Err(JoinError::Cancelled));
    assert!(group.is_empty());
}

#[test]
fn tracked_tasks_finish_on_abort_detach_and_panic() {
    let rt = local();
    let tasks = TaskTracker::default();
    let early = tasks.spawn_on(pending::<()>(), rt.handle());
    early.abort();
    let late = tasks.spawn_on(pending::<()>(), rt.handle());
    let failed = tasks.spawn_on(async { panic!("failed task") }, rt.handle());
    let (tx, mut rx) = mpsc::channel(1);
    drop(tasks.spawn_on(async move { tx.send(7).await.unwrap() }, rt.handle()));
    assert_eq!(tasks.len(), 4);
    assert!(tasks.close());
    assert!(!tasks.close());
    rt.block_on(async {
        assert_eq!(rx.recv().await, Some(7));
        assert!(!late.is_finished());
        late.abort();
        assert_eq!(failed.await, Err(JoinError::Panicked));
        assert_eq!(early.await, Err(JoinError::Cancelled));
        assert_eq!(late.await, Err(JoinError::Cancelled));
        timeout(LIMIT, tasks.wait()).await.unwrap();
        assert!(tasks.is_empty());
        assert_eq!(runtime::spawn(ready(42)).await, Ok(42));
    });
}

struct DropCount(Arc<AtomicUsize>);
impl Drop for DropCount {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn a_borrow_across_yields_survives_task_table_growth() {
    let rt = local();
    let job = rt.spawn(async {
        let data = [42_u8; 128];
        let slice = std::hint::black_box(&data[..]);
        for _ in 0..128 {
            drop(runtime::spawn(ready(())));
        }
        task::yield_now().await;
        assert_eq!(slice.as_ptr(), data.as_ptr());
        slice[0]
    });
    assert_eq!(rt.block_on(job), Ok(42));
}

#[test]
fn a_panicking_future_destructor_fails_the_join_and_discards_its_output() {
    struct FailsOnDrop(Arc<AtomicUsize>);
    impl Future for FailsOnDrop {
        type Output = DropCount;
        fn poll(self: std::pin::Pin<&mut Self>, _: &mut Context<'_>) -> Poll<DropCount> {
            Poll::Ready(DropCount(self.0.clone()))
        }
    }
    impl Drop for FailsOnDrop {
        fn drop(&mut self) {
            panic!("failed to drop the future");
        }
    }
    let rt = local();
    let drops = Arc::new(AtomicUsize::new(0));
    let ready = rt.spawn(FailsOnDrop(drops.clone()));
    assert!(matches!(rt.block_on(ready), Err(JoinError::Panicked)));
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    let cancelled = rt.spawn(FailsOnDrop(drops.clone()));
    cancelled.abort();
    assert!(matches!(rt.block_on(cancelled), Err(JoinError::Panicked)));
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn an_absolute_deadline_does_not_restart_when_another_stage_begins() {
    let rt = Builder::new_current_thread().build().unwrap();
    let deadline = Instant::now();
    let ready_stage: Timeout<_> = timeout_at(deadline, ready(17));
    assert_eq!(rt.block_on(ready_stage), Ok(17));
    assert_eq!(
        rt.block_on(timeout_at(deadline, pending::<()>())),
        Err(Elapsed)
    );
}

#[test]
fn timeouts_store_one_operation_and_drop_it_as_soon_as_the_deadline_wins() {
    let drops = Arc::new(AtomicUsize::new(0));
    let token = DropCount(drops.clone());
    let work = [7_u8; 4096];
    let operation = async move {
        pending::<()>().await;
        drop(token);
        work[0]
    };
    let size = size_of_val(&operation);
    let timed = timeout(Duration::ZERO, operation);
    let total = size_of_val(&timed);
    assert!(
        total < size + 128,
        "timed {total} bytes for {size} bytes of work"
    );
    let mut timed = pin!(timed);
    let result = timed.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    assert_eq!(result, Poll::Ready(Err(Elapsed)));
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn closing_a_group_prevents_late_startup_but_keeps_admitted_work() {
    let rt = local();
    let tasks = TaskTracker::new();
    let admitted = tasks.try_spawn_on(ready(7), rt.handle()).unwrap();
    tasks.close();
    let drops = Arc::new(AtomicUsize::new(0));
    let token = DropCount(drops.clone());
    let rejected = tasks.try_spawn_on(async move { drop(token) }, rt.handle());
    assert!(rejected.is_none());
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(tasks.len(), 1);
    rt.block_on(tasks.wait());
    assert_eq!(rt.block_on(admitted), Ok(7));
}

#[test]
fn a_sender_can_retire_an_inbox_before_its_consumer_starts() {
    let (sender, mut inbox) = mpsc::channel(1);
    sender.try_send(1).unwrap();
    assert!(sender.close());
    assert!(!sender.close());
    assert_eq!(
        sender.try_send(2),
        Err(mpsc::error::TrySendError::Closed(2))
    );
    assert_eq!(inbox.try_recv(), Ok(1));
    assert_eq!(inbox.try_recv(), Err(mpsc::error::TryRecvError::Closed));
}

#[test]
fn owner_shutdown_drops_pending_futures_and_rejects_late_work() {
    let runner = local();
    let rt = local();
    let handle = rt.handle().clone();
    let count = Arc::new(AtomicUsize::new(0));
    let token = DropCount(count.clone());
    let task = rt.spawn(async move {
        let _token = token;
        pending::<()>().await;
    });
    rt.block_on(task::yield_now());
    drop(rt);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    assert!(task.is_finished());
    assert_eq!(runner.block_on(task), Err(JoinError::Cancelled));
    let rejected = handle.spawn(ready(3));
    assert_eq!(runner.block_on(rejected), Err(JoinError::Cancelled));
}

#[test]
fn detached_worker_can_drop_its_runtime_without_joining_itself() {
    let rt = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    let handle = rt.handle().clone();
    let (tx, rx) = std::sync::mpsc::channel();
    drop(handle.spawn(async move {
        drop(rt);
        tx.send(()).unwrap();
    }));
    rx.recv_timeout(LIMIT).unwrap();
    assert_eq!(
        local().block_on(handle.spawn(ready(()))),
        Err(JoinError::Cancelled)
    );
}

struct Counter(AtomicUsize);
impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn tracker_waits_survive_new_work_between_notification_and_poll() {
    let rt = local();
    let group = TaskTracker::new();
    let first = Arc::new(Counter(AtomicUsize::new(0)));
    let second = Arc::new(Counter(AtomicUsize::new(0)));
    let old = Waker::from(first.clone());
    let new = Waker::from(second.clone());
    let mut first_wait = pin!(group.wait());
    let mut cx = Context::from_waker(&old);
    assert!(first_wait.as_mut().poll(&mut cx).is_pending());
    group.close();
    assert_eq!(first.0.load(Ordering::Relaxed), 1);

    // Unlike try_spawn_on, spawn_on still accepts work after close.
    let job = group.spawn_on(ready(()), rt.handle());
    let mut second_wait = pin!(group.wait());
    assert!(second_wait
        .as_mut()
        .poll(&mut Context::from_waker(&new))
        .is_pending());
    assert!(first_wait.as_mut().poll(&mut cx).is_pending());
    {
        let mut cancelled = pin!(group.wait());
        assert!(cancelled.as_mut().poll(&mut cx).is_pending());
    }
    rt.block_on(job).unwrap();
    assert_eq!(first.0.load(Ordering::Relaxed), 2);
    assert_eq!(second.0.load(Ordering::Relaxed), 1);
    assert!(first_wait.as_mut().poll(&mut cx).is_ready());
    assert!(second_wait.as_mut().poll(&mut cx).is_ready());
}

#[test]
fn joining_from_a_new_task_replaces_the_waiter_and_delivers_non_sync_output() {
    let rt = local();
    let first = Arc::new(Counter(AtomicUsize::new(0)));
    let last = Arc::new(Counter(AtomicUsize::new(0)));
    let mut job = pin!(rt.spawn(ready(Cell::new(42))));
    for waiter in [&first, &last] {
        let wake = Waker::from(waiter.clone());
        assert!(job
            .as_mut()
            .poll(&mut Context::from_waker(&wake))
            .is_pending());
    }
    assert_eq!(Arc::strong_count(&first), 1);
    assert!(!job.is_finished());
    rt.block_on(task::yield_now());
    assert!(job.is_finished());
    assert_eq!(first.0.load(Ordering::Relaxed), 0);
    assert_eq!(last.0.load(Ordering::Relaxed), 1);
    assert_eq!(rt.block_on(job.as_mut()).unwrap().get(), 42);
    assert!(job.is_finished());
}

#[test]
fn detaching_releases_the_join_waker_and_discards_the_output_once() {
    let rt = local();
    let wake = Arc::new(Counter(AtomicUsize::new(0)));
    let drops = Arc::new(AtomicUsize::new(0));
    {
        let mut job = pin!(rt.spawn(ready(DropCount(drops.clone()))));
        let waker = Waker::from(wake.clone());
        assert!(job
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        assert_eq!(Arc::strong_count(&wake), 3);
    }
    assert_eq!(Arc::strong_count(&wake), 1);
    assert_eq!(drops.load(Ordering::Relaxed), 0);
    rt.block_on(task::yield_now());
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(wake.0.load(Ordering::Relaxed), 0);
}

#[test]
fn a_retained_task_waker_cannot_keep_a_detached_result_alive() {
    let rt = local();
    for before_poll in [true, false] {
        let drops = Arc::new(AtomicUsize::new(0));
        let observed = drops.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut handle = Some(rt.spawn(poll_fn(move |cx| {
            tx.send(cx.waker().clone()).unwrap();
            Poll::Ready(DropCount(observed.clone()))
        })));
        if before_poll {
            drop(handle.take());
        }
        rt.turn();
        let stale = rx.try_recv().unwrap();
        assert_eq!(drops.load(Ordering::Relaxed), usize::from(before_poll));
        drop(handle);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        stale.wake();
        rt.turn();
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn cancelling_a_timer_drops_its_waker_and_an_earlier_timer_fires_first() {
    let wake = Arc::new(Counter(AtomicUsize::new(0)));
    let waker = Waker::from(wake.clone());
    {
        let mut long = pin!(sleep(Duration::from_secs(120)));
        assert!(long
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        assert_eq!(Arc::strong_count(&wake), 3);
        let before = Instant::now();
        local().block_on(async {
            assert_eq!(timeout(Duration::ZERO, ready(7)).await, Ok(7));
            let due = before + Duration::from_millis(2);
            sleep_until(due).await;
            assert!(Instant::now() >= due);
            assert_eq!(
                timeout(Duration::from_millis(1), pending::<()>()).await,
                Err(Elapsed)
            );
            let mut clock = interval(Duration::from_millis(1));
            let start = clock.tick().await;
            assert_eq!(clock.tick().await - start, Duration::from_millis(1));
        });
    }
    assert_eq!(Arc::strong_count(&wake), 2);
    assert_eq!(wake.0.load(Ordering::Relaxed), 0);
}

#[test]
fn cancelling_the_earliest_deadline_preserves_later_timers() {
    let rt = local();
    {
        let mut discarded = pin!(sleep(Duration::from_millis(2)));
        let _ = discarded
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
    }
    let due = Instant::now() + Duration::from_millis(4);
    rt.block_on(sleep_until(due));
    assert!(Instant::now() >= due);
}

#[test]
fn close_releases_pending_senders_and_preserves_the_backlog() {
    let rt = local();
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(1).unwrap();
    let peer = tx.clone();
    let waiter = rt.spawn(async move { peer.send(2).await });
    rt.block_on(async {
        task::yield_now().await;
        assert!(!waiter.is_finished());
        rx.close();
        assert_eq!(waiter.await.unwrap().unwrap_err().0, 2);
        tx.closed().await;
        assert_eq!(rx.recv().await, Some(1));
        assert_eq!(rx.recv().await, None);
    });
}

#[test]
fn dropping_a_receiver_releases_messages_that_keep_their_own_sender_alive() {
    struct Message {
        _address: mpsc::Sender<Self>,
        _token: DropCount,
    }
    let (tx, rx) = mpsc::channel(1);
    let drops = Arc::new(AtomicUsize::new(0));
    assert!(tx
        .try_send(Message {
            _address: tx.clone(),
            _token: DropCount(drops.clone())
        })
        .is_ok());
    drop(tx);
    drop(rx);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

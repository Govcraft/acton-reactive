//! A host event loop drives a runtime in turns and never waits inside it.
#![cfg(feature = "std")]

use acton_executor::runtime::{
    self, mpsc,
    task::{yield_now, JoinError},
    time::sleep,
    Builder, Runtime,
};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc as std_mpsc, Arc,
    },
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

fn local() -> Runtime {
    Builder::new_current_thread().build().unwrap()
}

/// Installs a hook that counts its calls.
fn hooked(rt: &Runtime) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    rt.on_wake(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    calls
}

#[test]
fn a_turn_runs_every_ready_task_and_leaves_parked_ones_alone() {
    let rt = local();
    let (tx, mut rx) = mpsc::channel::<u32>(1);
    let first = rt.spawn(async { 1 });
    let second = rt.spawn(async {
        yield_now().await;
        2
    });
    let parked = rt.spawn(async move { rx.recv().await });
    assert!(!first.is_finished() && !second.is_finished());

    assert_eq!(rt.turn(), None);
    assert!(first.is_finished() && second.is_finished());
    assert!(!parked.is_finished());

    tx.try_send(3).unwrap();
    assert!(!parked.is_finished());
    assert_eq!(rt.turn(), None);
    assert_eq!(rt.block_on(parked), Ok(Some(3)));
}

#[test]
fn work_arriving_between_turns_calls_the_hook_once_until_the_next_turn() {
    let rt = local();
    let calls = hooked(&rt);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let (tx, mut rx) = mpsc::channel::<u32>(4);
    let reader = rt.spawn(async move {
        let mut sum = 0;
        while let Some(value) = rx.recv().await {
            sum += value;
        }
        sum
    });
    drop(rt.spawn(async {}));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    assert_eq!(rt.turn(), None);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // The reader is parked. Each send wakes it, yet the host is told once.
    tx.try_send(2).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    tx.try_send(3).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    assert_eq!(rt.turn(), None);
    drop(tx);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(rt.turn(), None);
    assert_eq!(rt.block_on(reader), Ok(5));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn tasks_that_wake_each_other_inside_a_turn_do_not_call_the_hook() {
    let rt = local();
    let (tx, mut rx) = mpsc::channel::<u32>(1);
    let reader = rt.spawn(async move { rx.recv().await });
    assert_eq!(rt.turn(), None);
    let calls = hooked(&rt);

    let writer = rt.handle().clone();
    drop(rt.spawn(async move {
        tx.send(7).await.unwrap();
        drop(writer.spawn(async {}));
    }));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(rt.turn(), None);
    assert!(reader.is_finished());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn work_queued_before_the_hook_is_installed_is_announced() {
    let rt = local();
    let task = rt.spawn(async { 9 });
    let calls = hooked(&rt);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(rt.turn(), None);
    assert!(task.is_finished());

    // With nothing queued, installing a hook is silent.
    let again = hooked(&rt);
    assert_eq!(again.load(Ordering::SeqCst), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_task_that_always_has_more_to_do_gets_a_bounded_turn() {
    let rt = local();
    let polls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&polls);
    let spinner = rt.spawn(async move {
        loop {
            count.fetch_add(1, Ordering::SeqCst);
            yield_now().await;
        }
    });
    let calls = hooked(&rt);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    assert_eq!(rt.turn(), Some(Duration::ZERO));
    let after_one = polls.load(Ordering::SeqCst);
    assert!(after_one > 0);
    assert_eq!(rt.turn(), Some(Duration::ZERO));
    assert_eq!(polls.load(Ordering::SeqCst), after_one * 2);
    // The return value reported the remaining work. The hook stays quiet.
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    spinner.abort();
    assert_eq!(rt.turn(), None);
    assert_eq!(rt.block_on(spinner), Err::<(), _>(JoinError::Cancelled));
}

#[test]
fn work_left_behind_by_block_on_is_announced_when_it_returns() {
    let rt = local();
    let calls = hooked(&rt);
    let mut left = None;
    rt.block_on(async {
        left = Some(runtime::spawn(async { 4 }));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    });
    let left = left.unwrap();
    assert!(!left.is_finished());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(rt.turn(), None);
    assert!(left.is_finished());

    // A call that leaves nothing behind is silent.
    rt.block_on(async {});
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn an_expired_timer_reaches_a_parked_task_through_the_hook() {
    let rt = local();
    let (woke, hook) = std_mpsc::channel();
    let sleeper = rt.spawn(sleep(Duration::from_millis(20)));
    assert_eq!(rt.turn(), None);
    assert!(!sleeper.is_finished());

    rt.on_wake(move || woke.send(()).unwrap());
    hook.recv_timeout(LIMIT)
        .expect("the timer thread asks the host for a turn");
    assert!(!sleeper.is_finished());
    assert_eq!(rt.turn(), None);
    assert!(sleeper.is_finished());
}

#[test]
fn a_runtime_with_workers_polls_its_own_tasks_and_never_asks_for_a_turn() {
    let rt = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    let calls = hooked(&rt);
    let task = rt.spawn(async {
        yield_now().await;
        6
    });
    assert_eq!(rt.turn(), None);
    assert_eq!(rt.block_on(task), Ok(6));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
#[should_panic(expected = "cannot take a turn inside an Acton runtime")]
fn a_turn_inside_a_runtime_is_refused() {
    let outer = local();
    let inner = local();
    outer.block_on(async {
        inner.turn();
    });
}

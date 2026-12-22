//! Host synchronization without a runtime, sleeps or timing assumptions.
#![cfg(feature = "std")]

use std::{
    future::Future,
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier,
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use acton_executor::runtime::sync::{
    watch, CancellationToken, SetOnce, WaitForCancellationFutureOwned,
};

#[derive(Default)]
struct WakeCount(AtomicUsize);

impl WakeCount {
    fn count(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

struct Signal(thread::Thread);

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

// The timeout is a deadlock guard. A wake racing the first park remains latched.
fn complete<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(Signal(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "missing notification");
        thread::park_timeout(remaining);
    }
}

#[test]
fn pending_waiters_are_worker_safe_and_release_their_wakers_on_drop() {
    fn drop_waiter(future: impl Future + Send + Sync) {
        let counter = Arc::new(WakeCount::default());
        {
            let waker = Waker::from(counter.clone());
            let mut waiter = pin!(future);
            assert!(waiter
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        assert_eq!(Arc::strong_count(&counter), 1);
        assert_eq!(counter.count(), 0);
    }

    let (sender, mut receiver) = watch::channel(false);
    let token = CancellationToken::new();
    let cell = SetOnce::new();
    drop_waiter(receiver.changed());
    drop_waiter(receiver.wait_for(|ready| *ready));
    drop_waiter(token.cancelled());
    drop_waiter(token.clone().cancelled_owned());
    drop_waiter(cell.wait());

    sender.send(true).unwrap();
    complete(receiver.changed()).unwrap();
    token.cancel();
    complete(token.cancelled_owned());
    cell.set(11).unwrap();
    assert_eq!(*complete(cell.wait()), 11);
}

#[test]
fn setting_a_cell_wakes_every_waiter_and_preserves_the_first_result() {
    let cell = SetOnce::new();
    let counter = Arc::new(WakeCount::default());
    let waker = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&waker);
    let mut first = pin!(cell.wait());
    let mut second = pin!(cell.wait());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());

    cell.set("winner").unwrap();
    assert_eq!(cell.set("late"), Err("late"));
    assert_eq!(counter.count(), 2);
    assert_eq!(*complete(first), "winner");
    assert_eq!(*complete(second), "winner");
    assert_eq!(cell.get(), Some(&"winner"));
    assert_eq!(*complete(cell.wait()), "winner");
}

#[test]
fn concurrent_publishers_agree_on_the_same_result() {
    let cell = SetOnce::new();
    let start = Barrier::new(8);
    thread::scope(|scope| {
        for contender in 0..8 {
            let (cell, start) = (&cell, &start);
            scope.spawn(move || {
                start.wait();
                let won = cell.set(contender).is_ok();
                assert_eq!(won, *complete(cell.wait()) == contender);
            });
        }
    });
    assert!(cell.get().is_some());
}

#[test]
fn slow_watchers_coalesce_updates_and_clones_track_progress_independently() {
    let (sender, mut first) = watch::channel(0);
    let initial = first.borrow();
    sender.send(1).unwrap();
    let mut second = first.clone();
    assert_eq!(sender.receiver_count(), 2);
    assert_eq!(*first.borrow_and_update(), 1);
    assert_eq!(first.has_changed(), Ok(false));
    assert_eq!(second.has_changed(), Ok(true));

    assert!(!sender.send_if_modified(|_| false));
    assert_eq!(first.has_changed(), Ok(false));
    sender.send_modify(|value| *value += 1);
    assert_eq!(sender.send_replace(3), 2);
    complete(second.changed()).unwrap();
    assert_eq!(*second.borrow(), 3);
    assert_eq!(second.has_changed(), Ok(false));
    assert_eq!(first.has_changed(), Ok(true));
    assert_eq!(*initial, 0);
    drop(second);
    assert_eq!(sender.receiver_count(), 1);
    drop(first);
    assert_eq!(sender.receiver_count(), 0);
}

#[test]
fn subscribers_observe_the_latest_value_published_while_no_one_listened() {
    let sender = watch::Sender::new(1);
    assert_eq!(sender.receiver_count(), 0);
    assert_eq!(sender.send(2), Err(watch::SendError(2)));
    assert_eq!(*sender.borrow(), 1);
    assert_eq!(sender.send_replace(3), 1);
    sender.send_modify(|v| *v += 1);
    let mut receiver = sender.subscribe();
    assert_eq!(receiver.has_changed(), Ok(false));
    assert_eq!(
        *complete(receiver.wait_for(|value| *value == 4)).unwrap(),
        4
    );
}

#[test]
fn an_observed_publisher_releases_the_snapshot_with_the_last_observer() {
    let value = Arc::new(1);
    let (sender, receiver) = watch::channel(value.clone());
    let observed = sender.into_observed();
    let last = receiver.clone();
    drop(receiver);
    assert_eq!(Arc::strong_count(&value), 2);
    assert!(observed.upgrade().is_some());
    drop(last);
    assert_eq!(Arc::strong_count(&value), 1);
    assert!(observed.upgrade().is_none());
}

#[test]
fn an_observed_publisher_keeps_the_channel_open_and_wakes_waiters_on_drop() {
    let (sender, mut receiver) = watch::channel(1);
    let observed = sender.into_observed();
    assert_eq!(receiver.has_changed(), Ok(false));
    observed.upgrade().unwrap().send(2).unwrap();
    complete(receiver.changed()).unwrap();
    assert_eq!(*receiver.borrow(), 2);
    let counter = Arc::new(WakeCount::default());
    let waker = Waker::from(counter.clone());
    let mut waiting = pin!(receiver.changed());
    assert!(waiting
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(observed);
    assert_eq!(counter.count(), 1);
    assert_eq!(complete(waiting), Err(watch::RecvError));
}

#[test]
fn an_ordinary_publisher_can_subscribe_again_after_observers_leave() {
    let (sender, receiver) = watch::channel(1);
    let observed = sender.clone().into_observed();
    drop(receiver);
    assert!(observed.upgrade().is_none());
    let receiver = sender.subscribe();
    drop(sender);
    observed.upgrade().unwrap().send(2).unwrap();
    drop(observed);
    assert_eq!(*receiver.borrow(), 2);
    assert_eq!(receiver.has_changed(), Err(watch::RecvError));
}

#[test]
fn an_unseen_final_update_precedes_closure() {
    let (sender, mut receiver) = watch::channel(0);
    let last = sender.clone();
    drop(sender);
    assert_eq!(receiver.has_changed(), Ok(false));
    last.send(7).unwrap();
    drop(last);

    assert_eq!(receiver.has_changed(), Err(watch::RecvError));
    complete(receiver.changed()).unwrap();
    assert_eq!(*receiver.borrow(), 7);
    assert_eq!(complete(receiver.changed()), Err(watch::RecvError));
    assert_eq!(*complete(receiver.wait_for(|v| *v == 7)).unwrap(), 7);
    assert_eq!(
        complete(receiver.wait_for(|v| *v == 8)).unwrap_err(),
        watch::RecvError
    );
}

#[test]
fn unmodified_values_do_not_wake_waiters_and_final_sender_drop_does() {
    let (sender, mut receiver) = watch::channel(0);
    let counter = Arc::new(WakeCount::default());
    let waker = Waker::from(counter.clone());
    let mut waiting = pin!(receiver.changed());
    assert!(waiting
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    assert!(!sender.send_if_modified(|_| false));
    assert_eq!(counter.count(), 0);
    drop(sender);
    assert_eq!(counter.count(), 1);
    assert_eq!(complete(waiting), Err(watch::RecvError));
}

#[test]
fn predicates_can_trigger_a_new_publication_without_losing_it() {
    let (sender, mut receiver) = watch::channel(false);
    let final_state = complete(receiver.wait_for(|ready| {
        if !ready {
            sender.send(true).unwrap();
        }
        *ready
    }));
    assert!(*final_state.unwrap());
}

#[test]
fn concurrent_modifications_are_serialized_and_the_final_state_survives_close() {
    let (sender, mut receiver) = watch::channel(0);
    thread::scope(|scope| {
        for _ in 0..4 {
            let sender = sender.clone();
            scope.spawn(move || {
                for _ in 0..500 {
                    sender.send_modify(|value| *value += 1);
                }
            });
        }
        drop(sender);
        let final_value = complete(receiver.wait_for(|v| *v == 2_000)).unwrap();
        assert_eq!(*final_value, 2_000);
    });
    assert_eq!(complete(receiver.changed()), Err(watch::RecvError));
}

#[test]
fn cancellation_follows_the_live_children_after_sibling_churn() {
    let root = CancellationToken::new();
    let branch = root.child_token();
    let mut keep = Vec::new();
    for _ in 0..4 {
        let children: Vec<_> = (0..2048).map(|_| branch.child_token()).collect();
        // Leave holes in the first slots and in the index, retain a few
        // descendants, and let every intermediate handle go.
        for child in children.iter().skip(1).step_by(257) {
            keep.push(child.child_token());
        }
        drop(children);
    }
    let sibling = root.child_token();
    drop(branch);
    assert!(keep.iter().all(|token| !token.is_cancelled()));
    root.cancel();
    assert!(keep.iter().all(CancellationToken::is_cancelled));
    assert!(sibling.is_cancelled());
}

#[test]
fn children_cancel_independently_and_survive_intermediate_drops() {
    let root = CancellationToken::new();
    let branch = root.child_token();
    let peer = root.child_token();
    let leaf = branch.child_token().child_token();
    let wait = leaf.clone().cancelled_owned();
    drop(leaf);
    let mut wait = pin!(wait);
    let counter = Arc::new(WakeCount::default());
    let waker = Waker::from(counter.clone());
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());

    branch.cancel();
    branch.cancel();
    assert_eq!(counter.count(), 1);
    complete(wait);
    assert!(branch.is_cancelled());
    assert!(branch.child_token().is_cancelled());
    assert!(!root.is_cancelled());
    assert!(!peer.is_cancelled());
    root.cancel();
    assert!(peer.is_cancelled());
}

#[test]
fn every_waiter_wakes_once_and_a_dropped_one_never() {
    let token = CancellationToken::new();
    let counters: [Arc<WakeCount>; 4] = std::array::from_fn(|_| Arc::default());
    let mut waits: Vec<_> = counters
        .iter()
        .map(|_| Box::pin(token.clone().cancelled_owned()))
        .collect();
    let poll = |wait: &mut Pin<Box<WaitForCancellationFutureOwned>>, counter: &Arc<WakeCount>| {
        let waker = Waker::from(counter.clone());
        let mut cx = Context::from_waker(&waker);
        wait.as_mut().poll(&mut cx).is_ready()
    };
    for (wait, counter) in waits.iter_mut().zip(&counters) {
        assert!(!poll(wait, counter));
    }
    // The first to register leaves, and another keeps its own place when it
    // is polled again with a different waker.
    drop(waits.remove(0));
    let later = Arc::<WakeCount>::default();
    assert!(!poll(&mut waits[0], &later));

    token.cancel();

    let woken: Vec<_> = counters.iter().map(|counter| counter.count()).collect();
    assert_eq!(woken, [0, 0, 1, 1]);
    assert_eq!(later.count(), 1);
    for (wait, counter) in waits.iter_mut().zip(&counters) {
        assert!(poll(wait, counter));
    }
}

#[test]
fn reusing_the_first_cancellation_slot_preserves_other_waiters() {
    let token = CancellationToken::new();
    let observe = |wait: &mut WaitForCancellationFutureOwned, counter: &Arc<WakeCount>| {
        let waker = Waker::from(counter.clone());
        assert!(Pin::new(wait)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
    };
    let [retired, original, updated, replacement] = std::array::from_fn(|_| Arc::default());
    let mut first = token.clone().cancelled_owned();
    let mut second = token.clone().cancelled_owned();
    observe(&mut first, &retired);
    observe(&mut second, &original);
    drop(first);

    // Re-polling the second waiter must preserve its existing registration
    // even with the inline slot empty.
    observe(&mut second, &updated);
    let mut third = token.clone().cancelled_owned();
    observe(&mut third, &replacement);
    assert_eq!(Arc::strong_count(&retired), 1);
    assert_eq!(Arc::strong_count(&original), 1);

    token.cancel();
    assert_eq!(retired.count(), 0);
    assert_eq!(original.count(), 0);
    assert_eq!(updated.count(), 1);
    assert_eq!(replacement.count(), 1);
    complete(second);
    complete(third);
}

#[test]
fn replacing_a_waiter_can_drop_a_waker_that_cancels_its_own_token() {
    struct CancelOnDrop(CancellationToken);
    impl Wake for CancelOnDrop {
        fn wake(self: Arc<Self>) {
            panic!("a replaced waker must never be called")
        }
    }
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }

    let token = CancellationToken::new();
    let mut wait = pin!(token.cancelled());
    {
        let first = Waker::from(Arc::new(CancelOnDrop(token.clone())));
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&first))
            .is_pending());
    }
    let counter = Arc::<WakeCount>::default();
    let replacement = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&replacement);
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    assert!(token.is_cancelled());
    assert_eq!(counter.count(), 1);
    assert!(wait.as_mut().poll(&mut cx).is_ready());
}

#[test]
fn a_token_that_nothing_cancels_stays_pending() {
    let never = CancellationToken::never();
    let mut waiting = pin!(never.cancelled());
    never.cancel();
    assert!(!never.is_cancelled());
    assert!(waiting
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());

    // A child of it is an ordinary token.
    let child = never.child_token();
    child.cancel();
    assert!(child.is_cancelled());
}

#[test]
fn racing_registration_never_leaves_a_live_child() {
    for _ in 0..16 {
        let root = CancellationToken::new();
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                root.cancel();
            });
            let before = root.child_token();
            barrier.wait();
            let during = root.child_token();
            complete(before.cancelled());
            complete(during.cancelled());
        });
    }
}

#[test]
fn deep_cancellation_and_cleanup_do_not_recurse() {
    let root = CancellationToken::new();
    let mut leaf = root.clone();
    for _ in 0..8_192 {
        leaf = leaf.child_token();
    }
    assert!(!leaf.is_cancelled());
    let caller = root.clone();
    let propagation = thread::spawn(move || caller.cancel());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !root.is_cancelled() {
        assert!(Instant::now() < deadline, "cancellation did not begin");
        thread::yield_now();
    }
    root.cancel();
    assert!(leaf.is_cancelled());
    propagation.join().unwrap();
    drop(root);
    drop(leaf);
}

#[test]
fn wakes_can_reenter_cancellation_and_inspect_the_final_subtree() {
    struct Check {
        root: CancellationToken,
        leaf: CancellationToken,
        result: std::sync::mpsc::SyncSender<bool>,
    }

    impl Wake for Check {
        fn wake(self: Arc<Self>) {
            self.root.cancel();
            self.result
                .send(self.leaf.is_cancelled() && self.root.child_token().is_cancelled())
                .unwrap();
        }
    }

    let root = CancellationToken::new();
    let (result, answer) = std::sync::mpsc::sync_channel(1);
    let waker = Waker::from(Arc::new(Check {
        root: root.clone(),
        leaf: root.child_token().child_token(),
        result,
    }));
    let mut waiting = pin!(root.clone().cancelled_owned());
    assert!(waiting
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    let caller = thread::spawn(move || root.cancel());
    assert!(answer.recv_timeout(Duration::from_secs(5)).unwrap());
    caller.join().unwrap();
    complete(waiting);
}

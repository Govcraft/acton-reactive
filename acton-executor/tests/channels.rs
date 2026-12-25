//! Backpressure, closure and cancellation across runtime boundaries.
#![cfg(feature = "std")]

use acton_executor::runtime::{
    mpsc::{self, error::TryRecvError},
    task::yield_now,
    time::timeout,
    Builder,
};
use std::{
    future::Future,
    pin::pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};

#[derive(Default)]
struct Probe(AtomicUsize);

impl Probe {
    fn count(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

impl Wake for Probe {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn draining_a_busy_reader_frees_exactly_one_slot_per_read() {
    let (tx, mut rx) = mpsc::channel(64);
    for i in 0..64 {
        tx.try_send(i).unwrap();
    }
    for i in 0..96 {
        assert_eq!(rx.try_recv(), Ok(i));
        assert_eq!(rx.len(), 63);
        assert_eq!(tx.capacity(), 1);
        tx.try_send(i + 64).unwrap();
        assert!(tx.try_send(999).is_err());
    }
    rx.close();
    for i in 96..160 {
        assert_eq!(rx.try_recv(), Ok(i));
    }
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(tx.capacity(), 64);
}

#[test]
fn two_sends_sharing_a_waker_keep_separate_places_in_a_busy_queue() {
    let (tx, mut rx) = mpsc::channel(16);
    for i in 0..16 {
        tx.try_send(i).unwrap();
    }
    assert_eq!(rx.try_recv(), Ok(0));
    tx.try_send(16).unwrap();
    let probe = Arc::new(Probe::default());
    let waker = Waker::from(probe.clone());
    let mut cx = Context::from_waker(&waker);
    let mut send = pin!(tx.send(17));
    {
        // Both futures belong to one task. Cancelling the notified one
        // must leave the other eligible to use the newly available slot.
        let mut first = pin!(tx.send(18));
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(send.as_mut().poll(&mut cx).is_pending());
        assert_eq!(pin!(rx.recv()).as_mut().poll(&mut cx), Poll::Ready(Some(1)));
        assert_eq!(probe.count(), 1);
    }
    assert_eq!(probe.count(), 2);
    assert_eq!(send.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
    for i in 2..=17 {
        assert_eq!(rx.try_recv(), Ok(i));
    }
    assert!(rx.is_empty());
}

#[test]
fn a_waiting_send_keeps_one_large_value_and_returns_it_on_close() {
    const SIZE: usize = 4096;
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send([0; SIZE]).unwrap();
    let original = [7_u8; SIZE];
    let waiting = tx.send(original);
    assert!(size_of_val(&waiting) < 2 * SIZE);
    let mut waiting = pin!(waiting);
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..3 {
        assert!(waiting.as_mut().poll(&mut cx).is_pending());
    }
    rx.close();
    assert_eq!(
        waiting.as_mut().poll(&mut cx),
        Poll::Ready(Err(mpsc::error::SendError(original)))
    );
    assert_eq!(rx.try_recv(), Ok([0; SIZE]));
}

#[test]
fn cancelling_a_selected_writer_hands_the_slot_to_the_next_waiter() {
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(1).unwrap();
    let second = Arc::new(Probe::default());
    let third = Arc::new(Probe::default());
    let mut last = pin!(tx.send(3));
    let waker = Waker::from(third.clone());
    let mut cx = Context::from_waker(&waker);
    {
        let mut next = pin!(tx.send(2));
        let wake = Waker::from(second.clone());
        assert!(next
            .as_mut()
            .poll(&mut Context::from_waker(&wake))
            .is_pending());
        assert!(last.as_mut().poll(&mut cx).is_pending());
        assert_eq!(rx.try_recv(), Ok(1));
        assert_eq!(second.count(), 1);
        assert_eq!(third.count(), 0);
    }
    assert_eq!(third.count(), 1);
    assert_eq!(last.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(3));
    assert_eq!(tx.capacity(), 1);
}

#[test]
fn a_competing_send_can_take_a_slot_before_the_selected_writer_resumes() {
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(1).unwrap();
    let mut queued = pin!(tx.send(2));
    let probe = Arc::new(Probe::default());
    let waker = Waker::from(probe.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(queued.as_mut().poll(&mut cx).is_pending());
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(probe.count(), 1);
    tx.try_send(3).unwrap();
    assert!(queued.as_mut().poll(&mut cx).is_pending());
    assert_eq!(rx.try_recv(), Ok(3));
    assert_eq!(probe.count(), 2);
    assert_eq!(queued.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(2));
}

#[test]
fn an_earlier_writer_keeps_its_place_when_a_second_one_arrives() {
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(1).unwrap();
    let first = Arc::new(Probe::default());
    let next = Arc::new(Probe::default());
    let first_wake = Waker::from(first.clone());
    let next_wake = Waker::from(next.clone());
    let mut early = Context::from_waker(&first_wake);
    let mut late = Context::from_waker(&next_wake);
    let mut a = pin!(tx.send(2));
    let mut b = pin!(tx.send(3));
    assert!(a.as_mut().poll(&mut early).is_pending());
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(first.count(), 1);

    // A third producer fills the slot before the chosen writer resumes.
    tx.try_send(4).unwrap();
    assert!(b.as_mut().poll(&mut late).is_pending());
    assert!(a.as_mut().poll(&mut early).is_pending());
    assert_eq!(rx.try_recv(), Ok(4));
    assert_eq!(first.count(), 2);
    assert_eq!(next.count(), 0);
    assert_eq!(a.as_mut().poll(&mut early), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(2));
    assert_eq!(next.count(), 1);
    assert_eq!(b.as_mut().poll(&mut late), Poll::Ready(Ok(())));
    assert_eq!(rx.try_recv(), Ok(3));
}

#[test]
fn dropping_a_read_releases_the_replacement_waker_without_accepting_mail() {
    let (tx, mut rx) = mpsc::channel(1);
    let first = Arc::new(Probe::default());
    let second = Arc::new(Probe::default());
    {
        let mut read = pin!(rx.recv());
        for wake in [&first, &second] {
            let waker = Waker::from(wake.clone());
            assert!(read
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        assert_eq!(Arc::strong_count(&first), 1);
        assert_eq!(Arc::strong_count(&second), 2);
    }
    assert_eq!(Arc::strong_count(&second), 1);
    tx.try_send(17).unwrap();
    assert_eq!(second.count(), 0);
    assert_eq!(rx.try_recv(), Ok(17));
}

#[test]
fn the_last_sender_wakes_the_reader_and_drains_in_order() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let other = tx.clone();
    tx.send(1).unwrap();
    drop(tx);
    other.send(2).unwrap();
    assert_eq!(rx.try_recv(), Ok(1));
    assert_eq!(rx.try_recv(), Ok(2));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    let wake = Arc::new(Probe::default());
    let waker = Waker::from(wake.clone());
    let mut read = pin!(rx.recv());
    let mut cx = Context::from_waker(&waker);
    assert!(read.as_mut().poll(&mut cx).is_pending());
    drop(other);
    assert_eq!(wake.count(), 1);
    assert_eq!(read.as_mut().poll(&mut cx), Poll::Ready(None));
}

#[test]
fn a_panicking_reader_waker_leaves_the_accepted_message_in_a_usable_queue() {
    struct Fails;
    impl Wake for Fails {
        fn wake(self: Arc<Self>) {
            panic!("failed to wake the reader");
        }
    }
    let (tx, mut rx) = mpsc::channel(1);
    {
        let wake = Waker::from(Arc::new(Fails));
        let mut read = pin!(rx.recv());
        assert!(read
            .as_mut()
            .poll(&mut Context::from_waker(&wake))
            .is_pending());
        assert!(std::panic::catch_unwind(|| tx.try_send(1)).is_err());
    }
    assert_eq!(rx.try_recv(), Ok(1));
    tx.try_send(2).unwrap();
    assert_eq!(rx.try_recv(), Ok(2));
}

#[test]
fn concurrent_last_producers_close_a_waiting_receiver_once() {
    let (tx, mut rx) = mpsc::channel::<u8>(1);
    let other = tx.clone();
    assert!(tx.same_channel(&other));
    assert!(!tx.same_channel(&mpsc::channel(1).0));
    let wake = Arc::new(Probe::default());
    let waker = Waker::from(wake.clone());
    let mut cx = Context::from_waker(&waker);
    let mut read = pin!(rx.recv());
    assert!(read.as_mut().poll(&mut cx).is_pending());
    let together = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            together.wait();
            drop(other);
        });
        together.wait();
        drop(tx);
    });
    assert_eq!(wake.count(), 1);
    assert_eq!(read.as_mut().poll(&mut cx), Poll::Ready(None));
}

#[test]
fn closing_wakes_every_blocked_send_and_close_observer() {
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(42).unwrap();
    let mut send1 = pin!(tx.send(1));
    let mut send2 = pin!(tx.send(2));
    let mut observer = pin!(tx.closed());
    let wake = Arc::new(Probe::default());
    let waker = Waker::from(wake.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(send1.as_mut().poll(&mut cx).is_pending());
    assert!(send2.as_mut().poll(&mut cx).is_pending());
    assert!(observer.as_mut().poll(&mut cx).is_pending());
    rx.close();
    assert_eq!(wake.count(), 3);
    assert_eq!(
        send1.as_mut().poll(&mut cx),
        Poll::Ready(Err(mpsc::error::SendError(1)))
    );
    assert_eq!(
        send2.as_mut().poll(&mut cx),
        Poll::Ready(Err(mpsc::error::SendError(2)))
    );
    assert!(observer.as_mut().poll(&mut cx).is_ready());
    assert_eq!(rx.try_recv(), Ok(42));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
}

#[test]
fn many_producers_keep_their_own_order_through_a_tiny_mailbox() {
    let rt = Builder::new_multi_thread()
        .worker_threads(4)
        .build()
        .unwrap();
    let (tx, mut rx) = mpsc::channel(3);
    let mut producers = Vec::new();
    for id in 0..8 {
        let writer = tx.clone();
        producers.push(rt.spawn(async move {
            for n in 0..512 {
                writer.send((id, n)).await.unwrap();
            }
        }));
    }
    drop(tx);
    rt.block_on(timeout(Duration::from_secs(5), async {
        let mut next = [0; 8];
        while let Some((id, n)) = rx.recv().await {
            assert_eq!(n, next[id]);
            next[id] += 1;
            if n % 128 == 0 {
                yield_now().await;
            }
        }
        for producer in producers {
            producer.await.unwrap();
        }
        assert_eq!(next, [512; 8]);
    }))
    .unwrap();
}

#[test]
fn a_blocked_send_uses_each_slot_before_the_next_read() {
    const CAPACITY: usize = 4;
    const MESSAGES: usize = 50_000;
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .build()
        .unwrap();
    runtime.block_on(async {
        let (tx, mut rx) = mpsc::channel(CAPACITY);
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        let writer = runtime.spawn(async move {
            for i in 0..MESSAGES {
                tx.send(i).await.unwrap();
                count.fetch_add(1, Ordering::Release);
            }
        });
        let reader = runtime.spawn(async move {
            for i in 0..MESSAGES {
                assert_eq!(rx.recv().await, Some(i));
                // Refuse to read on until the slot just freed was used. A
                // release held back until the end of a batch hangs here.
                let expected = MESSAGES.min(i + 1 + CAPACITY);
                while accepted.load(Ordering::Acquire) < expected {
                    yield_now().await;
                }
            }
        });
        timeout(Duration::from_secs(30), async {
            writer.await.unwrap();
            reader.await.unwrap();
        })
        .await
        .expect("a freed slot must reach the blocked writer");
    });
}

#[test]
fn dropping_a_partly_read_mailbox_releases_mail_in_order() {
    struct Mail(usize, Arc<std::sync::Mutex<Vec<usize>>>);
    impl Drop for Mail {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
        }
    }
    let dropped = Arc::default();
    let (tx, mut rx) = mpsc::channel(8);
    for i in 0..4 {
        assert!(tx.try_send(Mail(i, Arc::clone(&dropped))).is_ok());
    }
    drop(rx.try_recv().ok());
    for i in 4..6 {
        assert!(tx.try_send(Mail(i, Arc::clone(&dropped))).is_ok());
    }
    assert_eq!((rx.len(), tx.capacity()), (5, 3));
    drop(rx);
    assert_eq!(*dropped.lock().unwrap(), [0, 1, 2, 3, 4, 5]);
    assert!(tx.is_closed());
}

#[test]
fn a_receiver_can_be_shared_when_its_messages_cannot() {
    const fn shared<T: Send + Sync + Unpin + std::panic::UnwindSafe>() {}
    shared::<mpsc::Receiver<std::cell::Cell<u8>>>();
}

/// Fills a mailbox, blocks one more send behind it, and has the reader wait
/// for that send after receiving a single message.
async fn reader_waits_for_its_blocked_sender(spawn_reader: bool) {
    let (tx, mut rx) = mpsc::channel(4);
    for i in 0..4 {
        tx.try_send(i).unwrap();
    }
    let (sent, mut seen) = mpsc::channel(1);
    let blocked = Arc::new(AtomicUsize::new(0));
    let waiting = blocked.clone();
    let writer = acton_executor::runtime::spawn(async move {
        let mut delivery = pin!(tx.send(4));
        std::future::poll_fn(|cx| {
            let outcome = delivery.as_mut().poll(cx);
            // The send has registered by the time it reports pending.
            waiting.fetch_add(usize::from(outcome.is_pending()), Ordering::Release);
            outcome
        })
        .await
        .unwrap();
        sent.send(()).await.unwrap();
    });
    let read = async move {
        while blocked.load(Ordering::Acquire) == 0 {
            yield_now().await;
        }
        assert_eq!(rx.recv().await, Some(0));
        // Three messages remain in hand, so the sender's wake is patient.
        timeout(Duration::from_secs(10), seen.recv())
            .await
            .expect("the freed slot must reach the blocked sender")
            .unwrap();
    };
    if spawn_reader {
        acton_executor::runtime::spawn(read).await.unwrap();
    } else {
        read.await;
    }
    writer.await.unwrap();
}

#[test]
fn a_reader_on_the_only_worker_runs_its_blocked_sender_when_it_waits() {
    let runtime = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    runtime.block_on(reader_waits_for_its_blocked_sender(true));
}

#[test]
fn a_reader_outside_the_pool_wakes_its_blocked_sender_at_once() {
    // No worker would come back for a wake that was left in the queue.
    let runtime = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    runtime.block_on(reader_waits_for_its_blocked_sender(false));
    Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(reader_waits_for_its_blocked_sender(false));
}

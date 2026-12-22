//! Transfer one value to a waiting task. Dropping the sender without
//! sending resolves the receiver to `None`.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use parking_lot::Mutex;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

enum State<T> {
    Waiting(Option<Waker>),
    Sent(T),
    Closed,
}

// No external code runs while locked, including waker and value destructors.
type Slot<T> = Arc<AssertUnwindSafe<Mutex<State<T>>>>;

/// The sending end. Callers may share this handle to race for the first answer.
// Take the sender's reference exactly once. Release it before notifying the
// receiver so a completed request can reclaim the slot on the allocating
// thread, even if the handler keeps its reply address. Holding a second
// reference across the wake makes both threads race to free the slot.
pub struct Sender<T>(AssertUnwindSafe<Mutex<Option<Slot<T>>>>);

/// A future yielding the first value, or `None` if no sender remains.
/// Dropping it rejects later sends and releases any unread value.
pub struct Receiver<T>(Option<Slot<T>>);

/// Creates a single-use channel. The shared slot holds either the receiver's
/// waker or the value, so delivery needs no separate queue.
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let slot = Arc::new(AssertUnwindSafe(Mutex::new(State::Waiting(None))));
    (
        Sender(AssertUnwindSafe(Mutex::new(Some(slot.clone())))),
        Receiver(Some(slot)),
    )
}

impl<T> fmt::Debug for Sender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sender").finish_non_exhaustive()
    }
}

impl<T> Sender<T> {
    /// Deposits the first value and wakes the receiver. Returns the value
    /// unchanged if another send won or the receiver was dropped.
    pub fn send(&self, value: T) -> Result<(), T> {
        let Some(slot) = self.0.lock().take() else {
            return Err(value);
        };
        let wake = {
            let mut state = slot.lock();
            let State::Waiting(reader) = &mut *state else {
                return Err(value);
            };
            let wake = reader.take();
            *state = State::Sent(value);
            wake
        };
        drop(slot);
        if let Some(wake) = wake {
            super::super::hint_handoff();
            wake.wake();
        }
        Ok(())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let Some(slot) = self.0.get_mut().take() else {
            return;
        };
        let wake = {
            let mut state = slot.lock();
            let State::Waiting(reader) = &mut *state else {
                return;
            };
            let wake = reader.take();
            *state = State::Closed;
            wake
        };
        drop(slot);
        if let Some(wake) = wake {
            wake.wake();
        }
    }
}

impl<T> Future for Receiver<T> {
    type Output = Option<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let slot = self.0.as_ref().expect("polled a completed receiver");
        let wake = cx.waker().clone();
        let mut state = slot.lock();
        if let State::Waiting(reader) = &mut *state {
            let previous = reader.replace(wake);
            drop(state);
            drop(previous);
            super::super::hint_handoff();
            return Poll::Pending;
        }
        let reply = core::mem::replace(&mut *state, State::Closed);
        drop(state);
        self.0 = None;
        Poll::Ready(match reply {
            State::Sent(value) => Some(value),
            State::Closed => None,
            State::Waiting(_) => unreachable!("waiting receiver already returned"),
        })
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        if let Some(slot) = self.0.take() {
            let previous = core::mem::replace(&mut *slot.lock(), State::Closed);
            drop(previous);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::Wake;

    #[derive(Default)]
    struct Count(AtomicUsize);

    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn poll<T>(receiver: &mut Receiver<T>, waker: &Waker) -> Poll<Option<T>> {
        Pin::new(receiver).poll(&mut Context::from_waker(waker))
    }

    #[test]
    fn sending_before_registration_survives_the_sender() {
        let (sender, mut receiver) = channel();
        assert_eq!(sender.send(4), Ok(()));
        assert_eq!(sender.send(5), Err(5));
        drop(sender);
        assert_eq!(poll(&mut receiver, Waker::noop()), Poll::Ready(Some(4)));
    }

    #[test]
    fn sending_or_closing_wakes_only_the_latest_task() {
        for reply in [None, Some(2)] {
            let (sender, mut receiver) = channel();
            let old = Arc::new(Count::default());
            let new = Arc::new(Count::default());
            assert!(poll(&mut receiver, &old.clone().into()).is_pending());
            assert!(poll(&mut receiver, &new.clone().into()).is_pending());
            assert_eq!(Arc::strong_count(&old), 1);
            if let Some(value) = reply {
                sender.send(value).unwrap();
            }
            drop(sender);
            assert_eq!(old.0.load(Ordering::Relaxed), 0);
            assert_eq!(new.0.load(Ordering::Relaxed), 1);
            assert_eq!(poll(&mut receiver, Waker::noop()), Poll::Ready(reply));
        }
    }

    #[test]
    fn a_woken_receiver_is_the_only_owner_of_the_slot() {
        struct Check<F: Fn() + Send + Sync>(F);

        impl<F: Fn() + Send + Sync> Wake for Check<F> {
            fn wake(self: Arc<Self>) {
                (self.0)();
            }
        }

        for reply in [None, Some(4)] {
            let (sender, mut receiver) = channel();
            let slot = Arc::downgrade(receiver.0.as_ref().unwrap());
            let guard = slot.clone();
            let wake = Waker::from(Arc::new(Check(move || assert_eq!(guard.strong_count(), 1))));
            assert!(poll(&mut receiver, &wake).is_pending());
            if let Some(value) = reply {
                sender.send(value).unwrap();
                assert_eq!(poll(&mut receiver, Waker::noop()), Poll::Ready(reply));
                assert_eq!(slot.strong_count(), 0);
                assert_eq!(sender.send(5), Err(5));
            } else {
                drop(sender);
                assert_eq!(poll(&mut receiver, Waker::noop()), Poll::Ready(None));
            }
        }
    }

    #[test]
    fn dropping_the_receiver_clears_the_waiter_or_unread_value() {
        let (sender, mut receiver) = channel();
        let waiter = Arc::new(Count::default());
        assert!(poll(&mut receiver, &waiter.clone().into()).is_pending());
        drop(receiver);
        assert_eq!(Arc::strong_count(&waiter), 1);
        assert_eq!(sender.send(3), Err(3));

        let (sender, receiver) = channel();
        let message = Arc::new(4);
        sender.send(message.clone()).unwrap();
        drop(receiver);
        assert_eq!(Arc::strong_count(&message), 1);
        assert!(sender.send(message).is_err());
    }

    #[test]
    fn waking_can_reenter_the_same_sender() {
        struct Retry(Arc<Sender<u32>>);
        impl Wake for Retry {
            fn wake(self: Arc<Self>) {
                assert_eq!(self.0.send(8), Err(8));
            }
        }
        let (sender, mut receiver) = channel();
        let sender = Arc::new(sender);
        let wake = Arc::new(Retry(sender.clone())).into();
        assert!(poll(&mut receiver, &wake).is_pending());
        sender.send(7).unwrap();
        assert_eq!(poll(&mut receiver, &wake), Poll::Ready(Some(7)));
        assert_eq!(sender.send(9), Err(9));
    }

    #[test]
    fn concurrent_senders_agree_on_a_single_winner() {
        let (sender, mut receiver) = channel();
        let gate = std::sync::Barrier::new(2);
        let winner = std::thread::scope(|scope| {
            let send = |value| {
                gate.wait();
                sender.send(value).map(|()| value)
            };
            let other = scope.spawn(move || send(1));
            let local = send(2);
            let other = other.join().unwrap();
            assert_ne!(local.is_ok(), other.is_ok());
            local.or(other).unwrap()
        });
        assert_eq!(
            poll(&mut receiver, Waker::noop()),
            Poll::Ready(Some(winner))
        );
    }
}

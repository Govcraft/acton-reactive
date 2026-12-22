//! Read-only futures start together at a flush. Keep the common case of
//! immediate completion or a single yield in one contiguous batch.
use std::future::{poll_fn, Future};
use std::pin::Pin;
use std::task::Poll;

use acton_ern::Ern;
use futures_util::stream::{FuturesUnordered, StreamExt};

use super::pending::{Failure, Pending};
use crate::runtime::time::Sleep;

/// Only actors with asynchronous reads need a batch or a flush alarm.
#[derive(Default)]
pub(super) struct Reads {
    pending: Vec<Pending>,
    reserve: usize,
    pub(super) deadline: Option<Sleep>,
}

impl Reads {
    pub(super) fn push(&mut self, read: Pending) -> usize {
        if self.pending.capacity() == 0 {
            self.pending.reserve_exact(self.reserve);
        }
        self.pending.push(read);
        self.pending.len()
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Reuse the allocation while mail keeps arriving. An idle actor keeps
    /// at most eight slots, even after a burst. A similar burst can start
    /// with one reservation, bounded in case of a very large custom limit.
    pub(super) fn park(&mut self) {
        if self.pending.is_empty() && self.pending.capacity() > 8 {
            self.reserve = self.pending.capacity().min(128);
            self.pending = Vec::new();
        }
    }

    /// Give the batch one initial poll and one chance to complete after
    /// a wake. Every future that remains pending registered the parent
    /// waker. Remove completed futures immediately, including panics.
    ///
    /// Further wakes should only poll the affected future. Transfer any
    /// remaining group to a wake-driven set on the next wake, limiting the
    /// number of full scans even if reads finish one by one. A single
    /// remaining future can always use the parent waker directly.
    pub(super) async fn drain(&mut self, actor: &Ern) -> Vec<Failure> {
        let mut errors = Vec::new();
        let mut passes = 2;
        poll_fn(|cx| {
            if self.pending.len() > 1 {
                if passes == 0 {
                    return Poll::Ready(());
                }
                passes -= 1;
            }
            self.pending.retain_mut(|read| {
                let Poll::Ready(outcome) = Pin::new(read).poll(cx) else {
                    return true;
                };
                if let Some(error) = outcome.failure(actor) {
                    errors.push(error);
                }
                false
            });
            if self.pending.is_empty() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        if !self.pending.is_empty() {
            let mut waiting = self.pending.drain(..).collect::<FuturesUnordered<_>>();
            while let Some(outcome) = waiting.next().await {
                if let Some(error) = outcome.failure(actor) {
                    errors.push(error);
                }
            }
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;
    use std::pin::pin;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Wake, Waker};

    use super::*;

    #[derive(Default)]
    struct Parent(AtomicUsize);

    impl Wake for Parent {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[derive(Default)]
    struct Gate {
        open: AtomicBool,
        polls: AtomicUsize,
        waker: Mutex<Option<Waker>>,
    }

    impl Gate {
        fn read(self: &Arc<Self>) -> Pending {
            let gate = self.clone();
            Pending::read(
                TypeId::of::<u8>(),
                Box::pin(poll_fn(move |cx| {
                    gate.polls.fetch_add(1, Ordering::Relaxed);
                    if gate.open.load(Ordering::Relaxed) {
                        Poll::Ready(())
                    } else {
                        *gate.waker.lock().unwrap() = Some(cx.waker().clone());
                        Poll::Pending
                    }
                })),
            )
        }

        fn release(&self) {
            self.open.store(true, Ordering::Relaxed);
            let waker = self.waker.lock().unwrap().take().unwrap();
            waker.wake();
        }
    }

    #[test]
    fn delayed_reads_replace_their_wakers_and_finish_out_of_order() {
        let gates: [Arc<Gate>; 5] = std::array::from_fn(|_| Arc::default());
        let mut batch = Reads::default();
        for gate in &gates {
            batch.push(gate.read());
        }
        let parent = Arc::new(Parent::default());
        let waker = Waker::from(parent.clone());
        let mut cx = Context::from_waker(&waker);
        let actor = Ern::default();
        {
            let mut flush = pin!(batch.drain(&actor));
            assert!(flush.as_mut().poll(&mut cx).is_pending());
            for i in [2, 1, 4, 3, 0] {
                let notifications = parent.0.load(Ordering::Relaxed);
                gates[i].release();
                assert!(parent.0.load(Ordering::Relaxed) > notifications);
                let result = flush.as_mut().poll(&mut cx);
                if i == 0 {
                    assert!(matches!(result, Poll::Ready(errors) if errors.is_empty()));
                } else {
                    assert!(result.is_pending());
                }
            }
        }
        assert!(batch.is_empty());
        // Once the two shared passes finish, later wakes are selective.
        assert_eq!(
            gates.map(|gate| gate.polls.load(Ordering::Relaxed)),
            [4, 3, 2, 4, 4]
        );
    }

    #[test]
    fn parking_releases_a_large_empty_batch_and_preserves_queued_reads() {
        let mut batch = Reads::default();
        for _ in 0..257 {
            batch.push(Pending::read(
                TypeId::of::<u8>(),
                Box::pin(std::future::ready(())),
            ));
        }
        batch.park();
        assert_eq!(batch.pending.len(), 257);
        let actor = Ern::default();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(pin!(batch.drain(&actor)).as_mut().poll(&mut cx).is_ready());
        batch.park();
        assert_eq!(batch.pending.capacity(), 0);
        batch.push(Arc::new(Gate::default()).read());
        assert!(batch.pending.capacity() <= 128);
    }
}

//! Waker storage for bounded senders and cancellation. Each caller owns a
//! ticket for as long as it waits. Keep one registration in the enclosing
//! object and allocate an ordered index only while callers contend.

use core::{num::NonZeroU64, task::Waker};
use std::collections::BTreeMap;

pub(super) type Ticket = NonZeroU64;

/// Cancellation wakes all observers at once. A ticket never leaves the
/// list while its owner is waiting, so the first slot can reuse a fixed
/// ticket. Mailbox writers need the ordered queue below so they can rejoin
/// in their old position after losing a race for capacity.
#[derive(Default)]
pub(super) struct Observers {
    first: Option<Waker>,
    others: Option<Box<Waiters>>,
}

impl Observers {
    const FIRST: Ticket = Ticket::MIN;

    pub(super) fn will_wake(&self, key: Ticket, wake: &Waker) -> bool {
        if key == Self::FIRST {
            return self.first.as_ref().is_some_and(|old| old.will_wake(wake));
        }
        self.others
            .as_ref()
            .is_some_and(|queue| queue.will_wake(key, wake))
    }

    pub(super) fn register(&mut self, ticket: &mut Option<Ticket>, wake: Waker) -> Option<Waker> {
        if *ticket == Some(Self::FIRST) || (ticket.is_none() && self.first.is_none()) {
            *ticket = Some(Self::FIRST);
            return self.first.replace(wake);
        }
        self.others
            .get_or_insert_with(|| {
                Box::new(Waiters {
                    last: Self::FIRST.get(),
                    ..Waiters::new()
                })
            })
            .register(ticket, wake)
    }

    pub(super) fn remove(&mut self, key: Ticket) -> Option<Waker> {
        if key == Self::FIRST {
            return self.first.take();
        }
        let queue = self.others.as_mut()?;
        let old = queue.remove(key);
        if queue.is_empty() {
            self.others = None;
        }
        old
    }

    pub(super) fn wake_all(self) {
        if let Some(first) = self.first {
            first.wake();
        }
        if let Some(others) = self.others {
            others.wake_all();
        }
    }
}

#[derive(Debug)]
enum Entries {
    Open(Option<(Ticket, Waker)>),
    Contended(BTreeMap<Ticket, Waker>),
    Closed,
}

#[derive(Debug)]
pub(super) struct Waiters {
    entries: Entries,
    last: u64,
}

impl Waiters {
    pub(super) const fn new() -> Self {
        Self {
            entries: Entries::Open(None),
            last: 0,
        }
    }

    pub(super) const fn is_closed(&self) -> bool {
        matches!(self.entries, Entries::Closed)
    }

    pub(super) const fn is_empty(&self) -> bool {
        matches!(self.entries, Entries::Open(None) | Entries::Closed)
    }

    pub(super) fn will_wake(&self, key: Ticket, wake: &Waker) -> bool {
        match &self.entries {
            Entries::Open(Some((id, old))) => *id == key && old.will_wake(wake),
            Entries::Contended(map) => map.get(&key).is_some_and(|old| old.will_wake(wake)),
            _ => false,
        }
    }

    /// Return the previous waker for destruction outside the lock. A selected
    /// writer that lost its slot to a `try_send` keeps its original ticket.
    pub(super) fn register(&mut self, ticket: &mut Option<Ticket>, wake: Waker) -> Option<Waker> {
        let key = *ticket.get_or_insert_with(|| {
            let next = Ticket::new(self.last.wrapping_add(1)).expect("waiter tickets exhausted");
            self.last = next.get();
            next
        });
        match &mut self.entries {
            Entries::Open(slot) => {
                if let Some((id, previous)) = slot.take() {
                    if id != key {
                        self.entries =
                            Entries::Contended(BTreeMap::from([(id, previous), (key, wake)]));
                        return None;
                    }
                    *slot = Some((key, wake));
                    return Some(previous);
                }
                *slot = Some((key, wake));
                None
            }
            Entries::Contended(map) => map.insert(key, wake),
            Entries::Closed => unreachable!("a closed queue rejects new registrations"),
        }
    }

    pub(super) fn remove(&mut self, key: Ticket) -> Option<Waker> {
        match &mut self.entries {
            Entries::Open(slot) => slot.take_if(|(id, _)| *id == key).map(|(_, w)| w),
            Entries::Contended(map) => {
                let old = map.remove(&key);
                if map.is_empty() {
                    self.entries = Entries::Open(None);
                }
                old
            }
            Entries::Closed => None,
        }
    }

    pub(super) fn pop(&mut self) -> Option<Waker> {
        match &mut self.entries {
            Entries::Open(slot) => slot.take().map(|(_, w)| w),
            Entries::Contended(map) => {
                let next = map.pop_first().map(|(_, w)| w);
                if map.is_empty() {
                    self.entries = Entries::Open(None);
                }
                next
            }
            Entries::Closed => None,
        }
    }

    /// A group can admit more work before notified callers run. Keep the
    /// ticket counter so that a new waiter never reuses an old caller's ID.
    pub(super) const fn drain(&mut self) -> Self {
        Self {
            entries: core::mem::replace(&mut self.entries, Entries::Open(None)),
            last: self.last,
        }
    }

    /// Detach wakers under the caller's lock. Wake them after unlocking.
    pub(super) const fn close(&mut self) -> Self {
        Self {
            entries: core::mem::replace(&mut self.entries, Entries::Closed),
            last: self.last,
        }
    }

    pub(super) fn wake_all(self) {
        match self.entries {
            Entries::Open(Some((_, wake))) => wake.wake(),
            Entries::Contended(map) => {
                for wake in map.into_values() {
                    wake.wake();
                }
            }
            Entries::Closed | Entries::Open(None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        task::Wake,
    };

    /// Identifies a waiter by the wakes it receives. `Waker::will_wake` may
    /// return false for two clones of one waker, even of `Waker::noop()`,
    /// because the compiler can emit their vtable more than once.
    #[derive(Default)]
    struct Caller(AtomicUsize);

    impl Wake for Caller {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn a_queue_that_drains_releases_the_index_and_keeps_the_ticket_order() {
        let mut slots = Waiters::new();
        let callers: [Arc<Caller>; 3] = Default::default();
        let woken = || callers.each_ref().map(|c| c.0.load(Ordering::Relaxed));
        let (mut a, mut b, mut c) = (None, None, None);
        let register = |slots: &mut Waiters, ticket: &mut Option<Ticket>, caller: usize| {
            let wake = Waker::from(Arc::clone(&callers[caller]));
            assert!(slots.register(ticket, wake).is_none());
        };
        register(&mut slots, &mut a, 0);
        register(&mut slots, &mut b, 1);
        slots.pop().unwrap().wake();
        assert_eq!(woken(), [1, 0, 0]);
        assert!(slots.remove(a.unwrap()).is_none());
        slots.remove(b.unwrap()).unwrap().wake();
        assert_eq!(woken(), [1, 1, 0]);
        assert!(slots.is_empty());
        register(&mut slots, &mut c, 2);
        assert!(matches!(slots.entries, Entries::Open(Some(_))));
        // An earlier nomination lost the race for the last mailbox slot.
        register(&mut slots, &mut a, 0);
        slots.pop().unwrap().wake();
        assert_eq!(woken(), [2, 1, 0]);
        // The later caller still waits under its own ticket. Compare its
        // stored waker with itself, the one match that is certain.
        let Entries::Contended(waiting) = &slots.entries else {
            panic!("one contended caller is still waiting");
        };
        let stored = &waiting[&c.unwrap()];
        assert!(slots.will_wake(c.unwrap(), stored));
        assert!(!slots.will_wake(a.unwrap(), stored));
        slots.pop().unwrap().wake();
        assert_eq!(woken(), [2, 1, 1]);
        assert!(slots.is_empty());
    }
}

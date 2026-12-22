//! Writer registration for a bounded mailbox.

use core::task::Waker;
use std::collections::BTreeMap;

// A full mailbox often has just one producer. Keep its place inline and
// only build an ordered index if another producer also needs to wait.
pub(super) enum Admission {
    Open(Option<(u64, Waker)>),
    Contended(BTreeMap<u64, Waker>),
    Closed,
}

impl Admission {
    pub(super) const fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }

    /// Return any old waker for destruction outside the lock. A selected
    /// writer that lost its slot to a `try_send` keeps its original ticket.
    pub(super) fn register(&mut self, key: u64, wake: Waker) -> Option<Waker> {
        match self {
            Self::Open(slot) => {
                if let Some((id, previous)) = slot.take() {
                    if id != key {
                        *self = Self::Contended(BTreeMap::from([(id, previous), (key, wake)]));
                        return None;
                    }
                    *slot = Some((key, wake));
                    return Some(previous);
                }
                *slot = Some((key, wake));
                None
            }
            Self::Contended(writers) => writers.insert(key, wake),
            Self::Closed => unreachable!("closed mailboxes reject new writers"),
        }
    }

    pub(super) fn remove(&mut self, key: u64) -> Option<Waker> {
        match self {
            Self::Open(slot) => slot.take_if(|(id, _)| *id == key).map(|(_, w)| w),
            Self::Contended(writers) => writers.remove(&key),
            Self::Closed => None,
        }
    }

    pub(super) fn pop(&mut self) -> Option<Waker> {
        match self {
            Self::Open(slot) => slot.take().map(|(_, w)| w),
            Self::Contended(writers) => writers.pop_first().map(|(_, w)| w),
            Self::Closed => None,
        }
    }

    pub(super) fn wake_all(self) {
        match self {
            Self::Open(Some((_, wake))) => wake.wake(),
            Self::Contended(writers) => {
                for wake in writers.into_values() {
                    wake.wake();
                }
            }
            Self::Closed | Self::Open(None) => {}
        }
    }
}

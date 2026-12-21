#[cfg(target_has_atomic = "8")]
use core::sync::atomic::AtomicU8;
#[cfg(target_has_atomic = "8")]
pub(super) use core::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_has_atomic = "8"))]
use portable_atomic::AtomicU8;
#[cfg(not(target_has_atomic = "8"))]
pub(super) use portable_atomic::{AtomicBool, Ordering};

use cocorico::Awaken;

/// A platform's latched notification for one scheduler.
///
/// An `unpark` before `park` must leave a pending notification. Multiple
/// notifications may coalesce, and `park` may return spuriously. Dedicate
/// the notification to this scheduler. A shared event consumed by a second
/// sleeper can cause a missed wake. An interrupt-driven platform must make
/// `unpark` safe to call in the interrupt context that wakes a task.
pub trait Parker: Sync {
    /// Wait for a notification or consume one that is already pending.
    fn park(&self);

    /// Signal the waiter without polling tasks or waiting for them.
    fn unpark(&self);
}

const ACTIVE: u8 = 1;
const READY: u8 = 2;

/// The only data reachable from a cloned waker. No task pointer escapes.
pub(super) struct Signal {
    state: AtomicU8,
    pub(super) parker: Option<&'static dyn Parker>,
}

impl Signal {
    pub(super) const fn new(parker: Option<&'static dyn Parker>) -> Self {
        Self {
            state: AtomicU8::new(0),
            parker,
        }
    }

    pub(super) fn activate(&self) {
        self.state.store(ACTIVE | READY, Ordering::Release);
    }

    pub(super) fn retire(&self) {
        self.state.store(0, Ordering::Release);
    }

    pub(super) fn take_ready(&self) -> bool {
        // Consume the notification *before* poll. A concurrent or in-poll
        // wake must survive a Pending return and schedule the next turn.
        self.state
            .compare_exchange(ACTIVE | READY, ACTIVE, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }
}

impl Awaken for Signal {
    type Data = &'static Self;

    fn wake_by_ref(signal: &Self::Data) {
        // Even a coalesced wake must publish prior writes to the next poll.
        // A dormant slot ignores notifications until activate overwrites it.
        if signal.state.fetch_or(READY, Ordering::Release) == ACTIVE {
            if let Some(parker) = signal.parker {
                parker.unpark();
            }
        }
    }
}

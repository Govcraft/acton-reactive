//! Monotonic deadlines shared by hosted workers and foreign callers.
//!
//! One timer thread parks until the first deadline. Only timers actually
//! waiting for a wake occupy a slot. Dropping one removes it immediately.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use pin_project_lite::pin_project;
use std::collections::BTreeMap;
use std::sync::{Condvar, LazyLock, Mutex, PoisonError};
pub use std::time::{Duration, Instant};
use std::{fmt, thread};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Alarm(Instant, u64);

#[derive(Default)]
struct Deadlines {
    next: u64,
    pending: BTreeMap<Alarm, Waker>,
    // A cancelled timeout need not wake the clock. Even after its waker
    // is removed the thread will recheck the queue by this instant.
    sleeping_until: Option<Instant>,
}

#[derive(Default)]
struct Clock {
    deadlines: Mutex<Deadlines>,
    changed: Condvar,
}

static CLOCK: LazyLock<Clock> = LazyLock::new(|| {
    thread::Builder::new()
        .name("acton-timer".into())
        .spawn(|| CLOCK.drive())
        .unwrap_or_else(|e| panic!("cannot start the Acton timer thread: {e}"));
    Clock::default()
});

impl Clock {
    fn next_wake(&self) -> Waker {
        let mut queue = self
            .deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some((&Alarm(deadline, _), _)) = queue.pending.first_key_value() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    if let Some((_, wake)) = queue.pending.pop_first() {
                        return wake;
                    }
                }
                queue.sleeping_until = Some(deadline);
                queue = self
                    .changed
                    .wait_timeout(queue, remaining)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            } else {
                queue.sleeping_until = None;
                queue = self
                    .changed
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    fn drive(&self) -> ! {
        loop {
            let wake = self.next_wake();
            // A third-party waker must not take down every other timer.
            let _ = std::panic::catch_unwind(move || wake.wake());
        }
    }

    fn arm(&self, deadline: Instant, alarm: &mut Option<Alarm>, waker: &Waker) {
        let wake = waker.clone();
        let mut queue = self
            .deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = *alarm.get_or_insert_with(|| {
            let index = queue.next;
            queue.next = index
                .checked_add(1)
                .unwrap_or_else(|| panic!("timer IDs exhausted"));
            Alarm(deadline, index)
        });
        let previous = queue.pending.insert(key, wake);
        // A stream of completed requests usually arms a later timeout
        // on every turn. Only interrupt the sleeping thread for an earlier one.
        let interrupt = previous.is_none()
            && queue.sleeping_until.is_none_or(|until| deadline < until)
            && queue
                .pending
                .first_key_value()
                .is_some_and(|(&first, _)| first == key);
        drop(queue);
        if interrupt {
            self.changed.notify_one();
        }
        drop(previous);
    }

    fn remove(&self, key: Alarm) {
        let previous = self
            .deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending
            .remove(&key);
        drop(previous);
    }
}

/// A monotonic alarm. Dropping it cancels the registration.
#[derive(Debug)]
pub struct Sleep {
    deadline: Option<Instant>,
    alarm: Option<Alarm>,
}

impl Sleep {
    fn disarm(&mut self) {
        if let Some(key) = self.alarm.take() {
            CLOCK.remove(key);
        }
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        self.disarm();
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let Some(deadline) = self.deadline else {
            // A duration beyond the range of Instant cannot expire.
            return Poll::Pending;
        };
        if Instant::now() >= deadline {
            self.disarm();
            return Poll::Ready(());
        }
        CLOCK.arm(deadline, &mut self.alarm, cx.waker());
        Poll::Pending
    }
}

/// Waits until a monotonic deadline. Already elapsed deadlines are ready.
#[must_use]
pub const fn sleep_until(deadline: Instant) -> Sleep {
    Sleep {
        deadline: Some(deadline),
        alarm: None,
    }
}

/// Waits for a duration measured from this call, including time before the first poll.
#[must_use]
pub fn sleep(duration: Duration) -> Sleep {
    Sleep {
        deadline: Instant::now().checked_add(duration),
        alarm: None,
    }
}

/// The deadline elapsed before the operation could finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elapsed;

impl fmt::Display for Elapsed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("deadline has elapsed")
    }
}

impl std::error::Error for Elapsed {}

pin_project! {
    // Pin the operation in its original slot. Moving it from an async
    // capture into a local pin would reserve space for it twice.
    /// A future bounded by a relative timeout or an absolute deadline.
    pub struct Timeout<F> {
        #[pin]
        operation: Option<F>,
        timer: Sleep,
    }
}

impl<F: Future> Future for Timeout<F> {
    type Output = Result<F::Output, Elapsed>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();
        let operation = this
            .operation
            .as_mut()
            .as_pin_mut()
            .expect("polled completed timeout");
        let result = match operation.poll(cx) {
            Poll::Ready(value) => {
                this.timer.disarm();
                Ok(value)
            }
            Poll::Pending => {
                core::task::ready!(Pin::new(this.timer).poll(cx));
                Err(Elapsed)
            }
        };
        this.operation.set(None);
        Poll::Ready(result)
    }
}

/// Polls the operation first, then its deadline. An immediately ready result
/// therefore wins even with a zero timeout. Expiration drops the operation.
pub fn timeout<F: Future>(duration: Duration, future: F) -> Timeout<F> {
    Timeout {
        operation: Some(future),
        timer: sleep(duration),
    }
}

/// Bounds an operation by a monotonic deadline shared across multiple stages.
/// As with [`timeout`], an immediately ready operation wins the first poll.
pub const fn timeout_at<F: Future>(deadline: Instant, future: F) -> Timeout<F> {
    Timeout {
        operation: Some(future),
        timer: sleep_until(deadline),
    }
}

/// A fixed-rate series of deadlines. The first tick is immediate.
#[derive(Debug)]
pub struct Interval {
    next: Option<Instant>,
    period: Duration,
}

impl Interval {
    /// Waits for the next scheduled instant. Cancelling a wait keeps the same deadline.
    pub async fn tick(&mut self) -> Instant {
        let Some(next) = self.next else {
            return core::future::pending().await;
        };
        sleep_until(next).await;
        self.next = next.checked_add(self.period);
        next
    }
}

/// Creates a fixed-rate timer. The period must be positive.
#[must_use]
pub fn interval(period: Duration) -> Interval {
    assert!(!period.is_zero(), "an interval needs a positive period");
    Interval {
        next: Some(Instant::now()),
        period,
    }
}

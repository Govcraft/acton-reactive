//! Monotonic deadlines shared by hosted workers and foreign callers.
//!
//! One timer thread parks until the first deadline. Only timers actually
//! waiting for a wake occupy a slot. Dropping one removes it immediately.
//!
//! A target that cannot start threads has no timer thread. There the
//! thread driving the runtime fires the alarms that are due.
//!
//! [`Instant`] is the standard library's. The one exception is a
//! `wasm32-unknown-unknown` build with the `web` feature, where the
//! standard clock does not exist and JavaScript's `performance.now()`
//! is read instead.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use pin_project_lite::pin_project;
use std::collections::BTreeMap;
use std::sync::{Condvar, LazyLock, Mutex, PoisonError};
#[cfg(not(all(feature = "web", target_family = "wasm", target_os = "unknown")))]
pub use std::time::{Duration, Instant};
// The standard clock panics in a module hosted by JavaScript.
use std::{fmt, thread};
#[cfg(all(feature = "web", target_family = "wasm", target_os = "unknown"))]
pub use web_time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Alarm(Instant, u64);

#[derive(Default)]
struct Deadlines {
    next: u64,
    pending: BTreeMap<Alarm, Waker>,
    // A cancelled timeout need not wake the clock. Even after its waker
    // is removed the thread will recheck the queue by this instant.
    sleeping_until: Option<Instant>,
    // Stands in for the timer thread on a target that has none. It asks
    // the host for a turn when an alarm must fire sooner than expected.
    host: Option<super::Hook>,
}

#[derive(Default)]
struct Clock {
    deadlines: Mutex<Deadlines>,
    changed: Condvar,
}

static CLOCK: LazyLock<Clock> = LazyLock::new(|| {
    if super::THREADS {
        thread::Builder::new()
            .name("acton-timer".into())
            .spawn(|| CLOCK.drive())
            .unwrap_or_else(|e| panic!("cannot start the Acton timer thread: {e}"));
    }
    Clock::default()
});

impl Deadlines {
    /// Removes every alarm due at `now`, earliest first.
    fn take_due(&mut self, now: Instant) -> Vec<Waker> {
        let mut due = Vec::new();
        while let Some(entry) = self.pending.first_entry() {
            if entry.key().0 > now {
                break;
            }
            due.push(entry.remove());
        }
        due
    }

    /// Returns how long the first remaining alarm is from `now`, and
    /// records that whoever fires alarms will be back by then.
    fn next_delay(&mut self, now: Instant) -> Option<Duration> {
        self.sleeping_until = self.pending.first_key_value().map(|(alarm, _)| alarm.0);
        Some(self.sleeping_until?.saturating_duration_since(now))
    }

    /// Stores a waker under the alarm's key, creating the key on first use.
    /// Also returns the waker it replaced and whether the alarm is now
    /// due before the sleeper expects to look again.
    fn arm(
        &mut self,
        deadline: Instant,
        alarm: &mut Option<Alarm>,
        wake: Waker,
    ) -> (Option<Waker>, bool) {
        let key = *alarm.get_or_insert_with(|| {
            let index = self.next;
            self.next = index
                .checked_add(1)
                .unwrap_or_else(|| panic!("timer IDs exhausted"));
            Alarm(deadline, index)
        });
        let previous = self.pending.insert(key, wake);
        // A stream of completed requests usually arms a later timeout
        // on every turn. Only interrupt the sleeper for an earlier one.
        let interrupt = previous.is_none()
            && self.sleeping_until.is_none_or(|until| deadline < until)
            && self
                .pending
                .first_key_value()
                .is_some_and(|(&first, _)| first == key);
        (previous, interrupt)
    }

    /// Returns the host to call for an alarm that interrupts it. One call
    /// covers every later alarm, until the host has looked at the queue.
    fn summon(&mut self, deadline: Instant) -> Option<super::Hook> {
        let host = self.host.clone()?;
        self.sleeping_until = Some(deadline);
        Some(host)
    }
}

/// What the thread driving a runtime found on the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Alarms {
    /// At least one alarm woke its task. Poll again before waiting.
    Fired,
    /// Nothing is due. The first alarm is this far away.
    Wait(Duration),
    /// No alarm is armed.
    Idle,
}

/// Wakes every task whose deadline has passed. A runtime calls this from
/// its driving thread on a target that has no timer thread.
pub(super) fn fire_due() -> Alarms {
    let now = Instant::now();
    let mut queue = CLOCK
        .deadlines
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let due = queue.take_due(now);
    let next = queue.next_delay(now);
    // A waker may arm or cancel a timer. Release the queue first.
    drop(queue);
    if due.is_empty() {
        return next.map_or(Alarms::Idle, Alarms::Wait);
    }
    for wake in due {
        wake.wake();
    }
    Alarms::Fired
}

/// Names the host callback for alarms armed while no driver is running.
pub(super) fn set_host(host: super::Hook) {
    CLOCK
        .deadlines
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .host = Some(host);
}

/// Whether the only thread may wait. A module hosted by an event loop,
/// such as a browser page, must return to its host instead.
const MAY_SLEEP: bool = !cfg!(all(target_family = "wasm", target_os = "unknown"));

/// Sleeps the driving thread until an alarm fires.
///
/// # Panics
///
/// Panics if no alarm is armed. The caller has no ready task, and with
/// no other thread nothing else could ever wake it. Also panics where the
/// thread must not wait at all.
pub(super) fn sleep_until_alarm() {
    loop {
        match fire_due() {
            Alarms::Fired => return,
            Alarms::Wait(_) | Alarms::Idle if !MAY_SLEEP => panic!(
                "block_on would have to wait, and this target must not block its only thread: \
                 spawn the future and let the host drive the runtime with `turn`, \
                 as the acton-web crate does"
            ),
            Alarms::Wait(remaining) => thread::sleep(remaining),
            Alarms::Idle => panic!(
                "this runtime has no ready task and no armed timer, \
                 and the target has no other thread that could wake it"
            ),
        }
    }
}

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
        let (previous, interrupt) = queue.arm(deadline, alarm, wake);
        // A driver that is taking a turn reads the queue before it returns.
        // Only a host that is away needs to be called back.
        let away = interrupt && !super::THREADS && super::Handle::try_current().is_none();
        let host = if away { queue.summon(deadline) } else { None };
        drop(queue);
        if interrupt {
            self.changed.notify_one();
        }
        if let Some(host) = host {
            host();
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

#[cfg(test)]
mod tests {
    use super::{Alarm, Deadlines, Duration, Instant};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::task::{Wake, Waker};

    struct Count(AtomicUsize);

    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn queue(start: Instant, delays: &[u64]) -> (Deadlines, Vec<Arc<Count>>) {
        let mut queue = Deadlines::default();
        let mut counts = Vec::new();
        for (index, &delay) in (0..).zip(delays) {
            let count = Arc::new(Count(AtomicUsize::new(0)));
            let alarm = Alarm(start + Duration::from_millis(delay), index);
            queue.pending.insert(alarm, Waker::from(Arc::clone(&count)));
            counts.push(count);
        }
        (queue, counts)
    }

    fn woken(counts: &[Arc<Count>]) -> Vec<usize> {
        counts
            .iter()
            .map(|count| count.0.load(Ordering::Relaxed))
            .collect()
    }

    #[test]
    fn only_alarms_at_or_before_now_are_taken_and_the_rest_keep_their_delay() {
        let start = Instant::now();
        let (mut queue, counts) = queue(start, &[30, 10, 20, 20]);
        assert_eq!(queue.next_delay(start), Some(Duration::from_millis(10)));
        assert!(queue.take_due(start).is_empty());
        assert_eq!(queue.pending.len(), 4);

        let now = start + Duration::from_millis(20);
        let due = queue.take_due(now);
        assert_eq!(due.len(), 3);
        assert_eq!(queue.pending.len(), 1);
        assert_eq!(queue.next_delay(now), Some(Duration::from_millis(10)));
        for wake in due {
            wake.wake();
        }
        assert_eq!(woken(&counts), [0, 1, 1, 1]);
    }

    #[test]
    fn only_an_alarm_due_before_the_sleeper_returns_interrupts_it() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut queue = Deadlines::default();
        let arm = |queue: &mut Deadlines, millis, slot: &mut Option<Alarm>| {
            queue.arm(at(millis), slot, Waker::noop().clone()).1
        };

        // Nobody has looked at an empty queue, so the first alarm interrupts.
        let mut first = None;
        assert!(arm(&mut queue, 50, &mut first));
        assert_eq!(queue.next_delay(start), Some(Duration::from_millis(50)));

        // The sleeper returns at 50 ms. Later and equal deadlines can wait.
        let (mut later, mut equal, mut earlier) = (None, None, None);
        assert!(!arm(&mut queue, 80, &mut later));
        assert!(!arm(&mut queue, 50, &mut equal));
        assert!(arm(&mut queue, 20, &mut earlier));
        // Polling the same timer again replaces its waker and stays quiet.
        assert!(!arm(&mut queue, 20, &mut earlier));
        assert_eq!(queue.pending.len(), 4);

        // An alarm behind an earlier one cannot be the next to fire.
        let mut behind = None;
        queue.sleeping_until = None;
        assert!(!arm(&mut queue, 30, &mut behind));
    }

    #[test]
    fn one_call_to_the_host_covers_later_alarms_until_it_looks_again() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut queue = Deadlines::default();
        assert!(queue.summon(at(10)).is_none());
        assert_eq!(queue.sleeping_until, None);

        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        queue.host = Some(Arc::new(move || {
            seen.fetch_add(1, Ordering::Relaxed);
        }));
        let mut slots = [None, None, None];
        for (slot, millis) in slots.iter_mut().zip([40, 60, 10]) {
            let (_, interrupt) = queue.arm(at(millis), slot, Waker::noop().clone());
            if interrupt {
                queue.summon(at(millis)).expect("a host is installed")();
            }
        }
        // 40 ms and 10 ms each beat what the host expected. 60 ms did not.
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(queue.sleeping_until, Some(at(10)));
    }

    #[test]
    fn an_overdue_alarm_reports_no_delay_and_an_empty_queue_reports_none() {
        let start = Instant::now();
        let (mut queue, counts) = queue(start, &[5]);
        let late = start + Duration::from_secs(1);
        assert_eq!(queue.next_delay(late), Some(Duration::ZERO));
        assert_eq!(queue.take_due(late).len(), 1);
        assert_eq!(queue.next_delay(late), None);
        assert!(queue.take_due(late).is_empty());
        assert_eq!(woken(&counts), [0]);
    }
}

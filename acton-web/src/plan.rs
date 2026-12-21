//! Decides what the host does after each turn. Nothing here touches
//! JavaScript, so the decisions are tested on any target.

use core::time::Duration;

/// How long turns may run back to back before the host gets the thread.
/// Half of a 60 Hz frame leaves room for rendering and input.
pub const SLICE: Duration = Duration::from_millis(8);

/// The longest delay `setTimeout` accepts. A larger value overflows its
/// signed 32-bit counter and fires at once.
const LONGEST_TIMER: u128 = 0x7fff_ffff;

/// The next step for the host after a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Tasks are still ready and the slice has time left. Take another turn.
    Again,
    /// Tasks are still ready and the slice is spent. Let the host run its
    /// own work, then take another turn.
    Yield,
    /// Nothing is ready. Take a turn after this many milliseconds.
    Timer(i32),
    /// Nothing is ready and no timer is armed. Wait to be called.
    Rest,
}

/// Chooses the next step from what a turn returned and how long this
/// run of turns has held the thread.
pub fn next(turn: Option<Duration>, spent: Duration, slice: Duration) -> Next {
    match turn {
        None => Next::Rest,
        Some(Duration::ZERO) if spent < slice => Next::Again,
        Some(Duration::ZERO) => Next::Yield,
        Some(delay) => Next::Timer(millis(delay)),
    }
}

/// Rounds a positive delay up to whole milliseconds for `setTimeout`.
/// Rounding down would run the turn before the timer is due.
fn millis(delay: Duration) -> i32 {
    let whole = delay.as_nanos().div_ceil(1_000_000).min(LONGEST_TIMER);
    i32::try_from(whole).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{next, Duration, Next, SLICE};

    #[test]
    fn ready_work_continues_within_the_slice_and_yields_once_it_is_spent() {
        let more = Some(Duration::ZERO);
        assert_eq!(next(more, Duration::ZERO, SLICE), Next::Again);
        let almost = SLICE.saturating_sub(Duration::from_nanos(1));
        assert_eq!(next(more, almost, SLICE), Next::Again);
        assert_eq!(next(more, SLICE, SLICE), Next::Yield);
        assert_eq!(next(more, SLICE * 3, SLICE), Next::Yield);
    }

    #[test]
    fn an_idle_runtime_rests_however_long_the_turns_took() {
        assert_eq!(next(None, Duration::ZERO, SLICE), Next::Rest);
        assert_eq!(next(None, SLICE * 2, SLICE), Next::Rest);
    }

    #[test]
    fn a_timer_is_never_scheduled_before_it_is_due() {
        let timer = |nanos| next(Some(Duration::from_nanos(nanos)), SLICE * 2, SLICE);
        assert_eq!(timer(1), Next::Timer(1));
        assert_eq!(timer(999_999), Next::Timer(1));
        assert_eq!(timer(1_000_000), Next::Timer(1));
        assert_eq!(timer(1_000_001), Next::Timer(2));
        assert_eq!(timer(20_500_000), Next::Timer(21));
    }

    #[test]
    fn a_delay_beyond_the_timer_range_is_clamped_instead_of_wrapping() {
        let longest = Duration::from_millis(0x7fff_ffff);
        let at = |delay| next(Some(delay), Duration::ZERO, SLICE);
        assert_eq!(at(longest), Next::Timer(i32::MAX));
        assert_eq!(
            at(longest + Duration::from_millis(1)),
            Next::Timer(i32::MAX)
        );
        assert_eq!(at(Duration::MAX), Next::Timer(i32::MAX));
    }
}

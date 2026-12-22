//! When the feeler of each star of a region ends.
//!
//! A timer for every star would be a task for every star. A region hears
//! from its stars how long their feelers are anyway, so it keeps one timer
//! and rings for all of them.

use super::fabric::between;
use crate::stellar::steps;
use acton_reactive::runtime::time::Instant;
use std::collections::BTreeMap;
use std::time::Duration;

/// Stars whose feelers end this close together are rung for at once. A star
/// goes to where it is by the time it hears of it, so nothing is lost if
/// that is a moment late.
const PEAL: Duration = Duration::from_millis(8);

/// A star, and how often it had laid out a feeler by the one that ends.
pub type Call = (u32, u32);

/// Which stars to ring for, and when.
#[derive(Clone, Debug, Default)]
pub struct Agenda {
    // Moments are counted in peals from here.
    since: Option<Instant>,
    calls: BTreeMap<u32, Vec<Call>>,
    // The moment the timer is set for.
    set: Option<u32>,
}

impl Agenda {
    /// Rings for a star at `when`, which is not before `now`.
    pub fn enter(&mut self, now: Instant, when: Instant, call: Call) {
        let since = *self.since.get_or_insert(now);
        let moment = steps(between(since, when) / PEAL.as_secs_f64(), 31) + 1;
        self.calls.entry(moment).or_default().push(call);
    }

    /// The moment to set a timer for and how long that is from `now`, unless
    /// one is set that rings no later.
    pub fn wind(&mut self, now: Instant) -> Option<(u32, Duration)> {
        let (next, _) = self.calls.first_key_value()?;
        if self.set.is_some_and(|set| set <= *next) {
            return None;
        }
        self.set = Some(*next);
        let when = self.since? + PEAL * *next;
        Some((*next, when.saturating_duration_since(now)))
    }

    /// The stars whose feelers have ended by `now`, when the timer that was
    /// set for `moment` rings. A timer that was overtaken by an earlier one
    /// rings for nobody.
    pub fn ring(&mut self, moment: u32, now: Instant) -> Vec<Call> {
        if self.set != Some(moment) {
            return Vec::new();
        }
        self.set = None;
        let past = self.since.map_or(0.0, |since| between(since, now));
        // A timer never rings early, but the clock may be read a little
        // coarser than it.
        let past = steps(past / PEAL.as_secs_f64(), 31).max(moment);
        let later = self.calls.split_off(&(past + 1));
        let due = std::mem::replace(&mut self.calls, later);
        due.into_values().flatten().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Agenda, Instant, PEAL};
    use std::time::Duration;

    #[test]
    fn a_region_rings_for_each_star_once_and_never_early() {
        let start = Instant::now();
        let after = |millis: u64| start + Duration::from_millis(millis);
        let mut agenda = Agenda::default();
        assert_eq!(agenda.wind(start), None);
        for (star, millis) in [(1, 500), (2, 100), (3, 101), (4, 3600)] {
            agenda.enter(start, after(millis), (star, 7));
        }
        let mut peals = Vec::new();
        let mut at = start;
        while let Some((moment, wait)) = agenda.wind(at) {
            // Nothing earlier has come up, so this one timer is enough.
            assert_eq!(agenda.wind(at), None);
            at += wait;
            peals.extend(agenda.ring(moment, at).into_iter().map(|call| (call, at)));
        }
        let order: Vec<u32> = peals.iter().map(|((star, _), _)| *star).collect();
        assert_eq!(order, [2, 3, 1, 4]);
        for (((_, laid), heard), due) in peals.into_iter().zip([100, 101, 500, 3600]) {
            assert_eq!(laid, 7);
            let late = heard.checked_duration_since(after(due));
            assert!(late.is_some_and(|late| late <= PEAL * 2), "{due}: {late:?}");
        }
    }

    #[test]
    fn an_earlier_call_takes_over_the_timer() {
        let start = Instant::now();
        let mut agenda = Agenda::default();
        agenda.enter(start, start, (0, 1));
        let (first, wait) = agenda.wind(start).expect("one star waits");
        assert_eq!(agenda.ring(first, start + wait), [(0, 1)]);
        agenda.enter(start, start + Duration::from_secs(2), (1, 1));
        let (late, _) = agenda.wind(start).expect("another star waits");
        agenda.enter(start, start + Duration::from_secs(1), (2, 1));
        let (early, wait) = agenda.wind(start).expect("it is sooner");
        assert!(early < late);
        assert_eq!(agenda.ring(early, start + wait), [(2, 1)]);
        let (again, wait) = agenda.wind(start).expect("the first still waits");
        assert_eq!(again, late);
        // The timer it had before rings, and then the one set just now.
        assert_eq!(agenda.ring(late, start + wait), [(1, 1)]);
        assert_eq!(agenda.ring(late, start + wait), []);
        assert_eq!(agenda.wind(start), None);
    }
}

//! When a firefly flashes. The rules are plain arithmetic on durations, so
//! they are tested without a clock or an actor.

use core::f64::consts::SQRT_2;
use core::time::Duration;

/// A small repeatable random source. Each firefly seeds its own, so no
/// generator is shared between actors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dice(u64);

impl Dice {
    /// Seeds a generator. Different seeds give unrelated sequences.
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next value in `0.0..1.0`.
    pub fn roll(&mut self) -> f64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        // The shift leaves 32 bits, so the conversion cannot fail.
        let high = u32::try_from(z >> 32).unwrap_or(u32::MAX);
        f64::from(high) / 4_294_967_296.0
    }

    /// The next value in `-1.0..1.0`.
    pub fn swing(&mut self) -> f64 {
        self.roll().mul_add(2.0, -1.0)
    }

    /// A value spread evenly around `centre`, at most `spread` of it away.
    pub fn around(&mut self, centre: Duration, spread: f64) -> Duration {
        centre.mul_f64(spread.mul_add(self.swing(), 1.0))
    }
}

/// How much one answer to a neighbour differs from the next. It keeps the
/// front of a wave from being a ruled line.
const WOBBLE: f64 = 0.15;

/// How the whole meadow keeps time. One broadcast changes it for everyone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    /// The time between two flashes of an undisturbed firefly.
    pub period: Duration,
    /// How long a firefly takes to answer a neighbour beside it.
    pub reaction: Duration,
    /// The share of the period a firefly rests after flashing, during
    /// which it ignores its neighbours.
    pub rest: f64,
    /// The largest share by which a firefly's own pace differs from the
    /// period.
    pub drift: f64,
}

impl Default for Tempo {
    fn default() -> Self {
        Self::from_dials(2600, 110, 45, 6)
    }
}

/// Where in its cycle a newborn firefly starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waking {
    /// The wait before its first flash.
    pub first_flash: Duration,
    /// How much longer it ignores its neighbours.
    pub rest_left: Duration,
}

impl Tempo {
    /// Builds a tempo from whole numbers, as a page's sliders supply them:
    /// milliseconds for the two times and percent for the two shares.
    /// Values outside the workable range are pulled back into it.
    pub fn from_dials(period_ms: u32, reaction_ms: u32, rest: u32, drift: u32) -> Self {
        Self {
            period: Duration::from_millis(u64::from(period_ms.clamp(400, 20_000))),
            reaction: Duration::from_millis(u64::from(reaction_ms.clamp(10, 1000))),
            rest: f64::from(rest.clamp(5, 95)) / 100.0,
            drift: f64::from(drift.min(40)) / 100.0,
        }
    }

    /// The time from one flash to the next when no neighbour interferes.
    /// `quirk` is the firefly's own lifelong pace, from -1 for the
    /// quickest to 1 for the slowest.
    pub fn wait(&self, quirk: f64) -> Duration {
        self.period
            .mul_f64(self.drift.mul_add(quirk.clamp(-1.0, 1.0), 1.0))
    }

    /// How long a firefly ignores its neighbours after a flash.
    pub fn rest_time(&self) -> Duration {
        self.period.mul_f64(self.rest)
    }

    /// Starts a newborn at a random point of its cycle, as if it had been
    /// flashing all along. Newborns therefore neither flash together nor
    /// all answer the first neighbour they hear.
    pub fn wake(&self, quirk: f64, dice: &mut Dice) -> Waking {
        let cycle = self.wait(quirk);
        let first_flash = cycle.mul_f64(dice.roll());
        let since_flash = cycle.saturating_sub(first_flash);
        Waking {
            first_flash,
            rest_left: self.rest_time().saturating_sub(since_flash),
        }
    }

    /// How long this firefly takes to answer one neighbour's flash. A
    /// neighbour at a corner is further away, so its light counts later.
    pub fn reaction_to(&self, dice: &mut Dice, diagonal: bool) -> Duration {
        let distance = if diagonal { SQRT_2 } else { 1.0 };
        dice.around(self.reaction.mul_f64(distance), WOBBLE)
    }

    /// After a change of tempo, a firefly whose timer was set for a slower
    /// meadow should not sit it out. Returns a new wait when `until_flash`
    /// is longer than this tempo ever asks of the firefly.
    pub fn catch_up(&self, until_flash: Duration, quirk: f64, dice: &mut Dice) -> Option<Duration> {
        let cycle = self.wait(quirk);
        (until_flash > cycle).then(|| cycle.mul_f64(dice.roll()))
    }
}

/// Decides whether a neighbour's flash pulls a firefly's own flash forward.
///
/// `rest_left` is how much longer it ignores neighbours, `until_flash` the
/// wait left on its timer and `reaction` the time it needs to answer.
/// Returns the shorter wait to arm, if any.
pub fn answer(rest_left: Duration, until_flash: Duration, reaction: Duration) -> Option<Duration> {
    (rest_left.is_zero() && reaction < until_flash).then_some(reaction)
}

#[cfg(test)]
mod tests {
    use super::{answer, Dice, Duration, Tempo};

    const fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn a_rested_firefly_follows_a_neighbour_only_when_that_is_sooner() {
        // Resting: it flashed too recently to care.
        assert_eq!(answer(ms(1), ms(1500), ms(80)), None);
        // Rested, and its own flash is further away than its reaction.
        assert_eq!(answer(ms(0), ms(1500), ms(80)), Some(ms(80)));
        // Already about to flash: a second neighbour changes nothing.
        assert_eq!(answer(ms(0), ms(50), ms(80)), None);
        assert_eq!(answer(ms(0), ms(80), ms(80)), None);
    }

    #[test]
    fn dials_outside_the_workable_range_are_pulled_back() {
        let wild = Tempo::from_dials(0, u32::MAX, 0, 999);
        assert_eq!((wild.period, wild.reaction), (ms(400), ms(1000)));
        assert!((wild.rest - 0.05).abs() < 1e-9 && (wild.drift - 0.4).abs() < 1e-9);
        let tame = Tempo::from_dials(2500, 60, 45, 3);
        assert_eq!((tame.period, tame.reaction), (ms(2500), ms(60)));
        assert!((tame.rest - 0.45).abs() < 1e-9 && (tame.drift - 0.03).abs() < 1e-9);
        assert!((Tempo::from_dials(1000, 50, 100, 0).rest - 0.95).abs() < 1e-9);
    }

    #[test]
    fn a_firefly_keeps_its_own_pace_within_the_drift() {
        let tempo = Tempo::from_dials(1000, 100, 30, 10);
        assert_eq!(tempo.wait(-1.0), ms(900));
        assert_eq!(tempo.wait(0.0), ms(1000));
        assert_eq!(tempo.wait(1.0), ms(1100));
        // A quirk is a share of the drift and cannot exceed it.
        assert_eq!(tempo.wait(7.0), ms(1100));
        assert_eq!(tempo.rest_time(), ms(300));
    }

    #[test]
    fn a_newborn_starts_somewhere_in_its_cycle() {
        let tempo = Tempo::from_dials(1000, 100, 30, 0);
        let mut dice = Dice::new(21);
        let (mut resting, mut soonest, mut latest) = (0, ms(1000), ms(0));
        for _ in 0..2000 {
            let waking = tempo.wake(0.0, &mut dice);
            assert!(waking.first_flash < ms(1000));
            // It rests for what is left of 300 ms after a flash that
            // would have come one cycle before its first.
            let since_flash = ms(1000).saturating_sub(waking.first_flash);
            assert_eq!(waking.rest_left, ms(300).saturating_sub(since_flash));
            resting += u32::from(!waking.rest_left.is_zero());
            soonest = soonest.min(waking.first_flash);
            latest = latest.max(waking.first_flash);
        }
        assert!((500..700).contains(&resting), "{resting} of 2000 resting");
        assert!(
            soonest < ms(20) && latest > ms(980),
            "{soonest:?} {latest:?}"
        );
    }

    #[test]
    fn answers_wobble_and_corners_count_later() {
        let tempo = Tempo::from_dials(1000, 100, 50, 10);
        let mut dice = Dice::new(11);
        for _ in 0..500 {
            assert!((ms(85)..=ms(115)).contains(&tempo.reaction_to(&mut dice, false)));
            let corner = tempo.reaction_to(&mut dice, true);
            assert!((ms(120)..=ms(163)).contains(&corner), "{corner:?}");
        }
    }

    #[test]
    fn only_a_timer_set_for_a_slower_meadow_is_replaced() {
        let tempo = Tempo::from_dials(1000, 100, 50, 10);
        let mut dice = Dice::new(5);
        assert_eq!(tempo.catch_up(ms(1100), 1.0, &mut dice), None);
        assert_eq!(tempo.catch_up(ms(300), 0.0, &mut dice), None);
        let sooner = tempo.catch_up(ms(15_000), 0.0, &mut dice);
        assert!(sooner.is_some_and(|wait| wait < ms(1000)), "{sooner:?}");
    }

    #[test]
    fn dice_repeat_for_a_seed_differ_between_seeds_and_stay_in_range() {
        let (mut first, mut again, mut other) = (Dice::new(7), Dice::new(7), Dice::new(8));
        let rolls: Vec<f64> = (0..1000).map(|_| first.roll()).collect();
        assert!(rolls.iter().all(|roll| (0.0..1.0).contains(roll)));
        assert!(rolls
            .iter()
            .all(|roll| roll.to_bits() == again.roll().to_bits()));
        assert!(rolls
            .iter()
            .any(|roll| roll.to_bits() != other.roll().to_bits()));
        let mean = rolls.iter().sum::<f64>() / 1000.0;
        assert!((0.45..0.55).contains(&mean), "mean {mean}");
        assert!((0..1000).all(|_| (-1.0..1.0).contains(&first.swing())));
    }

    #[test]
    fn a_jittered_duration_stays_within_its_spread() {
        let mut dice = Dice::new(3);
        for _ in 0..1000 {
            let wait = dice.around(ms(1000), 0.25);
            assert!((ms(750)..=ms(1250)).contains(&wait), "{wait:?}");
        }
        assert_eq!(dice.around(ms(1000), 0.0), ms(1000));
    }
}

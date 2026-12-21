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

    /// A value spread evenly around `centre`, at most `spread` of it away.
    pub fn around(&mut self, centre: Duration, spread: f64) -> Duration {
        centre.mul_f64(spread.mul_add(self.roll().mul_add(2.0, -1.0), 1.0))
    }
}

/// How the whole meadow keeps time. One broadcast changes it for everyone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    /// The time between two flashes of an undisturbed firefly.
    pub period: Duration,
    /// How long a firefly takes to answer a neighbour beside it.
    pub reaction: Duration,
    /// The share of its period a firefly rests after flashing, during
    /// which it ignores its neighbours.
    pub rest: f64,
    /// The share by which each firefly's waits differ from the tempo.
    pub drift: f64,
}

impl Default for Tempo {
    fn default() -> Self {
        Self::from_dials(3200, 70, 50, 4)
    }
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

    /// The wait before a newborn's first flash: anywhere within a period,
    /// so that newborns do not flash together.
    pub fn first_wait(&self, dice: &mut Dice) -> Duration {
        self.period.mul_f64(dice.roll())
    }

    /// The wait from one flash to the next when no neighbour interferes.
    pub fn wait(&self, dice: &mut Dice) -> Duration {
        dice.around(self.period, self.drift)
    }

    /// How long this firefly takes to answer one neighbour's flash. A
    /// neighbour at a corner is further away, so its light counts later.
    pub fn reaction_to(&self, dice: &mut Dice, diagonal: bool) -> Duration {
        let distance = if diagonal { SQRT_2 } else { 1.0 };
        dice.around(self.reaction.mul_f64(distance), self.drift)
    }

    /// Decides whether a neighbour's flash pulls this firefly's own flash
    /// forward. `since_flash` is the time since it last flashed, or `None`
    /// before its first. `until_flash` is the wait left on its timer.
    /// Returns the shorter wait to arm, if any.
    pub fn answer(
        &self,
        since_flash: Option<Duration>,
        until_flash: Duration,
        reaction: Duration,
    ) -> Option<Duration> {
        let resting = since_flash.is_some_and(|since| since < self.period.mul_f64(self.rest));
        (!resting && reaction < until_flash).then_some(reaction)
    }

    /// After a change of tempo, a firefly whose timer was set for a much
    /// slower meadow should not sit it out. Returns a new wait when
    /// `until_flash` is longer than this tempo ever asks for.
    pub fn catch_up(&self, until_flash: Duration, dice: &mut Dice) -> Option<Duration> {
        (until_flash > self.period.mul_f64(1.0 + self.drift)).then(|| self.first_wait(dice))
    }
}

#[cfg(test)]
mod tests {
    use super::{Dice, Duration, Tempo};

    const fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn a_rested_firefly_follows_a_neighbour_only_when_that_is_sooner() {
        let tempo = Tempo::from_dials(3000, 80, 50, 0);
        // Resting: it flashed too recently to care.
        assert_eq!(tempo.answer(Some(ms(1499)), ms(1501), ms(80)), None);
        // Rested, and its own flash is further away than its reaction.
        assert_eq!(tempo.answer(Some(ms(1500)), ms(1500), ms(80)), Some(ms(80)));
        // Already about to flash: a second neighbour changes nothing.
        assert_eq!(tempo.answer(Some(ms(2950)), ms(50), ms(80)), None);
        assert_eq!(tempo.answer(Some(ms(2920)), ms(80), ms(80)), None);
        // A newborn has never flashed and joins the next wave at once.
        assert_eq!(tempo.answer(None, ms(2000), ms(80)), Some(ms(80)));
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
    fn waits_stay_within_the_drift_and_corners_count_later() {
        let tempo = Tempo::from_dials(1000, 100, 50, 10);
        let mut dice = Dice::new(11);
        for _ in 0..500 {
            assert!((ms(900)..=ms(1100)).contains(&tempo.wait(&mut dice)));
            assert!(tempo.first_wait(&mut dice) < ms(1000));
            assert!((ms(90)..=ms(110)).contains(&tempo.reaction_to(&mut dice, false)));
            let corner = tempo.reaction_to(&mut dice, true);
            assert!((ms(127)..=ms(156)).contains(&corner), "{corner:?}");
        }
    }

    #[test]
    fn only_a_timer_set_for_a_much_slower_meadow_is_replaced() {
        let tempo = Tempo::from_dials(1000, 100, 50, 10);
        let mut dice = Dice::new(5);
        assert_eq!(tempo.catch_up(ms(1100), &mut dice), None);
        assert_eq!(tempo.catch_up(ms(300), &mut dice), None);
        let sooner = tempo.catch_up(ms(15_000), &mut dice);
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

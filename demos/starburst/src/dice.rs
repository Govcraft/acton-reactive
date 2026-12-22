//! A small repeatable random source. Each star seeds its own, so no
//! generator is shared between actors.

use core::f64::consts::TAU;
use core::time::Duration;

/// A generator of repeatable random numbers.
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

    /// The next value of a bell curve around zero with a spread of one.
    pub fn bell(&mut self) -> f64 {
        // Box and Muller. One minus the roll is never zero.
        let reach = (-2.0 * (1.0 - self.roll()).ln()).sqrt();
        reach * (TAU * self.roll()).cos()
    }

    /// A value spread evenly around `centre`, at most `spread` of it away.
    pub fn around(&mut self, centre: Duration, spread: f64) -> Duration {
        centre.mul_f64(spread.mul_add(self.swing(), 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::{Dice, Duration};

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
    fn a_bell_is_centred_on_zero_with_a_spread_of_one() {
        let mut dice = Dice::new(19);
        let draws: Vec<f64> = (0..4000).map(|_| dice.bell()).collect();
        let mean = draws.iter().sum::<f64>() / 4000.0;
        let spread = (draws.iter().map(|draw| draw * draw).sum::<f64>() / 4000.0).sqrt();
        assert!(mean.abs() < 0.06, "mean {mean}");
        assert!((0.94..1.06).contains(&spread), "spread {spread}");
        assert!(draws.iter().all(|draw| draw.is_finite()));
    }

    #[test]
    fn a_jittered_duration_stays_within_its_spread() {
        let mut dice = Dice::new(3);
        let second = Duration::from_secs(1);
        for _ in 0..1000 {
            let wait = dice.around(second, 0.25);
            assert!((second.mul_f64(0.75)..=second.mul_f64(1.25)).contains(&wait));
        }
        assert_eq!(dice.around(second, 0.0), second);
    }
}

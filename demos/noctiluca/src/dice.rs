//! A small repeatable random source.

use core::f32::consts::TAU;

/// A generator of repeatable random numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dice(u64);

impl Dice {
    /// Seeds a generator. Different seeds give unrelated sequences.
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next value in `0.0..1.0`.
    pub fn roll(&mut self) -> f32 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        // 23 random bits behind the exponent of one.
        let bits = u32::try_from(z >> 41).unwrap_or(0);
        f32::from_bits(0x3f80_0000 | bits) - 1.0
    }

    /// The next value of a bell curve around zero with a spread of one.
    pub fn bell(&mut self) -> f32 {
        // Box and Muller. One minus the roll is never zero.
        let reach = (-2.0 * (1.0 - self.roll()).ln()).sqrt();
        reach * (TAU * self.roll()).cos()
    }
}

#[cfg(test)]
mod tests {
    use super::Dice;

    #[test]
    fn dice_repeat_for_a_seed_differ_between_seeds_and_stay_in_range() {
        let rolls = |seed| {
            let mut dice = Dice::new(seed);
            (0..1000).map(|_| dice.roll()).collect::<Vec<f32>>()
        };
        assert_eq!(rolls(7), rolls(7));
        assert_ne!(rolls(7), rolls(8));
        assert!(rolls(7).iter().all(|roll| (0.0..1.0).contains(roll)));
        let mean = rolls(7).iter().sum::<f32>() / 1000.0;
        assert!((0.45..0.55).contains(&mean), "mean {mean}");
    }

    #[test]
    fn a_bell_is_centred_on_zero_with_a_spread_of_one() {
        let mut dice = Dice::new(19);
        let draws: Vec<f32> = (0..4000).map(|_| dice.bell()).collect();
        let mean = draws.iter().sum::<f32>() / 4000.0;
        let spread = (draws.iter().map(|draw| draw * draw).sum::<f32>() / 4000.0).sqrt();
        assert!(mean.abs() < 0.06, "mean {mean}");
        assert!((0.94..1.06).contains(&spread), "spread {spread}");
    }
}

//! What one speck knows, and how it drifts and glows.
//!
//! The specks are Noctiluca, the sea sparkle: single cells that drift with
//! the water and flash blue when it shears them.

use crate::dice::Dice;
use crate::flow::{whole, Flow};

/// The highest speed that can be told, in parts of the sea a second.
pub const FASTEST: f32 = 2.0;
/// How many steps a speed is told in for one part of the sea a second.
const FINE: f32 = 16_383.0;
/// How strong the shear has to be for a speck to give half its light, in
/// changes of speed a second.
const STARTLED: f32 = 9.0;
/// How much of its light a speck keeps over a second.
const AFTERGLOW: f32 = 0.3;
/// How far eddies too small for the grid push a speck about in a second, in
/// heights of the sea. As with every random walk, four times as long a time
/// takes it twice as far.
const JOSTLE: f32 = 0.0042;

/// A speck: where it is, how fast it drifts, and how brightly it glows, from
/// zero to one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Speck {
    pub at: [f32; 2],
    pub pace: [f32; 2],
    pub glow: f32,
}

/// The way a speck takes until it next hears from the grid. This is all the
/// page needs to draw it at any moment in between.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Leg {
    pub from: Speck,
    /// How fast the water flows that carries it.
    pub water: [f32; 2],
    /// How brightly it glows at the end.
    pub glow: f32,
}

impl Speck {
    /// Lets the water carry the speck for as long as this flow lasts, and
    /// says which way it took.
    pub fn ride(&mut self, flow: &Flow) -> Leg {
        let from = *self;
        // It feels the water where it will be half way.
        let half = flow.lasts / 2.0;
        let felt = flow.at([
            self.pace[0].mul_add(half, self.at[0]),
            self.pace[1].mul_add(half, self.at[1]),
        ]);
        let mut chance = self.chance();
        let jostle = 2.0 * JOSTLE / flow.lasts.sqrt();
        let water = [
            (chance.roll() - 0.5).mul_add(jostle / flow.ratio, felt.speed[0]),
            (chance.roll() - 0.5).mul_add(jostle, felt.speed[1]),
        ];
        for ((at, pace), water) in self.at.iter_mut().zip(&mut self.pace).zip(water) {
            // Drag closes the gap to the water's speed. This is the exact
            // answer for water that flows evenly.
            let gap = *pace - water;
            *at = gap
                .mul_add(flow.glide, water.mul_add(flow.lasts, *at))
                .rem_euclid(1.0);
            *pace = gap.mul_add(flow.kept, water);
        }
        self.glow = flash(felt.shear).max(self.glow * AFTERGLOW.powf(flow.lasts));
        Leg {
            from,
            water,
            glow: self.glow,
        }
    }

    /// Dice of its own. No two specks are in the same state, so what a speck
    /// knows already is as good as a random number.
    fn chance(&self) -> Dice {
        let bits = |value: f32| u64::from(value.to_bits());
        Dice::new(bits(self.at[0]) << 32 ^ bits(self.at[1]) ^ bits(self.pace[0]) << 16)
    }
}

/// How brightly a speck flashes when the water shears it.
fn flash(shear: f32) -> f32 {
    // Weak shear leaves it dark.
    let startled = (shear / STARTLED).powi(4);
    startled / (1.0 + startled)
}

impl Leg {
    /// The leg in four words: the place, the pace, the water's speed, and
    /// the glow at the beginning and at the end. Each is two numbers of 16
    /// bits, the first in the lower half.
    pub fn packed(&self) -> [u32; 4] {
        let place = |part: f32| whole(part.mul_add(65_536.0, 0.5)) & 0xffff;
        let speed =
            |speed: f32| whole((speed.clamp(-FASTEST, FASTEST) + FASTEST).mul_add(FINE, 0.5));
        let light = |glow: f32| whole(glow.clamp(0.0, 1.0).mul_add(65_535.0, 0.5));
        [
            word(self.from.at.map(place)),
            word(self.from.pace.map(speed)),
            word(self.water.map(speed)),
            word([self.from.glow, self.glow].map(light)),
        ]
    }
}

/// Two numbers of 16 bits in one word.
fn word([low, high]: [usize; 2]) -> u32 {
    u32::try_from(high << 16 | low).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{flash, Leg, Speck, AFTERGLOW, FINE, STARTLED};
    use crate::flow::{real, Flow, LAG};
    use core::time::Duration;

    fn steady(speed: [f32; 2], lasts: Duration) -> Flow {
        Flow::new((4, 4), 1.0, vec![speed; 16], lasts).expect("it fits")
    }

    #[test]
    fn a_speck_takes_up_the_speed_of_the_water() {
        let mut speck = Speck {
            at: [0.5, 0.5],
            ..Speck::default()
        };
        speck.ride(&steady([0.5, -1.0], LAG));
        // After one lag, all but 1/e of the gap is closed.
        let part = 1.0 - (-1.0_f32).exp();
        assert!(
            0.5_f32.mul_add(-part, speck.pace[0]).abs() < 0.02,
            "{speck:?}"
        );
        assert!((speck.pace[1] + part).abs() < 0.02, "{speck:?}");
        for _ in 0..40 {
            speck.ride(&steady([0.5, -1.0], LAG));
        }
        assert!((speck.pace[0] - 0.5).abs() < 0.02, "{speck:?}");
        assert!(speck.at.iter().all(|part| (0.0..1.0).contains(part)));
    }

    #[test]
    fn a_speck_goes_where_its_leg_says() {
        let mut speck = Speck {
            at: [0.2, 0.7],
            pace: [0.4, 0.1],
            glow: 0.0,
        };
        let lasts = Duration::from_millis(125);
        let leg = speck.ride(&steady([-0.1, 0.05], lasts));
        for axis in 0..2 {
            // The page works this out for every frame.
            let (tau, water) = (LAG.as_secs_f32(), leg.water[axis]);
            let kept = (-lasts.as_secs_f32() / tau).exp();
            let glide = (leg.from.pace[axis] - water) * tau * (1.0 - kept);
            let there = water.mul_add(lasts.as_secs_f32(), leg.from.at[axis]) + glide;
            assert!((speck.at[axis] - there).abs() < 1e-6, "{speck:?}");
        }
    }

    #[test]
    fn eddies_do_not_wring_all_specks_into_lines() {
        // Specks that start as one drift apart, because each is jostled.
        let begun = Speck {
            at: [0.5, 0.5],
            ..Speck::default()
        };
        let mut near = Speck {
            at: [0.5, 0.500_01],
            ..begun
        };
        let mut speck = begun;
        for _ in 0..80 {
            speck.ride(&steady([0.0; 2], Duration::from_millis(125)));
            near.ride(&steady([0.0; 2], Duration::from_millis(125)));
        }
        let apart = (speck.at[0] - near.at[0]).hypot(speck.at[1] - near.at[1]);
        assert!((0.001..0.1).contains(&apart), "{apart}");
    }

    #[test]
    fn an_eddy_throws_a_speck_out() {
        let side = 64_usize;
        let speeds = (0..side * side)
            .map(|nth| {
                let part = |cell: usize| real(cell) / 64.0 - 0.5;
                let (x, y) = (part(nth % side), part(nth / side));
                [-5.0 * y, 5.0 * x]
            })
            .collect();
        let eddy =
            Flow::new((side, side), 1.0, speeds, Duration::from_millis(50)).expect("it fits");
        let mut speck = Speck {
            at: [0.6, 0.5],
            pace: [0.0, 0.5],
            glow: 0.0,
        };
        for _ in 0..30 {
            speck.ride(&eddy);
        }
        let out = (speck.at[0] - 0.5).hypot(speck.at[1] - 0.5);
        assert!(out > 0.15, "it is {out} away");
    }

    #[test]
    fn shear_lights_a_speck_and_it_fades_when_the_water_calms() {
        assert!(flash(STARTLED / 4.0) < 0.01, "quiet water stays dark");
        assert!((flash(STARTLED) - 0.5).abs() < 1e-6);
        let mut speck = Speck {
            glow: 0.8,
            ..Speck::default()
        };
        let leg = speck.ride(&steady([0.0; 2], Duration::from_secs(1)));
        assert!(
            0.8_f32.mul_add(-AFTERGLOW, leg.glow).abs() < 1e-6,
            "{leg:?}"
        );
        assert!((leg.from.glow - 0.8).abs() < 1e-6, "{leg:?}");
    }

    #[test]
    fn a_packed_leg_says_the_same() {
        let leg = Leg {
            from: Speck {
                at: [0.25, 0.999_999],
                pace: [-0.5, 9.0],
                glow: 0.0,
            },
            water: [0.0, -2.0],
            glow: 1.0,
        };
        let [at, pace, water, glow] = leg.packed();
        assert_eq!(at, 0x4000, "the far edge is the near one");
        assert_eq!(glow, 0xffff_0000);
        let speed = |half: u32| f32::from(u16::try_from(half & 0xffff).unwrap_or(0)) / FINE - 2.0;
        assert!((speed(pace) + 0.5).abs() < 1e-4);
        assert!(
            (speed(pace >> 16) - 2.0).abs() < 1e-4,
            "no faster than can be told"
        );
        assert!(speed(water).abs() < 1e-4);
        assert!((speed(water >> 16) + 2.0).abs() < 1e-4);
    }
}

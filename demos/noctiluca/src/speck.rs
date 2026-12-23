//! What one speck knows, and how it drifts.

use crate::flow::{whole, Flow};

/// The highest speed that can be told, in parts of the sea a second.
pub const FASTEST: f32 = 2.0;
/// How many steps a speed is told in for one part of the sea a second.
const FINE: f32 = 16_383.0;

/// A speck: where it is, and how fast it drifts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Speck {
    pub at: [f32; 2],
    pub pace: [f32; 2],
}

/// The way a speck takes until it next hears from the grid. This is all the
/// page needs to draw it at any moment in between.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Leg {
    pub from: Speck,
    /// How fast the water flows that carries it.
    pub water: [f32; 2],
}

impl Speck {
    /// Lets the water carry the speck for as long as this flow lasts, and
    /// says which way it took.
    pub fn ride(&mut self, flow: &Flow) -> Leg {
        let from = *self;
        // It feels the water where it will be half way.
        let half = flow.lasts / 2.0;
        let water = flow.at([
            self.pace[0].mul_add(half, self.at[0]),
            self.pace[1].mul_add(half, self.at[1]),
        ]);
        for ((at, pace), water) in self.at.iter_mut().zip(&mut self.pace).zip(water) {
            // Drag closes the gap to the water's speed. This is the exact
            // answer for water that flows evenly.
            let gap = *pace - water;
            *at = gap
                .mul_add(flow.glide, water.mul_add(flow.lasts, *at))
                .rem_euclid(1.0);
            *pace = gap.mul_add(flow.kept, water);
        }
        Leg { from, water }
    }
}

impl Leg {
    /// The leg in three words: the place, the pace and the water's speed,
    /// each as two numbers of 16 bits, the first in the lower half.
    pub fn packed(&self) -> [u32; 3] {
        let place = |part: f32| whole(part.mul_add(65_536.0, 0.5)) & 0xffff;
        let speed =
            |speed: f32| whole((speed.clamp(-FASTEST, FASTEST) + FASTEST).mul_add(FINE, 0.5));
        [
            word(self.from.at.map(place)),
            word(self.from.pace.map(speed)),
            word(self.water.map(speed)),
        ]
    }
}

/// Two numbers of 16 bits in one word.
fn word([low, high]: [usize; 2]) -> u32 {
    u32::try_from(high << 16 | low).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Leg, Speck, FINE};
    use crate::flow::{Flow, LAG};
    use core::time::Duration;

    fn steady(speed: [f32; 2], lasts: Duration) -> Flow {
        Flow::new(4, 4, vec![speed; 16], lasts).expect("it fits")
    }

    #[test]
    fn a_speck_takes_up_the_speed_of_the_water() {
        let mut speck = Speck {
            at: [0.5, 0.5],
            pace: [0.0, 0.0],
        };
        speck.ride(&steady([0.1, -0.2], LAG));
        // After one lag, all but 1/e of the gap is closed.
        let part = 1.0 - (-1.0_f32).exp();
        assert!(
            0.1_f32.mul_add(-part, speck.pace[0]).abs() < 1e-6,
            "{speck:?}"
        );
        assert!(
            0.2_f32.mul_add(part, speck.pace[1]).abs() < 1e-6,
            "{speck:?}"
        );
        for _ in 0..40 {
            speck.ride(&steady([0.1, -0.2], LAG));
        }
        assert!((speck.pace[0] - 0.1).abs() < 1e-6, "{speck:?}");
        assert!(speck.at.iter().all(|part| (0.0..1.0).contains(part)));
    }

    #[test]
    fn many_short_rides_lead_where_one_long_one_does() {
        let begun = Speck {
            at: [0.2, 0.7],
            pace: [0.4, 0.1],
        };
        let (mut once, mut often) = (begun, begun);
        once.ride(&steady([-0.1, 0.05], Duration::from_millis(400)));
        for _ in 0..8 {
            often.ride(&steady([-0.1, 0.05], Duration::from_millis(50)));
        }
        for axis in 0..2 {
            assert!(
                (once.at[axis] - often.at[axis]).abs() < 1e-5,
                "{once:?} {often:?}"
            );
            assert!((once.pace[axis] - often.pace[axis]).abs() < 1e-5);
        }
    }

    #[test]
    fn an_eddy_throws_a_speck_out() {
        let side = 64_usize;
        let speeds = (0..side * side)
            .map(|nth| {
                let part = |cell: usize| crate::flow::real(cell) / 64.0 - 0.5;
                let (x, y) = (part(nth % side), part(nth / side));
                [-2.0 * y, 2.0 * x]
            })
            .collect();
        let eddy = Flow::new(side, side, speeds, Duration::from_millis(50)).expect("it fits");
        let mut speck = Speck {
            at: [0.55, 0.5],
            pace: [0.0, 0.1],
        };
        for _ in 0..40 {
            speck.ride(&eddy);
        }
        let out = (speck.at[0] - 0.5).hypot(speck.at[1] - 0.5);
        assert!(out > 0.08, "it is {out} away");
    }

    #[test]
    fn a_packed_leg_says_the_same() {
        let leg = Leg {
            from: Speck {
                at: [0.25, 0.999_999],
                pace: [-0.5, 9.0],
            },
            water: [0.0, -2.0],
        };
        let [at, pace, water] = leg.packed();
        assert_eq!(at, 0x4000, "the far edge is the near one");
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

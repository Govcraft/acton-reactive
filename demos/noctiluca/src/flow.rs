//! How the water flows at one moment, as the specks get to see it.
//!
//! Places are parts of the sea, from zero to one both ways, and speeds are
//! parts of it a second. The sea has no shore: what leaves at one side comes
//! back at the other.

use core::time::Duration;

/// How long the water takes to win a speck over to its own speed. A speck is
/// a little heavier than water, so an eddy throws it out, and the specks
/// gather in threads between the eddies.
pub const LAG: Duration = Duration::from_millis(220);

/// The largest whole number that is not above `value`, which has to be from
/// zero to eight million.
#[inline]
pub fn whole(value: f32) -> usize {
    // From 2^23 on, a float's last bits count in ones.
    let counted = (value.floor() + 8_388_608.0).to_bits() & 0x007f_ffff;
    usize::try_from(counted).unwrap_or(0)
}

/// A small number as a float.
pub fn real(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

/// The flow of the water, on a grid of points.
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    across: usize,
    down: usize,
    speeds: Vec<[f32; 2]>,
    /// How many seconds it lasts.
    pub lasts: f32,
    /// How much of its own speed a speck has left after that.
    pub kept: f32,
    /// How many seconds' worth of that speed it covers by then.
    pub glide: f32,
}

impl Flow {
    /// A flow on so many points across and down, both powers of two, that
    /// lasts for a while.
    ///
    /// Returns nothing if there are not as many speeds as points.
    pub fn new(across: usize, down: usize, speeds: Vec<[f32; 2]>, lasts: Duration) -> Option<Self> {
        let fits = across.is_power_of_two() && down.is_power_of_two();
        if !fits || speeds.len() != across * down {
            return None;
        }
        let kept = (-lasts.as_secs_f32() / LAG.as_secs_f32()).exp();
        Some(Self {
            across,
            down,
            speeds,
            lasts: lasts.as_secs_f32(),
            kept,
            glide: LAG.as_secs_f32() * (1.0 - kept),
        })
    }

    /// The speed of the water at a place, blended from the four points
    /// around it.
    pub fn at(&self, place: [f32; 2]) -> [f32; 2] {
        let x = place[0].rem_euclid(1.0) * real(self.across);
        let y = place[1].rem_euclid(1.0) * real(self.down);
        let (left, top) = (whole(x), whole(y));
        let (along, below) = (x.fract(), y.fract());
        let point = |column: usize, row: usize| {
            let nth = (row & (self.down - 1)) * self.across + (column & (self.across - 1));
            self.speeds.get(nth).copied().unwrap_or_default()
        };
        let upper = blend(point(left, top), point(left + 1, top), along);
        let lower = blend(point(left, top + 1), point(left + 1, top + 1), along);
        blend(upper, lower, below)
    }
}

/// The value `part` of the way from one to the other.
fn blend(from: [f32; 2], to: [f32; 2], part: f32) -> [f32; 2] {
    [
        (to[0] - from[0]).mul_add(part, from[0]),
        (to[1] - from[1]).mul_add(part, from[1]),
    ]
}

#[cfg(test)]
mod tests {
    use super::{real, whole, Flow};
    use core::time::Duration;

    #[test]
    fn whole_numbers_are_cut_off_downwards() {
        for (value, cut) in [
            (0.0, 0),
            (0.99, 0),
            (1.0, 1),
            (511.6, 511),
            (65_535.9, 65_535),
        ] {
            assert_eq!(whole(value), cut, "{value}");
        }
    }

    #[test]
    fn a_flow_is_exact_on_its_points_even_between_them_and_goes_round() {
        let speeds = (0..32).map(|nth| [real(nth % 8), real(nth / 8)]).collect();
        let flow = Flow::new(8, 4, speeds, Duration::from_millis(125)).expect("it fits");
        let near = |place, expected: [f32; 2]| {
            let found = flow.at(place);
            let off = (found[0] - expected[0]).abs() + (found[1] - expected[1]).abs();
            assert!(off < 1e-4, "{place:?}: {found:?}, not {expected:?}");
        };
        near([0.25, 0.5], [2.0, 2.0]);
        near([2.5 / 8.0, 0.375], [2.5, 1.5]);
        // Half way from the last column back to the first.
        near([7.5 / 8.0, 0.0], [3.5, 0.0]);
        near([1.25, -0.5], [2.0, 2.0]);
    }

    #[test]
    fn a_flow_needs_a_speed_for_every_point() {
        let second = Duration::from_secs(1);
        assert_eq!(Flow::new(4, 4, vec![[0.0; 2]; 15], second), None);
        assert_eq!(Flow::new(3, 4, vec![[0.0; 2]; 12], second), None);
    }
}

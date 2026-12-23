//! How the water flows at one moment, as the specks get to see it.
//!
//! Places are parts of the sea, from zero to one both ways, and speeds are
//! parts of it a second. The sea has no shore: what leaves at one side comes
//! back at the other.

use crate::dice::Dice;
use crate::speck::{flash, Course, Current, Span};
use core::time::Duration;
use rustfft::num_complex::Complex32;

/// How far the water may be from what a speck expects before it has to hear
/// of it, in heights of the sea a second.
const SLACK: f32 = 0.028;
/// How fast eddies too small for the grid carry a speck at most, in heights
/// of the sea a second. They keep specks that meet from staying together.
const JOSTLE: f32 = 0.012;
/// How much brighter than it glows a speck has to flash to hear of it.
const DIM: f32 = 0.12;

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

/// What a speck feels of the water around it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Felt {
    /// How fast the water flows, in parts of the sea a second.
    pub speed: [f32; 2],
    /// How strongly the water shears it there: the square of that, in changes
    /// of speed a second.
    pub strain: f32,
}

/// The flow of the water, on a grid of points.
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    across: usize,
    down: usize,
    speeds: Vec<[f32; 2]>,
    /// How many times as wide as high the sea is.
    pub ratio: f32,
    /// How long it lasts.
    pub lasts: Span,
}

impl Flow {
    /// A flow on so many points across and down, both powers of two, that
    /// lasts for a while. The sea is `ratio` times as wide as it is high.
    ///
    /// Returns nothing if there are not as many speeds as points.
    pub fn new(
        (across, down): (usize, usize),
        ratio: f32,
        speeds: Vec<[f32; 2]>,
        lasts: Duration,
    ) -> Option<Self> {
        let fits = across.is_power_of_two() && down.is_power_of_two();
        if !fits || speeds.len() != across * down {
            return None;
        }
        Some(Self {
            across,
            down,
            speeds,
            ratio,
            lasts: Span::new(lasts.as_secs_f32()),
        })
    }

    /// Whether a speck that has kept to this course for so long finds the
    /// water there as it expects it. If not, says what it feels.
    pub fn surprise(&self, course: &Course, span: Span) -> Option<Felt> {
        let felt = self.at(course.place(span));
        let water = course.water(span);
        let off = [
            (felt.speed[0] - water[0]) * self.ratio,
            felt.speed[1] - water[1],
        ];
        let astray = off[0].mul_add(off[0], off[1] * off[1]) > SLACK * SLACK;
        let flash = flash(felt.strain);
        let brighter = flash > DIM && flash > course.glow(span) + DIM;
        (astray || brighter).then_some(felt)
    }

    /// The current at a place where a speck feels the water like this, given
    /// how the water flowed one beat ago.
    pub fn current(&self, before: &Self, place: [f32; 2], felt: &Felt) -> Current {
        // The water changes where the speck is, and the speck gets to where
        // it flows in another way.
        let half = self.lasts.lasted / 2.0;
        let on = self.at([
            felt.speed[0].mul_add(half, place[0]),
            felt.speed[1].mul_add(half, place[1]),
        ]);
        let was = before.at(place);
        let change = |axis: usize| {
            let on = (on.speed[axis] - felt.speed[axis]) / half;
            let here = (felt.speed[axis] - was.speed[axis]) / self.lasts.lasted;
            on + here
        };
        let mut dice =
            Dice::new(u64::from(place[0].to_bits()) << 32 | u64::from(place[1].to_bits()));
        let mut jostle = || dice.roll().mul_add(2.0 * JOSTLE, -JOSTLE);
        Current {
            speed: [
                felt.speed[0] + jostle() / self.ratio,
                felt.speed[1] + jostle(),
            ],
            change: [change(0), change(1)],
            flash: flash(felt.strain),
        }
    }

    /// What a speck feels at a place, blended from the four points around
    /// it.
    pub fn at(&self, place: [f32; 2]) -> Felt {
        let (across, down) = (real(self.across), real(self.down));
        let (x, y) = (lap(place[0]) * across, lap(place[1]) * down);
        let (left, top) = (whole(x), whole(y));
        let (along, below) = (x.fract(), y.fract());
        let point = |column: usize, row: usize| {
            let nth = (row & (self.down - 1)) * self.across + (column & (self.across - 1));
            let [wide, high] = self.speeds.get(nth).copied().unwrap_or_default();
            Complex32::new(wide, high)
        };
        let near = [point(left, top), point(left, top + 1)];
        let far = [point(left + 1, top), point(left + 1, top + 1)];
        let upper = blend(near[0], far[0], along);
        let lower = blend(near[1], far[1], along);
        // How the speed changes from side to side, and from top to bottom.
        let aside = (blend(far[0], far[1], below) - blend(near[0], near[1], below)) * across;
        let under = (lower - upper) * down;
        // How fast that stretches the water one way, and how fast it slants.
        let slant = aside.unscale(self.ratio).im + under.scale(self.ratio).re;
        let speed = blend(upper, lower, below);
        Felt {
            speed: [speed.re, speed.im],
            strain: Complex32::new(2.0 * aside.re, slant).norm_sqr(),
        }
    }
}

/// Where a place is when the sea is as wide and high as one. Much cheaper
/// than a remainder.
pub fn lap(part: f32) -> f32 {
    part - part.floor()
}

/// The value `part` of the way from one to the other. A browser has no fast
/// way to multiply and add in one step, so this does it in two.
fn blend(from: Complex32, to: Complex32, part: f32) -> Complex32 {
    from + (to - from) * part
}

#[cfg(test)]
mod tests {
    use super::{real, whole, Flow};
    use crate::speck::{Course, Span};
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
        let flow = Flow::new((8, 4), 1.0, speeds, Duration::from_millis(125)).expect("it fits");
        let near = |place, expected: [f32; 2]| {
            let found = flow.at(place).speed;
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
        assert_eq!(Flow::new((4, 4), 1.0, vec![[0.0; 2]; 15], second), None);
        assert_eq!(Flow::new((3, 4), 1.0, vec![[0.0; 2]; 12], second), None);
    }

    #[test]
    fn sliding_layers_shear_a_speck_but_turning_water_does_not() {
        let feel = |ratio: f32, speed: fn(f32, f32) -> [f32; 2]| {
            let speeds = (0..256)
                .map(|nth| speed(real(nth % 16) / 16.0, real(nth / 16) / 16.0))
                .collect();
            let flow = Flow::new((16, 16), ratio, speeds, Duration::from_secs(1));
            flow.expect("it fits").at([0.53, 0.47]).strain
        };
        // The top flows slower than the bottom, by 3 parts a second. In a
        // sea twice as wide, that is 6 heights, and its square is 36.
        assert!((feel(2.0, |_, y| [3.0 * y, 0.0]) - 36.0).abs() < 1e-3);
        assert!((feel(2.0, |x, _| [0.0, 3.0 * x]) - 2.25).abs() < 1e-3);
        assert!(feel(1.0, |x, y| [3.0 * y, -3.0 * x]) < 1e-3);
    }

    /// Water that turns as a whole, once in about four seconds.
    fn eddy() -> Flow {
        let speeds = (0..4096)
            .map(|nth| {
                let part = |cell: usize| real(cell) / 64.0 - 0.5;
                [-1.5 * part(nth / 64), 1.5 * part(nth % 64)]
            })
            .collect();
        Flow::new((64, 64), 1.0, speeds, Duration::from_millis(125)).expect("it fits")
    }

    #[test]
    fn a_speck_that_knows_the_current_is_left_alone_until_the_water_changes() {
        let eddy = eddy();
        let lost = Course {
            at: [0.7, 0.5],
            ..Course::default()
        };
        let felt = eddy
            .surprise(&lost, Span::new(0.0))
            .expect("it knows nothing yet");
        let current = eddy.current(&eddy, lost.at, &felt);
        // The change is the pull to the middle, 1.5 squared times the way.
        assert!((current.change[0] + 0.45).abs() < 0.05, "{current:?}");
        assert!(current.change[1].abs() < 0.05, "{current:?}");
        let knows = lost.turn(&current, Span::new(0.0), 0);
        assert_eq!(eddy.surprise(&knows, Span::new(0.0)), None);
        assert_eq!(
            eddy.surprise(&knows, Span::new(0.125)),
            None,
            "it steers by itself"
        );
        assert!(
            eddy.surprise(&knows, Span::new(1.5)).is_some(),
            "but not for ever"
        );
        let still = Flow::new((4, 4), 1.0, vec![[0.0; 2]; 16], Duration::from_millis(125));
        assert!(still
            .expect("it fits")
            .surprise(&knows, Span::new(0.125))
            .is_some());
    }

    #[test]
    fn a_speck_hears_of_shear_that_makes_it_flash_until_it_glows() {
        let speeds = (0..256).map(|nth| [real(nth / 16), 0.0]).collect();
        let flow = Flow::new((16, 16), 1.0, speeds, Duration::from_millis(125));
        let flow = flow.expect("it fits");
        let mut course = Course {
            at: [0.5, 0.5],
            pace: [8.0, 0.0],
            ..Course::default()
        };
        assert!(
            flow.surprise(&course, Span::new(0.0)).is_some(),
            "it is dark"
        );
        course.glow = 1.0;
        assert_eq!(flow.surprise(&course, Span::new(0.0)), None);
    }
}

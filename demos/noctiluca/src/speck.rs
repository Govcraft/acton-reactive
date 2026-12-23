//! What one speck knows, and how it drifts and glows.
//!
//! The specks are Noctiluca, the sea sparkle: single cells that drift with
//! the water and flash blue when it shears them.
//!
//! A speck that knows its speed, and how that changes, needs no word from
//! anybody to go on. It keeps to its [`Course`] until it hears of a
//! [`Current`] that takes it another way.

use crate::flow::{real, whole};
use core::ops::Range;

/// How many seconds the water takes to win a speck over to its own speed. A
/// speck is a little heavier than water, so eddies throw it out, and more of
/// them gather between the eddies than inside.
pub const LAG: f32 = 0.05;
/// How much of its glow a speck keeps over a second.
pub const AFTERGLOW: f32 = 0.3;
/// How strong the shear has to be for a speck to give half its light, in
/// changes of speed a second.
const STARTLED: f32 = 9.0;

/// The highest speed that can be told, in parts of the sea a second.
const FASTEST: f32 = 2.0;
/// The quickest change of speed that can be told, in parts a second each
/// second.
const QUICKEST: f32 = 16.0;

/// How long a speck has kept to its course.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    /// The time in seconds.
    pub lasted: f32,
    /// How much of its glow a speck has left after that.
    pub left: f32,
}

impl Span {
    /// So many seconds.
    pub fn new(lasted: f32) -> Self {
        Self {
            lasted,
            left: AFTERGLOW.powf(lasted),
        }
    }

    /// So many times as long.
    #[must_use]
    pub fn times(self, times: u16) -> Self {
        Self {
            lasted: self.lasted * f32::from(times),
            // Much cheaper than another power of a fraction.
            left: self.left.powi(times.into()),
        }
    }
}

/// What the water does to a speck from now on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Current {
    /// How fast it flows, in parts of the sea a second.
    pub speed: [f32; 2],
    /// How that changes along the way, in parts a second each second.
    pub change: [f32; 2],
    /// How brightly its shear makes the speck flash, from zero to one.
    pub flash: f32,
}

/// The way a speck takes for as long as it hears nothing new.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Course {
    /// Where it began, in parts of the sea.
    pub at: [f32; 2],
    /// How fast the speck was then, in parts of the sea a second.
    pub pace: [f32; 2],
    /// How that changes, in parts a second each second.
    pub change: [f32; 2],
    /// How brightly it glowed then, from zero to one.
    pub glow: f32,
    /// The beat in which it began, wrapping at 2^16.
    pub since: u16,
}

impl Course {
    /// Where the speck is by now.
    pub fn place(&self, span: Span) -> [f32; 2] {
        let after = span.lasted;
        let along = |axis: usize| {
            let (at, pace) = (self.at[axis], self.pace[axis]);
            let mean = self.change[axis].mul_add(after / 2.0, pace);
            mean.mul_add(after, at).rem_euclid(1.0)
        };
        [along(0), along(1)]
    }

    /// How brightly it glows by now.
    pub fn glow(&self, span: Span) -> f32 {
        self.glow * span.left
    }

    /// How fast the water has to flow now for this to be the right course
    /// still.
    pub fn water(&self, span: Span) -> [f32; 2] {
        let speed = |axis: usize| self.change[axis].mul_add(span.lasted + LAG, self.pace[axis]);
        [speed(0), speed(1)]
    }

    /// The course the speck takes when it hears of a current after it has
    /// kept to this one for so long.
    #[must_use]
    pub fn turn(&self, current: &Current, span: Span, beat: u16) -> Self {
        // It is always a little behind the water. That is the drag equation
        // of Maxey and Riley for a speck that is hardly heavier than water.
        let pace = |axis: usize| current.change[axis].mul_add(-LAG, current.speed[axis]);
        Self {
            at: self.place(span),
            pace: [pace(0), pace(1)],
            change: current.change,
            glow: self.glow(span).max(current.flash),
            since: beat,
        }
    }

    /// The course in four words: where it began, the speed, how that
    /// changes, and last the glow and the beat. Each is two numbers of 16
    /// bits, the first in the lower half.
    pub fn packed(&self) -> [u32; 4] {
        let place = |part: f32| whole(part.mul_add(65_536.0, 0.5)) & 0xffff;
        let glow = whole(self.glow.clamp(0.0, 1.0).mul_add(65_535.0, 0.5));
        [
            word(self.at.map(place)),
            word(self.pace.map(|pace| fine(pace / FASTEST))),
            word(self.change.map(|change| fine(change / QUICKEST))),
            word([glow, usize::from(self.since)]),
        ]
    }

    /// The course that these words tell.
    pub fn unpacked([at, pace, change, last]: [u32; 4]) -> Self {
        let part = |word: u32, bits: Range<u32>| {
            real(usize::try_from(word >> bits.start & 0xffff).unwrap_or(0))
        };
        let both = |word: u32| [part(word, 0..16), part(word, 16..32)];
        let speed = |most: f32| move |half: f32| (half / HALF - 1.0) * most;
        Self {
            at: both(at).map(|half| half / 65_536.0),
            pace: both(pace).map(speed(FASTEST)),
            change: both(change).map(speed(QUICKEST)),
            glow: part(last, 0..16) / 65_535.0,
            since: u16::try_from(last >> 16).unwrap_or(0),
        }
    }
}

/// How brightly a speck flashes when the water shears it, given the square of
/// the shear.
pub fn flash(strain: f32) -> f32 {
    // Weak shear leaves it dark.
    let startled = (strain / (STARTLED * STARTLED)).powi(2);
    startled / (1.0 + startled)
}

/// What stands for zero where a number can be negative.
const HALF: f32 = 32_767.0;

/// A number from minus one to one in 16 bits.
fn fine(part: f32) -> usize {
    whole((part.clamp(-1.0, 1.0) + 1.0).mul_add(HALF, 0.5))
}

/// Two numbers of 16 bits in one word.
fn word([low, high]: [usize; 2]) -> u32 {
    u32::try_from(high << 16 | low).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{flash, Course, Current, Span, AFTERGLOW, LAG, STARTLED};

    fn close(one: [f32; 2], other: [f32; 2], by: f32) -> bool {
        (one[0] - other[0]).abs() < by && (one[1] - other[1]).abs() < by
    }

    const BEGUN: Course = Course {
        at: [0.25, 0.95],
        pace: [-0.5, 0.2],
        change: [1.0, -0.4],
        glow: 0.8,
        since: 65_530,
    };

    #[test]
    fn a_speck_goes_on_by_itself_and_comes_round() {
        assert_eq!(BEGUN.place(Span::new(0.0)), BEGUN.at);
        assert!(close(BEGUN.place(Span::new(0.4)), [0.13, 0.998], 1e-5));
        assert!(close(BEGUN.place(Span::new(-1.0)), [0.25, 0.55], 1e-5));
        assert!((0.8_f32.mul_add(-AFTERGLOW, BEGUN.glow(Span::new(1.0)))).abs() < 1e-6);
    }

    #[test]
    fn a_turn_starts_where_the_speck_is() {
        let current = Current {
            speed: [0.3, 0.1],
            change: [0.0, 2.0],
            flash: 0.1,
        };
        let turned = BEGUN.turn(&current, Span::new(0.2), 3);
        assert_eq!(turned.at, BEGUN.place(Span::new(0.2)));
        assert_eq!(turned.since, 3);
        assert!(
            (turned.glow - BEGUN.glow(Span::new(0.2))).abs() < 1e-6,
            "it was brighter"
        );
        // It is slower than the water where that speeds up.
        assert!(close(turned.pace, [0.3, 2.0_f32.mul_add(-LAG, 0.1)], 1e-6));
        // Yet it knows how fast the water is.
        assert!(close(turned.water(Span::new(0.0)), [0.3, 0.1], 1e-6));
        assert!(close(turned.water(Span::new(0.1)), [0.3, 0.3], 1e-6));
    }

    #[test]
    fn an_eddy_throws_a_speck_out() {
        // Water that turns as a whole, five times its distance a second.
        let mut course = Course {
            at: [0.6, 0.5],
            ..Course::default()
        };
        for beat in 0..60 {
            let [x, y] = course.place(Span::new(0.05)).map(|part| part - 0.5);
            let current = Current {
                speed: [-5.0 * y, 5.0 * x],
                change: [-25.0 * x, -25.0 * y],
                flash: 0.0,
            };
            course = course.turn(&current, Span::new(0.05), beat);
        }
        let out = (course.at[0] - 0.5).hypot(course.at[1] - 0.5);
        assert!(out > 0.2, "it is {out} away");
    }

    #[test]
    fn a_span_of_some_beats_is_as_long_as_they_are() {
        let (three, whole) = (Span::new(0.125).times(3), Span::new(0.375));
        assert!((three.lasted - whole.lasted).abs() < 1e-6);
        assert!((three.left - whole.left).abs() < 1e-6);
        assert_eq!(Span::new(0.125).times(0), Span::new(0.0));
    }

    #[test]
    fn weak_shear_leaves_a_speck_dark() {
        assert!(flash((STARTLED / 4.0).powi(2)) < 0.01);
        assert!((flash(STARTLED * STARTLED) - 0.5).abs() < 1e-6);
        assert!(flash((STARTLED * 3.0).powi(2)) > 0.98);
    }

    #[test]
    fn a_packed_course_says_the_same() {
        let told = Course::unpacked(BEGUN.packed());
        assert!(close(told.at, BEGUN.at, 1e-5));
        assert!(close(told.pace, BEGUN.pace, 1e-4));
        assert!(close(told.change, BEGUN.change, 1e-3));
        assert!((told.glow - BEGUN.glow).abs() < 1e-4);
        assert_eq!(told.since, BEGUN.since);
        assert_eq!(told.packed(), BEGUN.packed());
    }

    #[test]
    fn what_is_too_fast_to_tell_is_told_as_fast_as_can_be() {
        let wild = Course {
            at: [0.999_999, 0.0],
            pace: [9.0, -9.0],
            change: [0.0, 99.0],
            ..Course::default()
        };
        let told = Course::unpacked(wild.packed());
        assert!(
            close(told.at, [0.0, 0.0], 1e-6),
            "the far edge is the near one"
        );
        assert!(close(told.pace, [2.0, -2.0], 1e-4));
        assert!(close(told.change, [0.0, 16.0], 1e-3));
    }
}

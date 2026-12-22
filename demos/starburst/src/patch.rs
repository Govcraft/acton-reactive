//! How one sky is divided between several hosts, each of which looks after
//! a patch of it.

use crate::dice::Dice;
use crate::space::{Extent, Point};
use crate::stellar::steps;

/// How far beyond the edge of its patch a star may go before it is handed
/// over, so that one that wanders along the edge is not handed to and fro.
const LEEWAY: f64 = 0.01;

/// How many clusters each host can number.
const NUMBERS: u32 = 1 << 16;

/// Which part of the sky a host looks after: patch `nth`, counted by rows,
/// of so many `across` and `down`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Patch {
    pub nth: u32,
    pub across: u32,
    pub down: u32,
}

/// The whole sky.
impl Default for Patch {
    fn default() -> Self {
        Self {
            nth: 0,
            across: 1,
            down: 1,
        }
    }
}

impl Patch {
    /// The numbers of the others.
    pub fn others(self) -> impl Iterator<Item = u32> {
        (0..self.across * self.down).filter(move |nth| *nth != self.nth)
    }

    /// Which patch this place is in.
    pub fn of(self, at: Point, sky: Extent) -> u32 {
        let step = |at: f64, side: f64, parts: u32| {
            let share = (at / side.max(1e-9)).clamp(0.0, 1.0);
            steps(share.mul_add(f64::from(parts), -0.5), 16).min(parts.saturating_sub(1))
        };
        step(at.1, sky.tall, self.down) * self.across + step(at.0, sky.wide, self.across)
    }

    /// Two opposite corners of a patch.
    pub fn corners(self, nth: u32, sky: Extent) -> (Point, Point) {
        let side = (
            sky.wide / f64::from(self.across.max(1)),
            sky.tall / f64::from(self.down.max(1)),
        );
        let (col, row) = (nth % self.across.max(1), nth / self.across.max(1));
        let corner = |col: u32, row: u32| (f64::from(col) * side.0, f64::from(row) * side.1);
        (corner(col, row), corner(col + 1, row + 1))
    }

    /// Which patch a star at this place is to be handed to, if it has left
    /// this one.
    pub fn strays(self, at: Point, sky: Extent) -> Option<u32> {
        let (low, high) = self.corners(self.nth, sky);
        let inside = |at: f64, low: f64, high: f64| (low - LEEWAY..=high + LEEWAY).contains(&at);
        if inside(at.0, low.0, high.0) && inside(at.1, low.1, high.1) {
            return None;
        }
        Some(self.of(at, sky)).filter(|nth| *nth != self.nth)
    }

    /// Anywhere in it.
    pub fn anywhere(self, sky: Extent, dice: &mut Dice) -> Point {
        let (low, high) = self.corners(self.nth, sky);
        let between = |low: f64, high: f64, roll: f64| (high - low).mul_add(roll, low);
        (
            between(low.0, high.0, dice.roll()),
            between(low.1, high.1, dice.roll()),
        )
    }

    /// The number of the first cluster that is founded here. No other host
    /// ever gives out the same ones.
    pub const fn first(self) -> u32 {
        self.nth * NUMBERS
    }

    /// Which patch a cluster of this number was founded in.
    pub const fn home(cluster: u32) -> u32 {
        cluster / NUMBERS
    }
}

/// How far a place is from the closest point between two corners.
pub fn off((low, high): (Point, Point), at: Point) -> f64 {
    let beyond = |at: f64, low: f64, high: f64| (low - at).max(at - high).max(0.0);
    beyond(at.0, low.0, high.0).hypot(beyond(at.1, low.1, high.1))
}

#[cfg(test)]
mod tests {
    use super::{off, Dice, Extent, Patch, LEEWAY};

    const SKY: Extent = Extent {
        wide: 4.0,
        tall: 2.0,
    };

    #[test]
    fn every_place_is_in_one_patch() {
        let patch = Patch {
            nth: 5,
            across: 4,
            down: 2,
        };
        assert_eq!(patch.of((0.1, 0.1), SKY), 0);
        assert_eq!(patch.of((3.9, 0.1), SKY), 3);
        assert_eq!(patch.of((1.5, 1.5), SKY), 5);
        // So are the edges of the sky and what is beyond them.
        assert_eq!(patch.of((4.0, 2.0), SKY), 7);
        assert_eq!(patch.of((9.0, -1.0), SKY), 3);
        assert_eq!(patch.corners(5, SKY), ((1.0, 1.0), (2.0, 2.0)));
        assert_eq!(patch.others().collect::<Vec<u32>>(), [0, 1, 2, 3, 4, 6, 7]);
        let mut dice = Dice::new(1);
        assert!((0..100).all(|_| patch.of(patch.anywhere(SKY, &mut dice), SKY) == 5));
        // One host has it all.
        assert_eq!(Patch::default().of((3.0, 1.0), SKY), 0);
        assert_eq!(Patch::default().strays((9.0, 9.0), SKY), None);
    }

    #[test]
    fn a_star_on_the_edge_is_not_handed_to_and_fro() {
        let patch = |nth: u32| Patch {
            nth,
            across: 4,
            down: 2,
        };
        let near = (1.0 + LEEWAY / 2.0, 0.5);
        assert_eq!(patch(0).strays(near, SKY), None);
        assert_eq!(patch(1).strays(near, SKY), None);
        assert_eq!(patch(0).strays((1.02, 0.5), SKY), Some(1));
        assert_eq!(patch(0).strays((1.02, 1.5), SKY), Some(5));
    }

    #[test]
    fn a_cluster_keeps_the_number_of_where_it_was_founded() {
        let patch = Patch {
            nth: 7,
            across: 4,
            down: 2,
        };
        assert_eq!(Patch::home(patch.first()), 7);
        assert_eq!(Patch::home(patch.first() + 65_535), 7);
        assert!(patch.first() + 65_535 < 1 << 24);
    }

    #[test]
    fn a_place_between_the_corners_is_no_way_off() {
        let corners = ((1.0, 1.0), (2.0, 2.0));
        assert!(off(corners, (1.5, 1.2)) <= 0.0);
        assert!((off(corners, (5.0, 6.0)) - 5.0).abs() < 1e-12);
    }
}

//! How one sky is divided between several hosts, each of which looks after
//! a patch of it.

use crate::dice::Dice;
use crate::space::{Extent, Point};

/// How far beyond the edge of its patch a star may go before it is handed
/// over, so that one that wanders along the edge is not handed to and fro.
const LEEWAY: f64 = 0.01;

/// How many clusters each host can number.
const NUMBERS: u32 = 1 << 16;

/// The most patches a sky can have next to each other, either way.
const SIDE: usize = 4;

/// How narrow a patch may become, as a share of the sky.
const NARROW: f64 = 0.03;

/// How far a border moves each time, as a share of the patch it moves into,
/// if all the work is on that side of it.
const GIVE: f64 = 0.12;

/// Where one patch ends and the next begins, as shares of the sky.
///
/// The sky is cut into columns, and each of those into rows of its own. So
/// every border can move towards where the most stars are, and no host ends
/// up with nearly all of them as they fall together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Borders {
    // The borders between the columns, and those between the rows of each.
    columns: [f64; SIDE - 1],
    rows: [[f64; SIDE - 1]; SIDE],
}

impl Borders {
    /// So many patches of the same size next to each other.
    fn even(across: usize, down: usize) -> Self {
        let cut = |parts: usize| {
            let mut borders = [1.0; SIDE - 1];
            let count = f64::from(u8::try_from(parts.max(1)).unwrap_or(u8::MAX));
            let mut at = 0.0;
            for border in borders.iter_mut().take(parts.saturating_sub(1)) {
                at += 1.0 / count;
                *border = at;
            }
            borders
        };
        Self {
            columns: cut(across),
            rows: [cut(down); SIDE],
        }
    }

    /// As plain numbers, for the other hosts.
    pub fn written(&self) -> Vec<f64> {
        let rows = self.rows.iter().flatten();
        self.columns.iter().chain(rows).copied().collect()
    }

    /// What [`Borders::written`] wrote.
    pub fn read(words: &[f64]) -> Option<Self> {
        let (parts, rest) = words.as_chunks::<{ SIDE - 1 }>();
        let (columns, rows) = parts.split_first()?;
        let sound = rest.is_empty() && words.iter().all(|at| (0.0..=1.0).contains(at));
        sound.then_some(Self {
            columns: *columns,
            rows: rows.try_into().ok()?,
        })
    }

    /// Where they move to when the hosts have this much work, patch by
    /// patch, of so many `across`: each a little into the side that has more.
    #[must_use]
    pub fn eased(mut self, work: &[f64], across: usize) -> Self {
        let across = across.clamp(1, SIDE);
        let column = |nth: usize| work.iter().skip(nth).step_by(across).copied();
        let columns: Vec<f64> = (0..across).map(|nth| column(nth).sum()).collect();
        ease(&mut self.columns, &columns);
        for (nth, rows) in self.rows.iter_mut().enumerate().take(across) {
            ease(rows, &column(nth).collect::<Vec<f64>>());
        }
        self
    }
}

/// Moves each border between two neighbours towards the one with more work.
fn ease(borders: &mut [f64], work: &[f64]) {
    let before = borders.to_vec();
    let at = |nth: usize| before.get(nth).copied().unwrap_or(1.0);
    let mut low = 0.0;
    for (nth, pair) in work.windows(2).enumerate() {
        let &[left, right] = pair else { continue };
        let more = (right - left) / (left + right).max(1e-9);
        let (here, high) = (at(nth), at(nth + 1));
        let room = if more > 0.0 { high - here } else { here - low };
        low = here;
        if let Some(border) = borders.get_mut(nth) {
            *border = (GIVE * more).mul_add(room, here);
        }
    }
    // None of them comes too close to the one before or to the end.
    let count = work.len().saturating_sub(1).min(borders.len());
    let mut least = NARROW;
    for border in borders.iter_mut().take(count) {
        *border = border.max(least);
        least = *border + NARROW;
    }
    let mut most = 1.0 - NARROW;
    for border in borders.iter_mut().take(count).rev() {
        *border = border.min(most);
        most = *border - NARROW;
    }
}

/// Which part of the sky a host looks after: patch `nth`, counted by rows,
/// of so many `across` and `down`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub nth: u32,
    pub across: u32,
    pub down: u32,
    pub borders: Borders,
}

/// The whole sky.
impl Default for Patch {
    fn default() -> Self {
        Self::new(0, 1, 1)
    }
}

/// A small number as an index.
fn index(number: u32) -> usize {
    usize::try_from(number).unwrap_or(usize::MAX)
}

impl Patch {
    /// One of so many patches of the same size.
    pub fn new(nth: u32, across: u32, down: u32) -> Self {
        let most = u32::try_from(SIDE).unwrap_or(1);
        let (across, down) = (across.clamp(1, most), down.clamp(1, most));
        Self {
            nth,
            across,
            down,
            borders: Borders::even(index(across), index(down)),
        }
    }

    /// The rows of this column.
    fn rows(&self, column: u32) -> &[f64] {
        let rows = self.borders.rows.get(index(column));
        rows.map_or(&[], |rows| rows.as_slice())
    }

    /// The numbers of the others.
    pub fn others(self) -> impl Iterator<Item = u32> {
        (0..self.across * self.down).filter(move |nth| *nth != self.nth)
    }

    /// Which patch this place is in.
    pub fn of(self, at: Point, sky: Extent) -> u32 {
        let step = |at: f64, side: f64, borders: &[f64], parts: u32| {
            let share = at / side.max(1e-9);
            let past = (1..parts)
                .zip(borders)
                .filter(|(_, border)| share >= **border);
            past.map(|(nth, _)| nth).next_back().unwrap_or(0)
        };
        let column = step(at.0, sky.wide, &self.borders.columns, self.across);
        step(at.1, sky.tall, self.rows(column), self.down) * self.across + column
    }

    /// Two opposite corners of a patch.
    pub fn corners(self, nth: u32, sky: Extent) -> (Point, Point) {
        let (column, row) = (nth % self.across.max(1), nth / self.across.max(1));
        let sides = |borders: &[f64], nth: u32| {
            let border = |nth: usize| borders.get(nth).copied();
            let low = index(nth).checked_sub(1).and_then(border);
            (low.unwrap_or(0.0), border(index(nth)).unwrap_or(1.0))
        };
        let (left, right) = sides(&self.borders.columns, column);
        let (top, bottom) = sides(self.rows(column), row);
        (
            (left * sky.wide, top * sky.tall),
            (right * sky.wide, bottom * sky.tall),
        )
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
    use super::{off, Borders, Dice, Extent, Patch, LEEWAY, NARROW};

    const SKY: Extent = Extent {
        wide: 4.0,
        tall: 2.0,
    };

    #[test]
    fn every_place_is_in_one_patch() {
        let patch = Patch::new(5, 4, 2);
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
        let patch = |nth: u32| Patch::new(nth, 4, 2);
        let near = (1.0 + LEEWAY / 2.0, 0.5);
        assert_eq!(patch(0).strays(near, SKY), None);
        assert_eq!(patch(1).strays(near, SKY), None);
        assert_eq!(patch(0).strays((1.02, 0.5), SKY), Some(1));
        assert_eq!(patch(0).strays((1.02, 1.5), SKY), Some(5));
    }

    #[test]
    fn a_cluster_keeps_the_number_of_where_it_was_founded() {
        let patch = Patch::new(7, 4, 2);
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

    #[test]
    fn borders_move_until_every_host_has_the_same_work() {
        // Nearly all the stars are in one corner of the sky.
        let mut dice = Dice::new(3);
        let mut roll = || dice.roll().powi(3);
        let stars: Vec<(f64, f64)> = (0..4000)
            .map(|_| (roll() * SKY.wide, roll() * SKY.tall))
            .collect();
        let mut patch = Patch::new(0, 4, 3);
        let work = |patch: &Patch| {
            let mut work = vec![0.0; 12];
            for star in &stars {
                work[usize::try_from(patch.of(*star, SKY)).unwrap()] += 1.0;
            }
            work
        };
        let most = |work: Vec<f64>| work.into_iter().fold(0.0, f64::max);
        assert!(most(work(&patch)) > 1200.0);
        for _ in 0..200 {
            patch.borders = patch.borders.eased(&work(&patch), 4);
            // Every place still belongs to the patch whose corners it is in.
            for star in stars.iter().take(20) {
                let corners = patch.corners(patch.of(*star, SKY), SKY);
                assert!(off(corners, *star) <= 0.0);
            }
        }
        // Even would be 333, but a patch does not get narrower than that.
        assert!(most(work(&patch)) < 450.0, "{:?}", work(&patch));
    }

    #[test]
    fn no_patch_is_squeezed_out() {
        let mut patch = Patch::new(0, 4, 3);
        let mut work = vec![0.0; 12];
        work[5] = 1.0;
        for _ in 0..500 {
            patch.borders = patch.borders.eased(&work, 4);
        }
        let sky = Extent {
            wide: 1.0,
            tall: 1.0,
        };
        for nth in 0..12 {
            let (low, high) = patch.corners(nth, sky);
            let least = 0.99 * NARROW;
            assert!(high.0 - low.0 > least && high.1 - low.1 > least, "{nth}");
        }
    }

    #[test]
    fn borders_arrive_as_they_were_sent() {
        let borders = Patch::new(0, 3, 2).borders.eased(&[1.0; 6], 3);
        assert_eq!(Borders::read(&borders.written()), Some(borders));
        assert_eq!(Borders::read(&[0.5; 4]), None);
        assert_eq!(Borders::read(&[f64::NAN; 15]), None);
    }
}

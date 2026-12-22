//! Where things are, and how they pull on each other. Plain arithmetic on
//! points, so it is tested without a clock or an actor.
//!
//! The sky is one unit high and as wide as its screen makes it. Lengths
//! are in that unit and speeds in units a second.

use crate::dice::Dice;
use crate::stellar::steps;
use std::collections::BTreeMap;
use std::time::Duration;

/// How a cluster looks after its stars. Each matches an Acton supervision
/// strategy of the same name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Care {
    /// A star that ends is replaced. Its siblings burn on.
    #[default]
    OneForOne,
    /// When one star ends, the whole cluster collapses and forms again.
    OneForAll,
    /// A star that ends takes every star that joined after it along.
    RestForOne,
}

/// A place in the sky, or a speed or a pull across it.
pub type Point = (f64, f64);

/// The distance between two neighbouring stars of a cluster.
pub const GRAIN: f64 = 0.006;

/// How many free stars it takes to found a cluster.
pub const QUORUM: usize = 8;

/// How close to one of them the others have to be.
pub const HUDDLE: f64 = 3.0 * GRAIN;

/// How much room a new cluster leaves around the reach of another.
pub const CLEARANCE: f64 = 0.08;

/// A cluster takes in a free star inside its reach only once the star is
/// slower than this. A faster one swings through.
pub const CATCH: f64 = 0.05;

/// The speed a supernova gives a star right next to it.
pub const KICK: f64 = 0.16;

/// The longest a body falls before what pulls on it is looked at again.
const STEP: f64 = 0.08;

/// How far a free star drifts between two reports of where it is.
const STRIDE: f64 = 0.02;

/// How far the pull of one free star on another reaches.
pub const NEARBY: f64 = 0.09;

/// How far the supernova of a free star reaches.
pub const BLAST: f64 = 0.05;

/// The fastest anything drifts.
const SWIFTEST: f64 = 0.2;

/// How many of the stars that joined a cluster before it a newcomer
/// exchanges light with.
const ELDERS: usize = 3;

/// The golden angle, which spreads the places of a cluster evenly.
const GOLDEN: f64 = 2.399_963_229_728_653;

/// The distance between two places.
pub fn span(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Scatters `count` points evenly over a sky `wide` units wide: one to a
/// square of a grid, anywhere in its square.
pub fn scatter(count: u32, wide: f64, dice: &mut Dice) -> Vec<Point> {
    let wide = wide.max(0.01);
    // The side of a square that fits `count` squares into the sky.
    let side = (wide / f64::from(count.max(1))).sqrt();
    let across = steps(wide / side + 0.5, 16).max(1);
    let down = count.div_ceil(across);
    let (step_x, step_y) = (wide / f64::from(across), 1.0 / f64::from(down.max(1)));
    (0..count)
        .map(|index| {
            let (col, row) = (index % across, index / across);
            (
                (f64::from(col) + dice.roll()) * step_x,
                (f64::from(row) + dice.roll()) * step_y,
            )
        })
        .collect()
}

/// Where the star that joined a cluster as its `order`-th sits, measured
/// from the middle of the cluster. Later stars sit further out.
pub fn slot(order: u32) -> Point {
    let order = f64::from(order);
    let (radius, angle) = (GRAIN * (order + 0.35).sqrt(), order * GOLDEN);
    (radius * angle.cos(), radius * angle.sin())
}

/// The stars that joined before the `order`-th and sit nearest to it.
/// It exchanges light with them, and they with it.
pub fn elders(order: u32) -> Vec<u32> {
    let here = slot(order);
    let mut found: Vec<(f64, u32)> = (0..order)
        .map(|other| (span(here, slot(other)), other))
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    found.truncate(ELDERS);
    found.into_iter().map(|(_, other)| other).collect()
}

/// In a cluster of `members` stars, the stars that exchange light with
/// the `order`-th to join: the ones it met when it joined, and the ones
/// that met it when they did.
pub fn linked(order: u32, members: u32) -> Vec<u32> {
    let later = (order.saturating_add(1)..members).filter(|other| elders(*other).contains(&order));
    let mut found = elders(order);
    found.extend(later);
    found.sort_unstable();
    found
}

/// How far from its middle a cluster of this many stars takes in a free
/// star that comes by.
pub fn reach_of(members: u32) -> f64 {
    GRAIN * (f64::from(members).sqrt() + 2.0)
}

/// The share of a supernova's force that is left this far from it: all
/// of it right there, none at the edge of its [`BLAST`].
pub fn force(far: f64) -> f64 {
    (1.0 - far.max(0.0) / BLAST).clamp(0.0, 1.0)
}

/// The pull on a body at `from` of a mass at `to`: towards it, falling
/// with the square of the distance, and softened by `soft` so that two
/// bodies on top of each other do not pull without bound.
pub fn pull(from: Point, to: Point, mass: f64, soft: f64) -> Point {
    let (x, y) = (to.0 - from.0, to.1 - from.1);
    let square = soft.mul_add(soft, x.mul_add(x, y * y)).max(1e-12);
    let strength = mass.max(0.0) / (square * square.sqrt());
    (x * strength, y * strength)
}

/// The speed a supernova at `from` gives a body at `to`: straight away
/// from it, by the share of its force that reaches that far.
pub fn shove(from: Point, to: Point, strength: f64) -> Point {
    let (x, y) = (to.0 - from.0, to.1 - from.1);
    let far = x.hypot(y);
    if far <= 0.0 {
        return (0.0, 0.0);
    }
    let speed = KICK * strength.clamp(0.0, 1.0);
    (x / far * speed, y / far * speed)
}

/// A mass that a body falls towards: a cluster, with how far out its
/// pull stops growing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Well {
    /// Where it is and how heavy.
    pub body: Body,
    /// The softening of its pull.
    pub soft: f64,
}

impl Well {
    fn pull_on(self, at: Point) -> Point {
        pull(at, self.body.at, self.body.mass, self.soft)
    }
}

/// Splits what pulls on a place into the `keep` wells that pull hardest
/// there and the pull of all the others together. A body follows the
/// first as it moves and takes the second as steady.
pub fn strongest(at: Point, wells: &[Well], keep: usize) -> (Vec<Well>, Point) {
    let mut ranked: Vec<(f64, Well)> = wells
        .iter()
        .map(|well| {
            let (x, y) = well.pull_on(at);
            (x.hypot(y), *well)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let rest = ranked
        .iter()
        .skip(keep)
        .fold((0.0, 0.0), |(x, y), (_, well)| {
            let part = well.pull_on(at);
            (x + part.0, y + part.1)
        });
    let kept = ranked
        .into_iter()
        .take(keep)
        .map(|(_, well)| well)
        .collect();
    (kept, rest)
}

/// Where a body is and how fast it drifts after `seconds` of falling.
///
/// It falls towards the wells, under a steady pull besides, and
/// `gravity` scales all of it. The fall is taken in short steps, so a
/// body can swing around a well instead of being thrown past it.
pub fn fall(
    start: (Point, Point),
    steady: Point,
    wells: &[Well],
    gravity: f64,
    seconds: f64,
    wide: f64,
) -> (Point, Point) {
    let seconds = seconds.clamp(0.0, 2.0);
    let count = steps(seconds / STEP + 0.5, 8).max(1);
    let step = seconds / f64::from(count);
    (0..count).fold(start, |(at, speed), _| {
        let (x, y) = wells.iter().fold(steady, |(x, y), well| {
            let part = well.pull_on(at);
            (x + part.0, y + part.1)
        });
        drift(at, speed, (x * gravity, y * gravity), step, wide)
    })
}

/// How long a free star waits before it says again where it is: its
/// usual beat, or less when it is fast enough to get far in that time.
pub fn stride(usual: Duration, speed: Point) -> Duration {
    let pace = speed.0.hypot(speed.1);
    if pace <= 0.0 {
        return usual;
    }
    let longest = usual.as_secs_f64().max(0.2);
    Duration::from_secs_f64((STRIDE / pace).clamp(0.2, longest))
}

/// Where a body is and how fast it drifts after `seconds` under a pull.
/// It slows down as if space were slightly thick, never exceeds the
/// swiftest drift, and turns back at the edges of a sky `wide` wide.
pub fn drift(at: Point, speed: Point, pull: Point, seconds: f64, wide: f64) -> (Point, Point) {
    let seconds = seconds.clamp(0.0, 2.0);
    let slowed = (-seconds / 5.0).exp();
    let (mut vx, mut vy) = (
        pull.0.mul_add(seconds, speed.0) * slowed,
        pull.1.mul_add(seconds, speed.1) * slowed,
    );
    let pace = vx.hypot(vy);
    if pace > SWIFTEST {
        (vx, vy) = (vx * SWIFTEST / pace, vy * SWIFTEST / pace);
    }
    let (mut x, mut y) = (vx.mul_add(seconds, at.0), vy.mul_add(seconds, at.1));
    if x < 0.0 || x > wide {
        (x, vx) = (x.clamp(0.0, wide), -vx / 2.0);
    }
    if !(0.0..=1.0).contains(&y) {
        (y, vy) = (y.clamp(0.0, 1.0), -vy / 2.0);
    }
    ((x, y), (vx, vy))
}

/// A body that pulls: a place and a mass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Body {
    /// Where it is.
    pub at: Point,
    /// How heavy it is.
    pub mass: f64,
}

/// The free stars, by where each last said it was. Finding the ones near
/// a place does not mean looking at all of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Swarm {
    bodies: BTreeMap<u32, Body>,
    squares: BTreeMap<(u32, u32), Vec<u32>>,
}

fn square(at: Point) -> (u32, u32) {
    // The largest whole number that is not above a positive float.
    let whole = |length: f64| steps(length / NEARBY - 0.5, 16);
    (whole(at.0.max(0.0)), whole(at.1.max(0.0)))
}

impl Swarm {
    /// The number of stars.
    pub fn len(&self) -> usize {
        self.bodies.len()
    }

    /// Whether there is no star.
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// Where this star last said it was.
    pub fn body(&self, star: u32) -> Option<Body> {
        self.bodies.get(&star).copied()
    }

    /// Notes where a star is now.
    pub fn place(&mut self, star: u32, body: Body) {
        self.remove(star);
        self.bodies.insert(star, body);
        self.squares.entry(square(body.at)).or_default().push(star);
    }

    /// Forgets a star.
    pub fn remove(&mut self, star: u32) {
        let Some(body) = self.bodies.remove(&star) else {
            return;
        };
        let key = square(body.at);
        if let Some(inside) = self.squares.get_mut(&key) {
            inside.retain(|other| *other != star);
            if inside.is_empty() {
                self.squares.remove(&key);
            }
        }
    }

    /// The stars within `radius` of a place, nearest first. `radius` is
    /// at most [`NEARBY`].
    pub fn near(&self, at: Point, radius: f64) -> Vec<(u32, Body)> {
        let (col, row) = square(at);
        let mut found: Vec<(f64, u32, Body)> = Vec::new();
        for col in col.saturating_sub(1)..=col.saturating_add(1) {
            for row in row.saturating_sub(1)..=row.saturating_add(1) {
                for star in self.squares.get(&(col, row)).into_iter().flatten() {
                    let body = self.bodies.get(star).copied().unwrap_or_default();
                    let far = span(at, body.at);
                    if far <= radius {
                        found.push((far, *star, body));
                    }
                }
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        found
            .into_iter()
            .map(|(_, star, body)| (star, body))
            .collect()
    }
}

/// The middle of some bodies, by mass, and their mass together.
pub fn middle(bodies: &[Body]) -> Body {
    let mass: f64 = bodies.iter().map(|body| body.mass.max(0.0)).sum();
    let count = f64::from(u32::try_from(bodies.len().max(1)).unwrap_or(u32::MAX));
    // Bodies without mass still have a middle.
    let weigh = |body: &Body| {
        if mass > 0.0 {
            body.mass.max(0.0) / mass
        } else {
            1.0 / count
        }
    };
    let at = bodies.iter().fold((0.0, 0.0), |(x, y), body| {
        let share = weigh(body);
        (body.at.0.mul_add(share, x), body.at.1.mul_add(share, y))
    });
    Body { at, mass }
}

#[cfg(test)]
mod tests {
    use super::{
        drift, elders, fall, force, linked, middle, pull, reach_of, scatter, shove, slot, span,
        stride, strongest, Body, Dice, Duration, Swarm, Well, BLAST, GRAIN, KICK, NEARBY,
    };

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 1e-9
    }

    #[test]
    fn scattered_points_cover_the_sky_evenly() {
        let mut dice = Dice::new(5);
        let points = scatter(2400, 1.6, &mut dice);
        assert_eq!(points.len(), 2400);
        assert!(points
            .iter()
            .all(|(x, y)| (0.0..=1.6).contains(x) && (0.0..=1.0).contains(y)));
        // Each quarter of the sky holds close to a quarter of the points.
        for (left, top) in [(0.0, 0.0), (0.8, 0.0), (0.0, 0.5), (0.8, 0.5)] {
            let inside = points
                .iter()
                .filter(|(x, y)| (left..left + 0.8).contains(x) && (top..top + 0.5).contains(y))
                .count();
            assert!((560..=640).contains(&inside), "{inside} in one quarter");
        }
        assert_eq!(scatter(0, 1.0, &mut dice), []);
        assert_eq!(scatter(1, 1.0, &mut dice).len(), 1);
    }

    #[test]
    fn the_places_of_a_cluster_spiral_outwards_a_grain_apart() {
        assert!(span(slot(0), (0.0, 0.0)) < GRAIN);
        let radii: Vec<f64> = (0..200)
            .map(|order| span(slot(order), (0.0, 0.0)))
            .collect();
        assert!(radii.windows(2).all(|pair| pair[0] < pair[1]));
        // No two places are much closer than a grain.
        for order in 0..200 {
            for other in 0..order {
                assert!(
                    span(slot(order), slot(other)) > 0.7 * GRAIN,
                    "{order} and {other}"
                );
            }
        }
        assert!(close(reach_of(49), 9.0 * GRAIN));
        assert!(reach_of(100) > span(slot(99), (0.0, 0.0)));
    }

    #[test]
    fn a_newcomer_meets_the_nearest_of_those_before_it() {
        assert_eq!(elders(0), [0_u32; 0]);
        assert_eq!(elders(1), [0]);
        assert_eq!(elders(2).len(), 2);
        for order in 3..120 {
            let met = elders(order);
            assert_eq!(met.len(), 3);
            assert!(met.iter().all(|other| *other < order));
            // Nobody it did not meet is nearer than the furthest it met.
            let furthest = span(slot(order), slot(met[2]));
            assert!((0..order)
                .filter(|other| !met.contains(other))
                .all(|other| span(slot(order), slot(other)) >= furthest));
            // Once the cluster has a few stars, those are close by.
            assert!(
                order < 8 || furthest < 3.5 * GRAIN,
                "order {order} reaches {furthest}"
            );
        }
    }

    #[test]
    fn light_goes_both_ways_between_two_stars_of_a_cluster() {
        assert_eq!(linked(0, 1), [0_u32; 0]);
        assert_eq!(linked(0, 2), [1]);
        for order in 0..40 {
            let met = linked(order, 40);
            assert!(met.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(!met.contains(&order));
            assert!(elders(order).iter().all(|elder| met.contains(elder)));
            // Whoever it exchanges light with exchanges light with it.
            assert!(met.iter().all(|other| linked(*other, 40).contains(&order)));
            // A star that has not joined yet is not met.
            assert!(linked(order, order + 1).iter().all(|other| *other < order));
        }
    }

    #[test]
    fn a_pull_points_at_the_mass_and_falls_with_the_square_of_the_distance() {
        let near = pull((0.0, 0.0), (0.1, 0.0), 2.0, 0.0);
        assert!(close(near.0, 200.0) && close(near.1, 0.0));
        let far = pull((0.0, 0.0), (0.2, 0.0), 2.0, 0.0);
        assert!(close(far.0, 50.0));
        let up = pull((0.3, 0.5), (0.3, 0.4), 1.0, 0.0);
        assert!(close(up.0, 0.0) && close(up.1, -100.0));
        // Softened, a mass right here pulls nowhere and never without bound.
        let here = pull((0.3, 0.5), (0.3, 0.5), 9.0, 0.01);
        assert!(close(here.0, 0.0) && close(here.1, 0.0));
        assert!(pull((0.0, 0.0), (1e-6, 0.0), 1.0, 0.01).0 < 1.1);
        assert!(close(pull((0.0, 0.0), (0.1, 0.0), -3.0, 0.0).0, 0.0));
    }

    #[test]
    fn a_supernova_is_felt_less_the_further_away() {
        assert!(close(force(0.0), 1.0) && close(force(BLAST / 2.0), 0.5));
        assert!(close(force(BLAST), 0.0) && close(force(1.0), 0.0) && close(force(-1.0), 1.0));
    }

    #[test]
    fn a_supernova_shoves_a_body_straight_away_from_it() {
        let east = shove((0.5, 0.5), (0.6, 0.5), 1.0);
        assert!(close(east.0, KICK) && close(east.1, 0.0));
        let north = shove((0.5, 0.5), (0.5, 0.2), 0.5);
        assert!(close(north.0, 0.0) && close(north.1, -KICK / 2.0));
        let slant = shove((0.0, 0.0), (3.0, 4.0), 9.0);
        assert!(close(slant.0, 0.6 * KICK) && close(slant.1, 0.8 * KICK));
        // Nothing tells a body right on top of it which way to go.
        assert_eq!(shove((0.5, 0.5), (0.5, 0.5), 1.0), (0.0, 0.0));
        assert_eq!(shove((0.5, 0.5), (0.6, 0.5), 0.0), (0.0, 0.0));
    }

    fn well(x: f64, y: f64, mass: f64) -> Well {
        Well {
            body: Body { at: (x, y), mass },
            soft: 0.01,
        }
    }

    #[test]
    fn the_wells_that_pull_hardest_are_told_apart_from_the_rest() {
        let wells = [
            well(0.9, 0.5, 5.0),
            well(0.52, 0.5, 1.0),
            well(0.1, 0.5, 40.0),
        ];
        let (kept, rest) = strongest((0.5, 0.5), &wells, 2);
        // The light one next door and the heavy one far off pull hardest.
        assert_eq!(kept, [wells[1], wells[2]]);
        let third = pull((0.5, 0.5), (0.9, 0.5), 5.0, 0.01);
        assert!(close(rest.0, third.0) && close(rest.1, third.1));
        let (all, nothing) = strongest((0.5, 0.5), &wells, 9);
        assert_eq!((all.len(), nothing), (3, (0.0, 0.0)));
        let (none, everything) = strongest((0.5, 0.5), &wells, 0);
        assert!(none.is_empty() && everything.0 > 0.0);
        assert_eq!(strongest((0.5, 0.5), &[], 3), (Vec::new(), (0.0, 0.0)));
    }

    #[test]
    fn a_body_falls_into_a_well_and_swings_through_it() {
        let wells = [well(0.8, 0.5, 20.0)];
        let gravity = 2.0e-5;
        // Taken in one long step, the pull where it started would throw it
        // far past the well. Taken in short ones it turns around.
        let mut state = ((0.74, 0.5), (0.0, 0.0));
        let mut furthest: f64 = 0.0;
        for _ in 0..40 {
            state = fall(state, (0.0, 0.0), &wells, gravity, 0.25, 1.6);
            furthest = furthest.max(state.0 .0);
            assert!(close(state.0 .1, 0.5));
        }
        // It went through the well and came out the other side, but never
        // further out than it started, because space slows it.
        assert!(furthest > 0.81 && furthest < 0.86, "furthest {furthest}");
        assert!((state.0 .0 - 0.8).abs() < 0.05);
        // A steady pull alone moves it like a plain drift does.
        let plain = drift((0.2, 0.2), (0.0, 0.0), (0.001, 0.0), 0.05, 1.6);
        let fallen = fall(
            ((0.2, 0.2), (0.0, 0.0)),
            (50.0, 0.0),
            &[],
            gravity,
            0.05,
            1.6,
        );
        assert!(close(plain.0 .0, fallen.0 .0) && close(plain.1 .0, fallen.1 .0));
        // No time, no change.
        assert_eq!(fall(state, (9.0, 9.0), &wells, gravity, 0.0, 1.6), state);
    }

    #[test]
    fn a_fast_star_says_where_it_is_more_often() {
        let usual = Duration::from_millis(900);
        assert_eq!(stride(usual, (0.0, 0.0)), usual);
        assert_eq!(stride(usual, (0.01, 0.0)), usual);
        assert_eq!(stride(usual, (0.0, -0.05)), Duration::from_millis(400));
        assert_eq!(stride(usual, (0.2, 0.0)), Duration::from_millis(200));
        // A star whose usual beat is quick keeps it.
        assert_eq!(
            stride(Duration::from_millis(100), (0.2, 0.0)),
            Duration::from_millis(200)
        );
    }

    #[test]
    fn a_body_drifts_slows_and_turns_back_at_the_edges() {
        // Nothing pulls: it coasts a little less far than its speed says.
        let (at, speed) = drift((0.5, 0.5), (0.1, 0.0), (0.0, 0.0), 1.0, 1.6);
        assert!(at.0 > 0.55 && at.0 < 0.6 && close(at.1, 0.5));
        assert!(speed.0 > 0.0 && speed.0 < 0.1);
        // A pull speeds it up, but never past the swiftest drift.
        let (_, speed) = drift((0.5, 0.5), (0.0, 0.0), (0.0, 50.0), 1.0, 1.6);
        assert!(close(speed.0, 0.0) && close(speed.1, 0.2));
        // At an edge it stays inside and comes back slower.
        let (at, speed) = drift((1.59, 0.5), (0.2, 0.0), (0.0, 0.0), 1.0, 1.6);
        assert!(close(at.0, 1.6) && speed.0 < 0.0 && speed.0 > -0.1);
        let (at, speed) = drift((0.5, 0.01), (0.0, -0.2), (0.0, 0.0), 1.0, 1.6);
        assert!(close(at.1, 0.0) && speed.1 > 0.0);
        // No time, no change.
        assert_eq!(
            drift((0.5, 0.5), (0.1, 0.1), (3.0, 3.0), 0.0, 1.6),
            ((0.5, 0.5), (0.1, 0.1))
        );
    }

    #[test]
    fn a_swarm_finds_the_stars_near_a_place_nearest_first() {
        let mut swarm = Swarm::default();
        assert!(swarm.is_empty());
        let body = |x: f64, y: f64| Body {
            at: (x, y),
            mass: 1.0,
        };
        swarm.place(1, body(0.50, 0.50));
        swarm.place(2, body(0.53, 0.50));
        swarm.place(3, body(0.50, 0.58));
        swarm.place(4, body(1.20, 0.90));
        // Across the line between two squares of the index.
        swarm.place(5, body(NEARBY.mul_add(5.0, -0.001), 0.50));
        swarm.place(6, body(NEARBY.mul_add(5.0, 0.001), 0.50));
        assert_eq!(swarm.len(), 6);
        let found: Vec<u32> = swarm
            .near((0.5, 0.5), 0.085)
            .iter()
            .map(|(star, _)| *star)
            .collect();
        assert_eq!(found, [1, 2, 6, 5, 3]);
        let close_by: Vec<u32> = swarm
            .near((0.5, 0.5), 0.04)
            .iter()
            .map(|(star, _)| *star)
            .collect();
        assert_eq!(close_by, [1, 2]);

        // A star that moves is found where it is now, and only there.
        swarm.place(2, body(1.21, 0.90));
        assert_eq!(swarm.len(), 6);
        assert_eq!(swarm.near((0.5, 0.5), 0.04).len(), 1);
        assert_eq!(swarm.near((1.2, 0.9), 0.04).len(), 2);
        assert_eq!(swarm.body(2), Some(body(1.21, 0.90)));
        swarm.remove(2);
        swarm.remove(2);
        assert_eq!((swarm.len(), swarm.body(2)), (5, None));
        assert_eq!(swarm.near((1.2, 0.9), 0.04).len(), 1);
        // A place at the very corner of the sky has neighbours too.
        swarm.place(7, body(0.0, 0.0));
        assert_eq!(swarm.near((0.01, 0.01), 0.05).len(), 1);
    }

    #[test]
    fn the_middle_of_some_bodies_leans_to_the_heavy_ones() {
        let bodies = [
            Body {
                at: (0.0, 0.0),
                mass: 1.0,
            },
            Body {
                at: (1.0, 0.0),
                mass: 3.0,
            },
        ];
        let found = middle(&bodies);
        assert!(close(found.at.0, 0.75) && close(found.at.1, 0.0) && close(found.mass, 4.0));
        let weightless = [
            Body {
                at: (0.2, 0.4),
                mass: 0.0,
            },
            Body {
                at: (0.4, 0.8),
                mass: 0.0,
            },
        ];
        let found = middle(&weightless);
        assert!(close(found.at.0, 0.3) && close(found.at.1, 0.6) && close(found.mass, 0.0));
        assert_eq!(middle(&[]), Body::default());
    }
}

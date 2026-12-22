//! Where things are, and how they pull on each other. Plain arithmetic on
//! points, so it is tested without a clock or an actor.
//!
//! The sky is one unit high and as wide as its screen makes it. Lengths
//! are in that unit and speeds in units a second.

use crate::dice::Dice;
use crate::matter::Matter;
use crate::stellar::steps;
use core::f64::consts::TAU;
use core::ops::Add;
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

/// The speed a supernova gives a star right next to it.
pub const KICK: f64 = 0.16;

/// How far a free star drifts between two reports of where it is.
const STRIDE: f64 = 0.02;

/// How far a pull bends the way of a star before it says again where it
/// is, and the shortest it ever waits for that, in seconds.
const BEND: f64 = 0.002;
const SHORTEST: f64 = 0.25;

/// How fast each of the waves in the first gas flows.
const CURRENT: f64 = 0.004;

/// How far the pull of one free star on another reaches.
pub const NEARBY: f64 = 0.09;

/// How far the supernova of a free star reaches.
pub const BLAST: f64 = 0.05;

/// The fastest anything drifts.
const SWIFTEST: f64 = 0.2;

/// How hard a mass pulls, for masses in suns, distances in sky heights
/// and time in seconds. It sets the pace of everything: a star goes
/// round a cluster of a few hundred in some ten seconds.
pub const GRAVITY: f64 = 4.0e-7;

/// How many seconds it takes the thin gas of space to slow a free star
/// to about a third of its speed, and a star of a cluster. The first
/// lets stars that fall towards each other settle. The second is slow
/// enough for a star to go round its cluster many times.
pub const THICK: f64 = 10.0;
pub const THIN: f64 = 150.0;

/// Two stars this close become one.
pub const TOUCH: f64 = 0.4 * GRAIN;

/// How close the pull of a star stops growing.
pub const SOFT: f64 = GRAIN;

/// The least a cluster counts as across, however tightly its stars sit.
pub const TIGHT: f64 = 2.0 * GRAIN;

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

/// A mass that a body falls towards: a cluster or a star, with how close
/// its pull stops growing and how it moves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Well {
    /// Where it is and how heavy.
    pub body: Body,
    /// The softening of its pull.
    pub soft: f64,
    /// How fast it moves, so that whoever falls towards it can tell
    /// where it will be.
    pub speed: Point,
}

impl Well {
    /// Its gravitational field at a place: which way a body there is
    /// pulled and how hard, before [`GRAVITY`] is applied.
    pub fn field(self, at: Point) -> Point {
        pull(at, self.body.at, self.body.mass, self.soft)
    }

    /// How much it changes the velocity of a body at this place in
    /// `seconds`: the pull it sends that body in a message.
    pub fn tug(self, at: Point, seconds: f64) -> Point {
        let (x, y) = self.field(at);
        let scale = GRAVITY * seconds.clamp(0.0, 2.0);
        (x * scale, y * scale)
    }

    /// Whether a body at this place and speed is too slow to get away
    /// from it for good.
    pub fn holds(self, at: Point, speed: Point) -> bool {
        let pace = (speed.0 - self.speed.0).hypot(speed.1 - self.speed.1);
        let far = span(at, self.body.at).hypot(self.soft).max(1e-9);
        pace * pace / 2.0 < GRAVITY * self.body.mass.max(0.0) / far
    }

    /// The speed at which a body at this place goes round it in a
    /// circle: anticlockwise if `sense` is not negative, clockwise
    /// otherwise.
    pub fn orbit(self, at: Point, sense: f64) -> Point {
        let (x, y) = (at.0 - self.body.at.0, at.1 - self.body.at.1);
        let far = x.hypot(y);
        if far <= 0.0 {
            return self.speed;
        }
        let soft = far.hypot(self.soft);
        let pace = (GRAVITY * self.body.mass.max(0.0) * far * far / (soft * soft * soft)).sqrt();
        let pace = if sense < 0.0 { -pace } else { pace };
        (
            (-y / far).mul_add(pace, self.speed.0),
            (x / far).mul_add(pace, self.speed.1),
        )
    }
}

/// How long a star waits before it says again where it is: its usual
/// beat, or less when it is fast enough to get far in that time or is
/// pulled hard enough to change its course. `pull` is how much its speed
/// changes in a second.
pub fn stride(usual: Duration, speed: Point, pull: f64) -> Duration {
    let pace = speed.0.hypot(speed.1);
    let usual = usual.as_secs_f64();
    let straight = if pace > 0.0 { STRIDE / pace } else { usual };
    let steady = if pull > 0.0 {
        (BEND / pull).sqrt()
    } else {
        usual
    };
    Duration::from_secs_f64(straight.min(steady).clamp(SHORTEST, usual.max(SHORTEST)))
}

/// Slow currents in the gas the first stars formed of. Stars that begin
/// close together begin to move alike, and those of one whirl go round
/// it, which is what makes the clusters they fall into turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Currents(Vec<(Point, f64)>);

impl Currents {
    /// Currents as the dice fall: waves that cross the sky every way.
    pub fn new(dice: &mut Dice) -> Self {
        let waves = (0..8).map(|_| {
            let length = 0.4f64.mul_add(dice.roll(), 0.2);
            let (sin, cos) = (TAU * dice.roll()).sin_cos();
            let turns = TAU / length;
            ((turns * cos, turns * sin), TAU * dice.roll())
        });
        Self(waves.collect())
    }

    /// How fast the gas flows at this place, and which way.
    pub fn at(&self, place: Point) -> Point {
        self.0.iter().fold((0.0, 0.0), |(x, y), (wave, phase)| {
            let height = wave.0.mul_add(place.0, wave.1.mul_add(place.1, *phase));
            let pace = CURRENT * height.cos() / wave.0.hypot(wave.1).max(1e-9);
            // It flows along the crests, so it never piles up.
            (wave.1.mul_add(pace, x), wave.0.mul_add(-pace, y))
        })
    }
}

/// Where a body is and how fast it drifts after `seconds` under a pull.
/// It slows down as if space were slightly thick, to about a third in
/// `slows` seconds, never exceeds the swiftest drift, and turns back at
/// the edges of a sky `wide` wide.
pub fn drift(
    start: (Point, Point),
    pull: Point,
    seconds: f64,
    wide: f64,
    slows: f64,
) -> (Point, Point) {
    let (at, speed) = start;
    let seconds = seconds.clamp(0.0, 2.0);
    let slowed = (-seconds / slows.max(1e-6)).exp();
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

/// A cluster as its stars make it up: where its middle is and how heavy
/// it is, how it drifts, how far across it is, and which way it turns.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gathering {
    /// The middle of its stars by mass, and their mass together.
    pub body: Body,
    /// How fast that middle moves.
    pub speed: Point,
    /// How far from the middle its stars are, taken together.
    pub radius: f64,
    /// How much its stars go round the middle, for each sun of them:
    /// positive anticlockwise.
    pub turning: f64,
}

impl Gathering {
    /// The cluster as one mass that others fall towards.
    pub const fn well(&self) -> Well {
        Well {
            body: self.body,
            soft: self.radius,
            speed: self.speed,
        }
    }
}

/// What some stars make up together, each given by where it is, how
/// heavy and how fast. Nothing of it is set by anyone: a cluster drifts
/// and turns only as its stars do.
pub fn gathered(stars: &[(Body, Point)]) -> Gathering {
    let bodies: Vec<Body> = stars.iter().map(|(body, _)| *body).collect();
    let body = middle(&bodies);
    if body.mass <= 0.0 {
        return Gathering {
            body,
            radius: TIGHT,
            ..Gathering::default()
        };
    }
    let share = |part: &Body| part.mass.max(0.0) / body.mass;
    let speed = stars.iter().fold((0.0, 0.0), |(x, y), (part, speed)| {
        (
            speed.0.mul_add(share(part), x),
            speed.1.mul_add(share(part), y),
        )
    });
    let (mut spread, mut turning) = (0.0, 0.0);
    for (part, pace) in stars {
        let (x, y) = (part.at.0 - body.at.0, part.at.1 - body.at.1);
        let (vx, vy) = (pace.0 - speed.0, pace.1 - speed.1);
        spread = share(part).mul_add(x.mul_add(x, y * y), spread);
        turning = share(part).mul_add(x.mul_add(vy, -y * vx), turning);
    }
    Gathering {
        body,
        speed,
        radius: spread.sqrt().max(TIGHT),
        turning,
    }
}

/// What a star is, as a thing among things: what it is made of, how hot
/// it is, where it is and how it moves. Two of them add up to the one
/// star they become when they meet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bulk {
    /// What it is made of.
    pub matter: Matter,
    /// How hot it is.
    pub heat: f64,
    /// Where it is.
    pub at: Point,
    /// How fast it moves.
    pub speed: Point,
    /// The mass a singularity has radiated away. It is gone, and it
    /// pulls as it did before.
    pub ghost: f64,
}

impl Bulk {
    /// How hard it pulls: by the mass it has and the mass it had.
    pub fn weight(&self) -> f64 {
        self.matter.mass() + self.ghost
    }
}

/// A place or a speed between two, this share of the way to the second.
fn between(one: Point, other: Point, share: f64) -> Point {
    (
        (other.0 - one.0).mul_add(share, one.0),
        (other.1 - one.1).mul_add(share, one.1),
    )
}

/// The second of two weights as a share of both.
fn part_of(one: f64, other: f64) -> f64 {
    let both = one + other;
    if both > 0.0 {
        other / both
    } else {
        0.5
    }
}

impl Add for Bulk {
    type Output = Self;

    /// Two stars that met, as one: all the matter of both, at the
    /// middle of the two by weight, going on with the momentum of both
    /// and as hot as the two mixed.
    fn add(self, other: Self) -> Self {
        let share = part_of(self.weight(), other.weight());
        let mixed = part_of(self.matter.mass(), other.matter.mass());
        Self {
            matter: self.matter + other.matter,
            heat: between((self.heat, 0.0), (other.heat, 0.0), mixed).0,
            at: between(self.at, other.at, share),
            speed: between(self.speed, other.speed, share),
            ghost: self.ghost + other.ghost,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        drift, force, gathered, middle, pull, scatter, shove, span, stride, Body, Bulk, Currents,
        Dice, Duration, Matter, Point, Swarm, Well, BLAST, GRAVITY, KICK, NEARBY, THICK, THIN,
        TIGHT,
    };
    use crate::stellar::steps;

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
            speed: (0.0, 0.0),
        }
    }

    #[test]
    fn a_pull_changes_a_velocity_by_how_long_it_lasts() {
        let heavy = well(0.8, 0.5, 100.0);
        let field = heavy.field((0.7, 0.5));
        let tug = heavy.tug((0.7, 0.5), 0.5);
        assert!(field.0 > 0.0 && close(field.1, 0.0));
        assert!(close(tug.0, field.0 * GRAVITY * 0.5) && close(tug.1, 0.0));
        assert_eq!(heavy.tug((0.7, 0.5), 0.0), (0.0, 0.0));
        // A pull that was not heard of for long does not add up for ever.
        assert_eq!(heavy.tug((0.7, 0.5), 60.0), heavy.tug((0.7, 0.5), 2.0));
    }

    #[test]
    fn a_well_holds_what_is_slower_than_its_escape_speed() {
        let heavy = well(0.5, 0.5, 100.0);
        // The speed that just gets away from a place a tenth of the sky
        // off, softened: the square root of twice the pull's depth there.
        let escape = (2.0 * GRAVITY * 100.0 / 0.1f64.hypot(0.01)).sqrt();
        assert!(heavy.holds((0.6, 0.5), (0.0, escape * 0.99)));
        assert!(!heavy.holds((0.6, 0.5), (0.0, escape * 1.01)));
        // Further out it takes less to get away, and nothing holds a
        // star that has no mass to fall towards.
        assert!(!heavy.holds((0.9, 0.5), (0.0, escape * 0.9)));
        assert!(!well(0.5, 0.5, 0.0).holds((0.6, 0.5), (0.0, 1e-9)));
        // What counts is the speed as the well sees it.
        let passing = Well {
            speed: (0.0, escape * 2.0),
            ..heavy
        };
        assert!(passing.holds((0.6, 0.5), (0.0, escape * 2.0)));
        assert!(!passing.holds((0.6, 0.5), (0.0, 0.0)));
    }

    #[test]
    fn a_star_at_orbital_speed_goes_round_and_comes_back() {
        let heavy = well(0.8, 0.5, 400.0);
        let start = (0.85, 0.5);
        let speed = heavy.orbit(start, 1.0);
        // Straight across the way to the well, anticlockwise.
        assert!(close(speed.0, 0.0) && speed.1 > 0.0);
        let back = heavy.orbit(start, -1.0);
        assert!(close(back.1, -speed.1));
        assert_eq!(heavy.orbit((0.8, 0.5), 1.0), (0.0, 0.0));
        // Pulled a quarter of a second at a time and drifting in between,
        // through space that does not slow it, it stays about as far from
        // the well as it started for a whole turn.
        let turn = core::f64::consts::TAU * 0.05 / speed.1;
        let mut state = (start, speed);
        let (mut nearest, mut furthest) = (f64::INFINITY, 0.0f64);
        for _ in 0..steps(turn / 0.25, 16) {
            let tug = heavy.tug(state.0, 0.25);
            let pulled = (state.1 .0 + tug.0, state.1 .1 + tug.1);
            state = drift((state.0, pulled), (0.0, 0.0), 0.25, 1.6, 1e9);
            let far = span(state.0, (0.8, 0.5));
            nearest = nearest.min(far);
            furthest = furthest.max(far);
        }
        assert!(
            nearest > 0.04 && furthest < 0.062,
            "{nearest} to {furthest}"
        );
        assert!(span(state.0, start) < 0.03, "ended at {:?}", state.0);
        assert!(turn > 5.0 && turn < 60.0, "a turn takes {turn} s");
    }

    #[test]
    fn a_cluster_is_what_its_stars_add_up_to() {
        let star = |x: f64, y: f64, mass: f64, speed: Point| (Body { at: (x, y), mass }, speed);
        // Two equal stars going round each other anticlockwise while
        // both drift to the right.
        let pair = [
            star(0.52, 0.5, 1.0, (0.01, 0.02)),
            star(0.48, 0.5, 1.0, (0.01, -0.02)),
        ];
        let cluster = gathered(&pair);
        assert!(close(cluster.body.at.0, 0.5) && close(cluster.body.at.1, 0.5));
        assert!(close(cluster.body.mass, 2.0));
        assert!(close(cluster.speed.0, 0.01) && close(cluster.speed.1, 0.0));
        assert!(close(cluster.radius, 0.02));
        assert!(close(cluster.turning, 0.02 * 0.02));
        // The other way round, it turns the other way.
        let other = [
            star(0.52, 0.5, 1.0, (0.0, -0.02)),
            star(0.48, 0.5, 1.0, (0.0, 0.02)),
        ];
        assert!(close(gathered(&other).turning, -0.02 * 0.02));
        // A heavy star counts for more, and stars on top of each other
        // still make a cluster of some size.
        let uneven = gathered(&[
            star(0.0, 0.0, 3.0, (0.0, 0.0)),
            star(0.4, 0.0, 1.0, (0.4, 0.0)),
        ]);
        assert!(close(uneven.body.at.0, 0.1) && close(uneven.speed.0, 0.1));
        let heap = gathered(&[
            star(0.3, 0.3, 1.0, (0.0, 0.0)),
            star(0.3, 0.3, 1.0, (0.0, 0.0)),
        ]);
        assert!(close(heap.radius, TIGHT));
        assert_eq!(gathered(&[]).body.mass, 0.0);
        let well = cluster.well();
        assert_eq!(
            (well.body, well.soft, well.speed),
            (cluster.body, cluster.radius, cluster.speed)
        );
    }

    #[test]
    fn two_stars_that_meet_add_up_to_one() {
        let light = Bulk {
            matter: Matter::pristine(0.5),
            heat: 0.2,
            at: (0.2, 0.5),
            speed: (0.04, 0.0),
            ghost: 0.0,
        };
        let heavy = Bulk {
            matter: Matter::pristine(1.5),
            heat: 0.6,
            at: (0.6, 0.5),
            speed: (0.0, 0.0),
            ghost: 0.0,
        };
        let one = heavy + light;
        // Twice a star is a star of twice the mass.
        assert!(close((light + light).matter.mass(), 1.0));
        assert!(close(one.matter.mass(), 2.0) && close(one.matter.hydrogen, 1.5));
        // It is where the two balanced and goes on with what both had.
        assert!(close(one.at.0, 0.5) && close(one.at.1, 0.5));
        assert!(close(one.speed.0, 0.01) && close(one.speed.1, 0.0));
        // The two mix: three parts at 0.6 and one part at 0.2.
        assert!(close(one.heat, 0.5));
        // It does not matter which of the two takes the other in.
        let other = light + heavy;
        assert!(close(other.at.0, one.at.0) && close(other.speed.0, one.speed.0));
        assert!(close(other.heat, one.heat) && close(other.weight(), one.weight()));
        // What a singularity has radiated away still pulls, and still
        // counts for where the two end up.
        let hole = Bulk {
            matter: Matter::default(),
            ghost: 3.0,
            at: (0.0, 0.0),
            ..Bulk::default()
        };
        let fed = hole
            + Bulk {
                at: (0.4, 0.0),
                ..light
            };
        assert!(close(fed.weight(), 3.5) && close(fed.matter.mass(), 0.5));
        assert!(close(fed.ghost, 3.0) && close(fed.at.0, 0.4 * 0.5 / 3.5));
        assert!(close(fed.heat, 0.2));
        assert_eq!(Bulk::default() + Bulk::default(), Bulk::default());
    }

    #[test]
    fn a_fast_star_says_where_it_is_more_often() {
        let usual = Duration::from_millis(900);
        assert_eq!(stride(usual, (0.0, 0.0), 0.0), usual);
        assert_eq!(stride(usual, (0.01, 0.0), 0.0), usual);
        assert_eq!(stride(usual, (0.0, -0.05), 0.0), Duration::from_millis(400));
        let shortest = Duration::from_millis(250);
        assert_eq!(stride(usual, (0.2, 0.0), 0.0), shortest);
        // So does one that is pulled hard, even while it is slow.
        assert_eq!(
            stride(usual, (0.0, 0.0), 0.0125),
            Duration::from_millis(400)
        );
        assert_eq!(stride(usual, (0.01, 0.0), 9.0), shortest);
        assert_eq!(stride(usual, (0.01, 0.0), 1e-6), usual);
    }

    #[test]
    fn stars_that_begin_close_together_begin_to_move_alike() {
        let currents = Currents::new(&mut Dice::new(3));
        let here = currents.at((0.5, 0.5));
        assert!(span(here, currents.at((0.503, 0.5))) < 0.2 * span(here, (0.0, 0.0)));
        let paces: Vec<f64> = (0..100u32)
            .map(|step| currents.at((f64::from(step) / 60.0, 0.3)))
            .map(|(x, y)| x.hypot(y))
            .collect();
        assert!(paces.iter().all(|pace| *pace <= 0.033), "{paces:?}");
        assert!(paces.iter().any(|pace| *pace > 0.004), "{paces:?}");
    }

    #[test]
    fn a_body_drifts_slows_and_turns_back_at_the_edges() {
        let still = (0.0, 0.0);
        // Nothing pulls: it coasts a little less far than its speed says.
        let (at, speed) = drift(((0.5, 0.5), (0.1, 0.0)), still, 1.0, 1.6, 5.0);
        assert!(at.0 > 0.55 && at.0 < 0.6 && close(at.1, 0.5));
        assert!(speed.0 > 0.0 && speed.0 < 0.1);
        // Thin space slows it far less.
        let (_, thin) = drift(((0.5, 0.5), (0.1, 0.0)), still, 1.0, 1.6, THIN);
        let (_, thick) = drift(((0.5, 0.5), (0.1, 0.0)), still, 1.0, 1.6, THICK);
        assert!(thin.0 > 0.099 && thick.0 < 0.095 && thick.0 > speed.0);
        // A pull speeds it up, but never past the swiftest drift.
        let (_, speed) = drift(((0.5, 0.5), still), (0.0, 50.0), 1.0, 1.6, 5.0);
        assert!(close(speed.0, 0.0) && close(speed.1, 0.2));
        // At an edge it stays inside and comes back slower.
        let (at, speed) = drift(((1.59, 0.5), (0.2, 0.0)), still, 1.0, 1.6, 5.0);
        assert!(close(at.0, 1.6) && speed.0 < 0.0 && speed.0 > -0.1);
        let (at, speed) = drift(((0.5, 0.01), (0.0, -0.2)), still, 1.0, 1.6, 5.0);
        assert!(close(at.1, 0.0) && speed.1 > 0.0);
        // No time, no change.
        let start = ((0.5, 0.5), (0.1, 0.1));
        assert_eq!(drift(start, (3.0, 3.0), 0.0, 1.6, 5.0), start);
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

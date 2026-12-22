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
pub const KICK: f64 = 0.03;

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
pub const BLAST: f64 = 0.04;

/// The fastest anything drifts.
const SWIFTEST: f64 = 0.2;

/// How hard a mass pulls, for masses in suns, distances in sky heights
/// and time in seconds. It sets the pace of everything: a star goes
/// round a cluster of a few hundred in some ten seconds.
pub const GRAVITY: f64 = 1.2e-6;

/// How many seconds the gas around a star takes to carry it along.
///
/// After that about a third is left of the difference between its speed
/// and that of the gas. Between the stars the gas flows in slow currents. In a
/// cluster it goes round as the stars do.
pub const THICK: f64 = 10.0;
pub const THIN: f64 = 10.0;

/// Two bodies closer than this become one if they are too slow to get
/// away from each other.
pub const TOUCH: f64 = 0.25 * GRAIN;

/// Two singularities closer than this that cannot get away from each other
/// become one.
pub const SPIRAL: f64 = 3.0 * GRAIN;

/// The mass of a common star, in suns.
pub const COMMON: f64 = 0.4;

/// How much the gas makes the stars of a cluster go round alike, against
/// leaving each to go round as it did.
const ALIKE: f64 = 0.15;

/// From this mass on a body sinks to the middle of its cluster.
const HEFT: f64 = 2.0;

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
    /// A single body as something that pulls. Its pull stops growing
    /// where another would swing round it faster than it can say where
    /// it is: a pull that outruns the beats would throw things about
    /// instead of holding them.
    pub fn of(body: Body, speed: Point) -> Self {
        let steady = 2.0 * SHORTEST * SHORTEST * GRAVITY * body.mass.max(0.0);
        Self {
            body,
            soft: steady.cbrt().max(SOFT),
            speed,
        }
    }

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

    /// The speed at which a body at this place goes round it in a circle,
    /// anticlockwise.
    pub fn orbit(self, at: Point) -> Point {
        let (x, y) = (at.0 - self.body.at.0, at.1 - self.body.at.1);
        let far = x.hypot(y);
        if far <= 0.0 {
            return self.speed;
        }
        let soft = far.hypot(self.soft);
        let pace = (GRAVITY * self.body.mass.max(0.0) * far * far / (soft * soft * soft)).sqrt();
        (
            (-y / far).mul_add(pace, self.speed.0),
            (x / far).mul_add(pace, self.speed.1),
        )
    }
}

/// How far a singularity of this weight reaches for each sun of it. All
/// that mass is in next to no space: only one of many suns is large
/// enough to see.
const DENSE: f64 = 1.0e-4;

/// How close to a singularity of this weight nothing gets away from it,
/// not even light.
pub fn horizon(weight: f64) -> f64 {
    DENSE * weight.max(0.0)
}

/// How close to a singularity its pull tears a star of this mass apart
/// and takes it in, however fast that is. It is far more than its size.
pub fn tears(weight: f64, mass: f64) -> f64 {
    let times = weight.max(0.0) / mass.max(1e-3);
    horizon(weight).max(TOUCH * times.cbrt().max(1.0))
}

/// Whether a body that is this close to another is too slow to get away
/// from it, so that the two become one.
pub fn captures(one: (Body, Point), other: (Body, Point), reach: f64) -> bool {
    let both = Well {
        body: Body {
            at: one.0.at,
            mass: one.0.mass + other.0.mass,
        },
        soft: reach,
        speed: one.1,
    };
    span(one.0.at, other.0.at) <= reach && both.holds(other.0.at, other.1)
}

/// How much of its speed a body of this mass gives up to lighter ones.
///
/// Nothing if it is as light as the others in its cluster, and nearly all
/// of it if it is far heavier. So a heavy one sinks to the middle.
pub fn sinks(mass: f64) -> f64 {
    1.0 - HEFT / mass.max(HEFT)
}

/// How far from a singularity of this weight the free stars it gathers a
/// cluster of may be. It is never less than for a star.
pub fn huddle(weight: f64) -> f64 {
    (HUDDLE * (weight.max(COMMON) / COMMON).cbrt()).min(NEARBY)
}

/// How close two singularities that weigh this much together come before
/// they are one: as close as their pull still tells them apart.
pub fn spiral(weight: f64) -> f64 {
    let both = Body {
        mass: weight,
        ..Body::default()
    };
    Well::of(both, (0.0, 0.0)).soft.max(SPIRAL)
}

/// Whether two singularities end as one.
///
/// Two that fall towards each other are just fast enough to get away
/// again. But they stir up space itself as they pass, and that takes the
/// speed from them. What counts is how close they come in the shortest
/// time between two reports, or one could slip past the other unseen.
pub fn spirals(one: (Body, Point), other: (Body, Point)) -> bool {
    let reach = spiral(one.0.mass + other.0.mass);
    let way = (other.1 .0 - one.1 .0, other.1 .1 - one.1 .1);
    let apart = (other.0.at.0 - one.0.at.0, other.0.at.1 - one.0.at.1);
    let pace = way.0.mul_add(way.0, way.1 * way.1).max(1e-12);
    let when = (-apart.0.mul_add(way.0, apart.1 * way.1) / pace).clamp(-SHORTEST, SHORTEST);
    let closest = Body {
        at: (
            way.0.mul_add(when, other.0.at.0),
            way.1.mul_add(when, other.0.at.1),
        ),
        ..other.0
    };
    let slowed = (way.0 / 2.0, way.1 / 2.0);
    captures((one.0, (0.0, 0.0)), (closest, slowed), reach)
}

/// How much the gas around a star changes its velocity in `seconds`:
/// towards that of the gas, most of the way in some multiples of
/// `carries`.
pub fn swept(speed: Point, gas: Point, seconds: f64, carries: f64) -> Point {
    let share = 1.0 - (-seconds.max(0.0) / carries.max(1e-6)).exp();
    ((gas.0 - speed.0) * share, (gas.1 - speed.1) * share)
}

/// How long a star waits before it says again where it is.
///
/// That is its usual beat, or less when it is fast enough to get far in
/// that time or is pulled hard enough to change its course. `pull` is how
/// much its speed changes in a second.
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
            let flow = CURRENT * height.cos() / wave.0.hypot(wave.1).max(1e-9);
            // It flows along the crests, so it never piles up.
            (wave.1.mul_add(flow, x), wave.0.mul_add(-flow, y))
        })
    }
}

/// Where a body is and how fast it drifts after `seconds` in which
/// nothing pulled on it. It never exceeds the swiftest drift, and turns
/// back at the edges of a sky `wide` wide.
pub fn drift(at: Point, speed: Point, seconds: f64, wide: f64) -> (Point, Point) {
    let seconds = seconds.clamp(0.0, 2.0);
    let (mut vx, mut vy) = speed;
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

impl Body {
    /// What is left of some bodies taken together when one of them is
    /// left out: they weigh less, and their middle moves away from it.
    #[must_use]
    pub fn without(self, other: Self) -> Self {
        let mass = self.mass - other.mass;
        if mass <= 1e-9 {
            return Self { mass: 0.0, ..self };
        }
        let rest = |all: f64, one: f64| all.mul_add(self.mass, -one * other.mass) / mass;
        Self {
            at: (rest(self.at.0, other.at.0), rest(self.at.1, other.at.1)),
            mass,
        }
    }
}

/// The free stars, by where each last said it was. Finding the ones near
/// a place does not mean looking at all of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Swarm {
    bodies: BTreeMap<u32, Body>,
    squares: BTreeMap<(u32, u32), Vec<(u32, Body)>>,
}

/// How wide the squares are that the stars are sorted into.
const SQUARE: f64 = 0.03;

fn square(at: Point) -> (u32, u32) {
    // The largest whole number that is not above a positive float.
    let whole = |length: f64| steps(length / SQUARE - 0.5, 16);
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
        self.squares
            .entry(square(body.at))
            .or_default()
            .push((star, body));
    }

    /// Forgets a star.
    pub fn remove(&mut self, star: u32) {
        let Some(body) = self.bodies.remove(&star) else {
            return;
        };
        let key = square(body.at);
        if let Some(inside) = self.squares.get_mut(&key) {
            inside.retain(|(other, _)| *other != star);
            if inside.is_empty() {
                self.squares.remove(&key);
            }
        }
    }

    /// The stars within `radius` of a place, nearest first.
    pub fn near(&self, at: Point, radius: f64) -> Vec<(u32, Body)> {
        let (left, top) = square((at.0 - radius, at.1 - radius));
        let (right, bottom) = square((at.0 + radius, at.1 + radius));
        let mut found: Vec<(f64, u32, Body)> = (left..=right)
            .flat_map(|col| self.squares.range((col, top)..=(col, bottom)))
            .flat_map(|(_, inside)| inside)
            .map(|(star, body)| (span(at, body.at), *star, *body))
            .filter(|(far, ..)| *far <= radius)
            .collect();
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
    /// How far from the middle its stars are, taken together. Each counts
    /// once, or a cluster with a singularity would seem to be tiny.
    pub radius: f64,
    /// How much its stars go round the middle: 1 if all of them go in
    /// circles anticlockwise, -1 if all go clockwise, 0 if it is as many
    /// one way as the other. The closer to 0, the more it falls in on
    /// itself.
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

    /// How fast the gas among its stars moves at a place: with the
    /// cluster, and round its middle as much as the stars do.
    pub fn swirl(&self, at: Point) -> Point {
        let round = self.well().orbit(at);
        between(self.speed, round, self.turning.clamp(-1.0, 1.0))
    }

    /// Whether this cluster and one that pulls on it are to be one: they
    /// overlap and cannot get away from each other, or the middle of this
    /// one is inside the other.
    pub fn joins(&self, other: &Well) -> bool {
        let far = span(self.body.at, other.body.at);
        far < other.soft || far < other.soft + self.radius && other.holds(self.body.at, self.speed)
    }

    /// Whether a body that comes by stays. A heavy one gives up its speed
    /// to the lighter ones it passes, so it stays where a common star as
    /// fast would get away.
    pub fn captures(&self, body: Body, speed: Point) -> bool {
        let slowed = between(speed, self.speed, sinks(body.mass));
        self.well().holds(body.at, slowed)
    }

    /// The speed a body among its stars is slowly brought to.
    ///
    /// Running into gas takes away how it moves in and out, but not how it
    /// goes round: that keeps it in orbit. Only bit by bit does it go
    /// round as the others do. The heavier it is, the more of its speed it
    /// loses to them, until it moves as the cluster as a whole.
    pub fn settles(&self, body: Body, speed: Point) -> Point {
        let (x, y) = (body.at.0 - self.body.at.0, body.at.1 - self.body.at.1);
        let far = x.hypot(y).max(1e-9);
        let round = x.mul_add(speed.1 - self.speed.1, -y * (speed.0 - self.speed.0)) / far;
        let own = (
            (-y / far).mul_add(round, self.speed.0),
            (x / far).mul_add(round, self.speed.1),
        );
        let gas = between(own, self.swirl(body.at), ALIKE);
        between(gas, self.speed, sinks(body.mass))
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
    let from = |at: Point| (at.0 - body.at.0, at.1 - body.at.1);
    let spread: f64 = stars
        .iter()
        .map(|(part, _)| {
            let (x, y) = from(part.at);
            x.mul_add(x, y * y)
        })
        .sum();
    let count = f64::from(u32::try_from(stars.len()).unwrap_or(u32::MAX));
    let still = Gathering {
        body,
        speed,
        radius: (spread / count).sqrt().max(TIGHT),
        turning: 0.0,
    };
    // How much a body here goes round the middle at a speed.
    let round = |part: &Body, pace: Point| {
        let (x, y) = from(part.at);
        share(part) * x.mul_add(pace.1 - speed.1, -y * (pace.0 - speed.0))
    };
    let (turns, most) = stars
        .iter()
        .fold((0.0, 0.0), |(turns, most), (part, pace)| {
            let circling = still.well().orbit(part.at);
            (turns + round(part, *pace), most + round(part, circling))
        });
    Gathering {
        turning: if most > 0.0 { turns / most } else { 0.0 },
        ..still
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
        captures, drift, force, gathered, horizon, huddle, middle, pull, scatter, shove, sinks,
        span, spiral, spirals, stride, swept, tears, Body, Bulk, Currents, Dice, Duration,
        Gathering, Matter, Point, Swarm, Well, ALIKE, BLAST, COMMON, GRAVITY, HEFT, HUDDLE, KICK,
        NEARBY, SHORTEST, SOFT, SPIRAL, THIN, TIGHT, TOUCH,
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
        let heavy = well(0.8, 0.5, 130.0);
        let start = (0.85, 0.5);
        let speed = heavy.orbit(start);
        // Straight across the way to the well, anticlockwise.
        assert!(close(speed.0, 0.0) && speed.1 > 0.0);
        assert_eq!(heavy.orbit((0.8, 0.5)), (0.0, 0.0));
        // Pulled a quarter of a second at a time and drifting in between, it
        // stays about as far from
        // the well as it started for a whole turn.
        let turn = core::f64::consts::TAU * 0.05 / speed.1;
        let mut state = (start, speed);
        let (mut nearest, mut furthest) = (f64::INFINITY, 0.0f64);
        for _ in 0..steps(turn / 0.25, 16) {
            let tug = heavy.tug(state.0, 0.25);
            let pulled = (state.1 .0 + tug.0, state.1 .1 + tug.1);
            state = drift(state.0, pulled, 0.25, 1.6);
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
    fn a_star_passing_close_to_something_heavy_is_not_thrown_about() {
        let still = (0.0, 0.0);
        let light = Body {
            at: (0.8, 0.5),
            mass: 0.4,
        };
        assert!(close(Well::of(light, still).soft, SOFT));
        // Through the middle of a hundred suns and out the other side, a
        // beat at a time: it comes out no faster than it went in.
        let heavy = Well::of(
            Body {
                mass: 100.0,
                ..light
            },
            still,
        );
        let start = (0.74, 0.503);
        let (mut at, mut speed) = (start, still);
        let mut fastest = 0.0f64;
        for _ in 0..240 {
            let tug = heavy.tug(at, SHORTEST);
            (at, speed) = drift(at, (speed.0 + tug.0, speed.1 + tug.1), SHORTEST, 1.6);
            fastest = fastest.max(speed.0.hypot(speed.1));
            let far = span(at, heavy.body.at);
            assert!(far < 1.35 * span(start, heavy.body.at), "it got {far} away");
        }
        assert!(fastest > 0.04 && fastest < 0.12, "it reached {fastest}");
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
        // They go round faster than it takes to stay up.
        let circling = cluster.well().orbit((0.52, 0.5)).1;
        assert!(close(cluster.turning, 0.02 / circling));
        // Its gas goes round no faster than in a circle.
        let swirl = cluster.swirl((0.52, 0.5));
        assert!(close(swirl.0, 0.01) && close(swirl.1, circling));
        // The other way round, it turns the other way.
        let other = [
            star(0.52, 0.5, 1.0, (0.0, -0.02)),
            star(0.48, 0.5, 1.0, (0.0, 0.02)),
        ];
        let other = gathered(&other);
        assert!(close(other.turning, -cluster.turning));
        assert!(close(other.swirl((0.52, 0.5)).1, -circling));
        // Two that only fall towards each other turn no way at all, and
        // their gas just drifts along.
        let falling = gathered(&[
            star(0.52, 0.5, 1.0, (0.01, 0.0)),
            star(0.48, 0.5, 1.0, (0.03, 0.0)),
        ]);
        assert!(close(falling.turning, 0.0));
        assert!(close(falling.swirl((0.5, 0.53)).0, 0.02));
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
    fn a_body_left_out_no_longer_counts_for_the_middle() {
        let heavy = Body {
            at: (0.6, 0.5),
            mass: 3.0,
        };
        let light = Body {
            at: (0.2, 0.1),
            mass: 1.0,
        };
        let rest = middle(&[heavy, light]).without(heavy);
        assert!(close(rest.mass, 1.0));
        assert!(close(rest.at.0, 0.2) && close(rest.at.1, 0.1));
        assert_eq!(heavy.without(heavy).mass, 0.0);
        assert_eq!(light.without(heavy).mass, 0.0);
    }

    #[test]
    fn only_a_heavy_body_sinks_to_the_middle_of_its_cluster() {
        assert!(close(sinks(COMMON), 0.0) && close(sinks(HEFT), 0.0));
        assert!(close(sinks(4.0 * HEFT), 0.75) && sinks(200.0) < 1.0);
        let turning = Gathering {
            body: Body {
                at: (0.5, 0.5),
                mass: 100.0,
            },
            speed: (0.01, 0.0),
            radius: 0.05,
            turning: 1.0,
        };
        let at = (0.55, 0.5);
        let light = Body { at, mass: COMMON };
        let circling = turning.swirl(at);
        let settled = turning.settles(light, circling);
        assert!(close(settled.0, circling.0) && close(settled.1, circling.1));
        // One that gives up its way round falls in, and stays with the
        // cluster wherever that goes.
        let mut body = Body { at, mass: 50.0 };
        let mut speed = turning.swirl(at);
        let mut hub = turning;
        for _ in 0..200 {
            let tug = hub.well().tug(body.at, SHORTEST);
            let gas = swept(speed, hub.settles(body, speed), SHORTEST, THIN);
            speed = (speed.0 + tug.0 + gas.0, speed.1 + tug.1 + gas.1);
            (body.at, speed) = drift(body.at, speed, SHORTEST, 1.6);
            (hub.body.at, hub.speed) = drift(hub.body.at, hub.speed, SHORTEST, 1.6);
        }
        let far = span(body.at, hub.body.at);
        assert!(far < 0.2 * hub.radius, "it is still {far} away");
    }

    #[test]
    fn two_singularities_that_fall_towards_each_other_end_as_one() {
        for (mass, start) in [(3.0, 0.06), (10.0, 0.08), (60.0, 0.12)] {
            let body = |x: f64| Body { at: (x, 0.5), mass };
            let (mut one, mut other) = (body(0.8 - start), body(0.8 + start));
            // They do not head straight for each other.
            let aside = Well::of(other, (0.0, 0.0)).orbit(one.at).1.abs() * 0.15;
            let (mut fast, mut slow) = ((0.0, aside), (0.0, -aside));
            let mut met = None;
            for beat in 0..2000 {
                if spirals((one, fast), (other, slow)) {
                    met = Some(beat);
                    break;
                }
                let tug = Well::of(other, slow).tug(one.at, SHORTEST);
                let back = Well::of(one, fast).tug(other.at, SHORTEST);
                (one.at, fast) = drift(one.at, (fast.0 + tug.0, fast.1 + tug.1), SHORTEST, 1.6);
                (other.at, slow) =
                    drift(other.at, (slow.0 + back.0, slow.1 + back.1), SHORTEST, 1.6);
            }
            assert!(met.is_some_and(|beat| beat > 0), "{mass} suns: {met:?}");
        }
        // Two that only pass each other by at high speed do not.
        let light = |x: f64| Body {
            at: (x, 0.5),
            mass: 3.0,
        };
        assert!(!spirals(
            (light(0.8), (0.0, 0.0)),
            (light(0.81), (0.0, 0.2))
        ));
        assert!(close(spiral(0.0), SPIRAL) && spiral(500.0) > 1.5 * SPIRAL);
    }

    #[test]
    fn overlapping_clusters_that_hold_each_other_join() {
        let small = Gathering {
            body: Body {
                at: (0.5, 0.5),
                mass: 20.0,
            },
            speed: (0.0, 0.0),
            radius: 0.04,
            turning: 0.0,
        };
        let large = |far: f64, pace: f64| Well {
            body: Body {
                at: (0.5 + far, 0.5),
                mass: 200.0,
            },
            soft: 0.05,
            speed: (0.0, pace),
        };
        assert!(small.joins(&large(0.08, 0.0)) && !small.joins(&large(0.10, 0.0)));
        // One that is too fast goes on, unless it is right inside.
        assert!(!small.joins(&large(0.08, 0.2)) && small.joins(&large(0.04, 0.2)));
    }

    #[test]
    fn gas_takes_the_way_in_and_out_and_leaves_the_way_round() {
        // Half the stars go round one way and half the other.
        let cluster = Gathering {
            body: Body {
                at: (0.8, 0.5),
                mass: 200.0,
            },
            speed: (0.0, 0.0),
            radius: 0.03,
            turning: 0.0,
        };
        let at = (0.86, 0.5);
        let gas = cluster.settles(Body { at, mass: COMMON }, (0.03, 0.02));
        assert!(close(gas.0, 0.0) && close(gas.1, 0.02 * (1.0 - ALIKE)));
        // Friction makes its way rounder. It does not send it to the middle.
        let mut body = Body { at, mass: COMMON };
        let circling = cluster.well().orbit(at);
        let mut speed = (0.6 * circling.1, 0.9 * circling.1);
        let (mut least, mut most) = (f64::MAX, 0.0f64);
        for beat in 0..160 {
            let tug = cluster.well().tug(body.at, SHORTEST);
            let gas = swept(speed, cluster.settles(body, speed), SHORTEST, THIN);
            speed = (speed.0 + tug.0 + gas.0, speed.1 + tug.1 + gas.1);
            (body.at, speed) = drift(body.at, speed, SHORTEST, 1.6);
            if beat > 100 {
                let far = span(body.at, cluster.body.at);
                (least, most) = (least.min(far), most.max(far));
            }
        }
        assert!(least > 0.025, "it fell in to {least}");
        assert!(most / least < 1.5, "it still goes from {least} to {most}");
    }

    #[test]
    fn a_cluster_keeps_a_heavy_body_that_a_light_one_would_outrun() {
        let cluster = Gathering {
            body: Body {
                at: (0.5, 0.5),
                mass: 100.0,
            },
            speed: (0.0, 0.01),
            radius: 0.05,
            turning: 0.0,
        };
        let at = (0.55, 0.5);
        let (light, heavy) = (Body { at, mass: COMMON }, Body { at, mass: 20.0 });
        // The speed it takes to get away from there.
        let away = (2.0 * GRAVITY * 100.0 / 0.05f64.hypot(0.05)).sqrt();
        let past = |times: f64| (0.0, away.mul_add(times, 0.01));
        assert!(cluster.captures(light, past(0.9)) && !cluster.captures(light, past(1.1)));
        assert!(cluster.captures(heavy, past(1.1)) && cluster.captures(heavy, past(5.0)));
        assert!(!cluster.captures(heavy, past(20.0)));
    }

    #[test]
    fn a_heavier_singularity_gathers_stars_from_further_away() {
        assert!(close(huddle(0.0), HUDDLE) && close(huddle(COMMON), HUDDLE));
        assert!(close(huddle(8.0 * COMMON), 2.0 * HUDDLE));
        assert!(close(huddle(1.0e6), NEARBY));
    }

    #[test]
    fn a_singularity_is_tiny_and_tears_stars_apart_long_before_they_reach_it() {
        // Its size goes with its mass, and a new one is far smaller than
        // what counts as touching.
        assert!(close(horizon(30.0), 10.0 * horizon(3.0)));
        assert!(horizon(2.1) < TOUCH / 5.0 && close(horizon(-1.0), 0.0));
        // Eight times the mass of a star reaches twice as far.
        assert!(close(tears(4.0, 0.5), 2.0 * TOUCH));
        assert!(tears(40.0, 0.5) > tears(4.0, 0.5));
        assert!(tears(4.0, 0.1) > tears(4.0, 0.5));
        assert!(close(tears(0.2, 0.5), TOUCH));
        // Nothing crosses the horizon and gets away.
        assert!(tears(1000.0, 50.0) >= horizon(1000.0));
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
    fn a_body_drifts_by_its_own_speed_and_turns_back_at_the_edges() {
        let (at, speed) = drift((0.5, 0.5), (0.1, -0.05), 1.0, 1.6);
        assert!(close(at.0, 0.6) && close(at.1, 0.45));
        assert_eq!(speed, (0.1, -0.05));
        // Never past the swiftest drift.
        let (_, speed) = drift((0.5, 0.5), (0.0, 50.0), 1.0, 1.6);
        assert!(close(speed.0, 0.0) && close(speed.1, 0.2));
        // At an edge it stays inside and comes back slower.
        let (at, speed) = drift((1.59, 0.5), (0.2, 0.0), 1.0, 1.6);
        assert!(close(at.0, 1.6) && close(speed.0, -0.1));
        let (at, speed) = drift((0.5, 0.01), (0.0, -0.2), 1.0, 1.6);
        assert!(close(at.1, 0.0) && close(speed.1, 0.1));
        // No time, no change.
        assert_eq!(
            drift((0.5, 0.5), (0.1, 0.1), 0.0, 1.6),
            ((0.5, 0.5), (0.1, 0.1))
        );
    }

    #[test]
    fn gas_carries_a_star_along_at_its_own_speed() {
        let (star, gas) = ((0.03, 0.0), (0.01, 0.02));
        let push = swept(star, gas, 5.0, 10.0);
        let share = 1.0 - (-0.5f64).exp();
        assert!(close(push.0, -0.02 * share) && close(push.1, 0.02 * share));
        // In the end it moves with the gas, and then nothing changes.
        let push = swept(star, gas, 1e6, 10.0);
        assert!(close(star.0 + push.0, gas.0) && close(star.1 + push.1, gas.1));
        assert_eq!(swept(gas, gas, 5.0, 10.0), (0.0, 0.0));
        assert_eq!(swept(star, gas, 0.0, 10.0), (0.0, 0.0));
    }

    #[test]
    fn two_bodies_become_one_only_if_close_and_too_slow_to_part() {
        let one = |x: f64, speed: f64| {
            let body = Body {
                at: (x, 0.5),
                mass: 0.5,
            };
            (body, (0.0, speed))
        };
        let near = TOUCH * 0.8;
        let escape = (2.0 * GRAVITY / near.hypot(TOUCH)).sqrt();
        assert!(captures(
            one(0.5, 0.0),
            one(0.5 + near, escape * 0.99),
            TOUCH
        ));
        assert!(!captures(
            one(0.5, 0.0),
            one(0.5 + near, escape * 1.01),
            TOUCH
        ));
        // Two that drift along together are slow for each other.
        assert!(captures(one(0.5, 0.1), one(0.5 + near, 0.1), TOUCH));
        assert!(!captures(
            one(0.5, 0.0),
            one(TOUCH.mul_add(1.1, 0.5), 0.0),
            TOUCH
        ));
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

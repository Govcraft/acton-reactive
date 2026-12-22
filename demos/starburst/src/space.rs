//! Where things are, and how they pull on each other. Plain arithmetic on
//! points, so it is tested without a clock or an actor.
//!
//! The sky is as large as its stars need and has the shape of its screen. Lengths
//! are in that unit and speeds in units a second.

use crate::dice::Dice;
use crate::matter::Matter;
use crate::stellar::steps;
use core::f64::consts::TAU;
use core::hash::{BuildHasherDefault, Hasher};
use core::ops::Add;
use std::collections::HashMap;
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
pub const KICK: f64 = 0.02;

/// How far a free star drifts between two reports of where it is.
pub const STRIDE: f64 = 0.02;

/// How far a pull bends the way of a star before it says again where it
/// is, and the shortest it ever waits for that, in seconds.
const BEND: f64 = 0.002;
const SHORTEST: f64 = 0.1;

/// How far back and ahead two singularities look for the moment they are
/// closest, in seconds.
const GLANCE: f64 = 0.25;

/// How close to an edge of the sky the first gas begins to flow along it.
const SHORE: f64 = 0.15;

/// How much of the way its stars go round a cluster takes on from one
/// look at them to the next. The rest it keeps, as gas does that has gone
/// round for long.
const HABIT: f64 = 0.04;

/// How fast each of the waves in the first gas flows.
const CURRENT: f64 = 0.008;

/// The speed at which things go round in the halo of dark matter that
/// holds the sky together, well away from its middle.
const HALO: f64 = 0.045;

/// How far from the middle that pull is strongest, as a share of the way
/// to the edge.
const CORE: f64 = 1.0;

/// How much of its speed a body loses to the dark matter in a second at
/// most, in the middle of the sky, and how heavy one is that loses half of
/// that.
const DRAG: f64 = 0.2;
const BURDEN: f64 = 100.0;

/// How fast the first gas goes round in the halo, as a share of the speed
/// that would keep it from falling in.
const SPIN: f64 = 0.6;

/// How far the pull of one free star on another reaches.
pub const NEARBY: f64 = 0.065;

/// How far the supernova of a free star reaches.
pub const BLAST: f64 = 0.04;

/// The speed of light in this sky: nothing moves faster.
const LIGHT: f64 = 0.2;

/// How hard a mass pulls, for masses in suns, distances in sky heights
/// and time in seconds. It sets the pace of everything: a star goes
/// round a cluster of a few hundred in some ten seconds.
pub const GRAVITY: f64 = 6.0e-7;

/// How many seconds a body far heavier than the stars around it takes to
/// lose most of its speed to them.
const WAKE: f64 = 10.0;

/// A body with one part in this many of the mass of its cluster is
/// slowed as much as any.
const CLUMP: f64 = 10.0;

/// How many of the bodies that pull on a star it follows one by one.
const CLOSE: usize = 4;

/// How far a star goes round the hardest pull, in radians, before it
/// works out anew which way it is pulled.
const TURN: f64 = 0.12;

/// Two bodies closer than this become one if they are too slow to get
/// away from each other.
pub const TOUCH: f64 = 0.25 * GRAIN;

/// Two stars whose ways cross this closely run right into each other and
/// become one however fast they are.
pub const HIT: f64 = 0.2 * GRAIN;

/// Two singularities closer than this that cannot get away from each other
/// become one.
pub const SPIRAL: f64 = 3.0 * GRAIN;

/// The mass of a common star, in suns.
pub const COMMON: f64 = 0.4;

/// From this mass on a body sinks to the middle of its cluster.
const HEFT: f64 = 2.0;

/// How close the pull of a star stops growing.
pub const SOFT: f64 = 0.27 * GRAIN;

/// The least a cluster counts as across, however tightly its stars sit.
pub const TIGHT: f64 = 2.0 * GRAIN;

/// The distance between two places.
pub fn span(a: Point, b: Point) -> f64 {
    length(plus(a, scaled(b, -1.0)))
}

/// How long a way is, or how fast a speed.
pub fn length(way: Point) -> f64 {
    dot(way, way).sqrt()
}

// Gravity is worked out many thousands of times a second. In a browser
// `hypot` and `mul_add` are not instructions but slow functions, so what
// runs that often is made of these.
pub fn plus(one: Point, other: Point) -> Point {
    (one.0 + other.0, one.1 + other.1)
}

pub fn scaled(one: Point, times: f64) -> Point {
    (one.0 * times, one.1 * times)
}

fn dot(one: Point, other: Point) -> f64 {
    let (x, y) = (one.0 * other.0, one.1 * other.1);
    x + y
}

/// How many stars a new sky has to a square of one unit. That leaves
/// about three grains between a star and the next.
const DENSITY: f64 = 3200.0;

/// How large a sky is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    /// From its left to its right edge.
    pub wide: f64,
    /// From its top to its bottom edge.
    pub tall: f64,
}

impl Default for Extent {
    fn default() -> Self {
        Self {
            wide: 1.0,
            tall: 1.0,
        }
    }
}

impl Extent {
    /// The sky that `stars` stars begin in, `shape` times as wide as it
    /// is high. Twice the stars take twice the room: they are as far
    /// apart as those of any other sky, and there is more to see.
    pub fn of(stars: u32, shape: f64) -> Self {
        let shape = shape.max(0.01);
        let tall = (f64::from(stars.max(1)) / DENSITY / shape).sqrt();
        Self {
            wide: tall * shape,
            tall,
        }
    }

    /// Anywhere in it.
    pub fn anywhere(self, dice: &mut Dice) -> Point {
        (dice.roll() * self.wide, dice.roll() * self.tall)
    }
}

/// Scatters `count` points evenly over a sky: one to a square of a grid,
/// anywhere in its square.
pub fn scatter(count: u32, sky: Extent, dice: &mut Dice) -> Vec<Point> {
    let (wide, tall) = (sky.wide.max(0.01), sky.tall.max(0.01));
    // The side of a square that fits `count` squares into the sky.
    let side = (wide * tall / f64::from(count.max(1))).sqrt();
    let across = steps(wide / side + 0.5, 16).max(1);
    let down = count.div_ceil(across);
    let (step_x, step_y) = (wide / f64::from(across), tall / f64::from(down.max(1)));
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
    let way = plus(to, scaled(from, -1.0));
    let square = (dot(way, way) + dot((soft, 0.0), (soft, 0.0))).max(1e-12);
    scaled(way, mass.max(0.0) / (square * square.sqrt()))
}

/// The speed a supernova at `from` gives a body at `to`: straight away
/// from it, by the share of its force that reaches that far.
pub fn shove(from: Point, to: Point, strength: f64) -> Point {
    let way = plus(to, scaled(from, -1.0));
    let far = length(way);
    if far <= 0.0 {
        return (0.0, 0.0);
    }
    scaled(way, KICK * strength.clamp(0.0, 1.0) / far)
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
    ///
    /// Nothing goes round a singularity within its horizon, so of a heavy
    /// one nearly all of the pull is there right down to it.
    pub fn of(body: Body, speed: Point) -> Self {
        Self::spread(body, speed, SOFT)
    }

    /// The same for something this wide, whose pull stops growing there
    /// at the latest.
    fn spread(body: Body, speed: Point, least: f64) -> Self {
        let steady = 2.0 * SHORTEST * SHORTEST * GRAVITY * body.mass.max(0.0);
        let dark = horizon(body.mass);
        // That is nothing for a common star, nor for most clusters.
        let soft = if steady > least * least * least || dark > 2.0 * least {
            let wide = steady.cbrt();
            let left = dot((wide, 0.0), (wide, 0.0)) - dot((dark, 0.0), (dark, 0.0));
            left.max(dark * dark / 4.0).sqrt().max(least)
        } else {
            least
        };
        Self { body, soft, speed }
    }

    /// Its gravitational field at a place: which way a body there is
    /// pulled and how hard, before [`GRAVITY`] is applied.
    pub fn field(self, at: Point) -> Point {
        pull(at, self.body.at, self.body.mass, self.soft)
    }

    /// How much a body at this place changes its speed in a second, with
    /// the pull of this one added to that of others.
    pub fn adds(self, sum: Point, at: Point) -> Point {
        plus(sum, scaled(self.field(at), GRAVITY))
    }

    /// The same some `seconds` later: it has moved on by its own speed.
    #[must_use]
    pub fn later(self, seconds: f64) -> Self {
        let at = plus(self.body.at, scaled(self.speed, seconds));
        Self {
            body: Body { at, ..self.body },
            ..self
        }
    }

    /// Whether a body at this place and speed is too slow to get away
    /// from it for good.
    pub fn holds(self, at: Point, speed: Point) -> bool {
        let way = plus(speed, scaled(self.speed, -1.0));
        let far = length((span(at, self.body.at), self.soft)).max(1e-9);
        dot(way, way) / 2.0 < GRAVITY * self.body.mass.max(0.0) / far
    }

    /// The speed at which a body at this place goes round it in a circle,
    /// anticlockwise.
    pub fn orbit(self, at: Point) -> Point {
        let from = plus(at, scaled(self.body.at, -1.0));
        let far = length(from);
        if far <= 0.0 {
            return self.speed;
        }
        let soft = length((far, self.soft));
        let pace = (GRAVITY * self.body.mass.max(0.0) * far * far / (soft * soft * soft)).sqrt();
        plus(self.speed, scaled((-from.1, from.0), pace / far))
    }
}

/// The Schwarzschild radius of this mass, `2 G M / c²`.
///
/// Closer to a singularity than this it takes more than the speed of
/// light to get away, so nothing does. It grows with the mass itself: one
/// of twice the suns is twice as wide.
pub fn horizon(weight: f64) -> f64 {
    2.0 * GRAVITY * weight.max(0.0) / (LIGHT * LIGHT)
}

/// How wide a star of this mass is, as a share of the sun. That is how
/// wide stars really are for as long as they burn hydrogen.
pub fn width(mass: f64) -> f64 {
    let mass = mass.max(1e-3);
    mass.powf(if mass < 1.0 { 0.8 } else { 0.57 })
}

/// How close to a singularity its pull tears a star of this mass apart
/// and takes it in, however fast that is. It is far more than its size,
/// and further out for a wide star than for a small one.
pub fn tears(weight: f64, mass: f64) -> f64 {
    let times = weight.max(0.0) / mass.max(1e-3);
    horizon(weight).max(TOUCH * width(mass) * times.cbrt().max(1.0))
}

/// When two bodies are closest within the next `ahead` seconds, each at
/// its own place and speed, and how far apart they are then.
pub fn approach(one: (Point, Point), other: (Point, Point), ahead: f64) -> (f64, f64) {
    let apart = plus(other.0, scaled(one.0, -1.0));
    let way = plus(other.1, scaled(one.1, -1.0));
    let when = (-dot(apart, way) / dot(way, way).max(1e-12)).clamp(0.0, ahead.max(0.0));
    let then = plus(apart, scaled(way, when));
    (when, dot(then, then).sqrt())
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
/// they are one: so close that they would whirl round each other within
/// a glance.
pub fn spiral(weight: f64) -> f64 {
    let whirl = 2.0 * GLANCE * GLANCE * GRAVITY * weight.max(0.0);
    whirl.cbrt().max(SPIRAL).max(horizon(weight))
}

/// Whether two singularities end as one.
///
/// Two that fall towards each other are just fast enough to get away
/// again. But they stir up space itself as they pass, and that takes the
/// speed from them. What counts is how close they come in the shortest
/// time between two reports, or one could slip past the other unseen.
pub fn spirals(one: (Body, Point), other: (Body, Point)) -> bool {
    let reach = spiral(one.0.mass + other.0.mass);
    let way = plus(other.1, scaled(one.1, -1.0));
    let apart = plus(other.0.at, scaled(one.0.at, -1.0));
    let when = (-dot(apart, way) / dot(way, way).max(1e-12)).clamp(-GLANCE, GLANCE);
    let closest = Body {
        at: plus(other.0.at, scaled(way, when)),
        ..other.0
    };
    let slowed = scaled(way, 0.5);
    captures((one.0, (0.0, 0.0)), (closest, slowed), reach)
}

/// Everything that pulls on a star, as it was last told.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pulls {
    /// What is far off or light changes its speed by this much in a
    /// second. That is much the same all the way to the next beat.
    pub steady: Point,
    /// What pulls the hardest. A star that passes it by has to know at
    /// every moment where it is.
    pub wells: Vec<Well>,
    /// The bodies close by that said themselves how they pull, each by
    /// its number.
    pub close: Vec<(u32, Well)>,
}

impl Pulls {
    /// What these make up together for a star at this place.
    pub fn of(at: Point, wells: Vec<Well>) -> Self {
        Self::along(at, (0.0, 0.0), 0.0, wells)
    }

    /// What these make up together for a star on its way from this place
    /// for the next `ahead` seconds. What it passes closely counts as
    /// close, however far off that still is.
    pub fn along(at: Point, speed: Point, ahead: f64, wells: Vec<Well>) -> Self {
        let mut by_strength: Vec<(f64, Well)> = wells
            .into_iter()
            .map(|well| {
                let (_, far) = approach((at, speed), (well.body.at, well.speed), ahead);
                let room = dot((far, well.soft), (far, well.soft)).max(1e-12);
                (well.body.mass / room, well)
            })
            .collect();
        let far = if by_strength.len() > CLOSE {
            by_strength.select_nth_unstable_by(CLOSE, |(a, _), (b, _)| b.total_cmp(a));
            by_strength.split_off(CLOSE)
        } else {
            Vec::new()
        };
        Self {
            steady: far
                .iter()
                .fold((0.0, 0.0), |sum, (_, well)| well.adds(sum, at)),
            wells: by_strength.into_iter().map(|(_, well)| well).collect(),
            close: Vec::new(),
        }
    }

    /// Takes over what a region says pulls on a star. Of the bodies that
    /// say so themselves only those it `names` still count. One that has
    /// not said so yet pulls the way the region says until it does.
    pub fn renew(&mut self, news: Self, names: &[(u32, Well)]) {
        (self.steady, self.wells) = (news.steady, news.wells);
        let told = std::mem::take(&mut self.close);
        self.close.extend(names.iter().map(|(star, well)| {
            let own = told.iter().find(|(other, _)| other == star);
            own.map_or((*star, *well), |own| *own)
        }));
    }

    /// Takes in how a body close by pulls now.
    pub fn hear(&mut self, star: u32, well: Well) {
        self.close.retain(|(other, _)| *other != star);
        self.close.push((star, well));
    }

    /// Moves everything in it on by `seconds`.
    pub fn pass(&mut self, seconds: f64) {
        let close = self.close.iter_mut().map(|(_, well)| well);
        for well in self.wells.iter_mut().chain(close) {
            *well = well.later(seconds);
        }
    }

    fn each(&self) -> impl Iterator<Item = &Well> {
        self.wells
            .iter()
            .chain(self.close.iter().map(|(_, well)| well))
    }

    /// How much a star at this place changes its speed in a second, some
    /// `seconds` from now.
    fn bend(&self, at: Point, seconds: f64) -> Point {
        self.each()
            .fold(self.steady, |sum, well| well.later(seconds).adds(sum, at))
    }

    /// How long a star at this place may go before the pull on it is
    /// another one.
    fn pace(&self, at: Point) -> f64 {
        let quickest = self
            .each()
            .map(|well| {
                let way = plus(at, scaled(well.body.at, -1.0));
                let square = (dot(way, way) + dot((well.soft, 0.0), (well.soft, 0.0))).max(1e-12);
                GRAVITY * well.body.mass.max(0.0) / (square * square.sqrt())
            })
            .fold(0.0, f64::max);
        (TURN / quickest.sqrt().max(1e-9)).clamp(0.01, 0.1)
    }
}

/// How the expansion of space carries a body away from the others, given
/// all the mass that pulls on it in a sky `wide` wide.
///
/// The real sky does not fall together into one heap, because it expands.
/// Mass spread evenly over it moves nobody anywhere, and only where there
/// is more than elsewhere do things fall together. A sky with edges has a
/// middle though, towards which everything in it would pull. This is
/// what the same mass, spread evenly, would pull there, the other way. It
/// fades close to the edges, so that nothing is pressed against them.
pub fn apart(at: Point, sky: Extent, mass: f64) -> Point {
    let half = (sky.wide.max(0.01) / 2.0, sky.tall.max(0.01) / 2.0);
    let push = GRAVITY * mass.max(0.0) / dot(half, half).sqrt();
    let along = |at: f64, half: f64| {
        let off = ((at - half) / half).clamp(-1.0, 1.0);
        push / half * off * (1.0 - off.powi(6))
    };
    (along(at.0, half.0), along(at.1, half.1))
}

/// Where a place is in the halo: how far off its middle each way, in
/// lengths of its core, and how long those are.
fn depth(at: Point, sky: Extent) -> (Point, Point) {
    let core = (
        CORE * sky.wide.max(0.01) / 2.0,
        CORE * sky.tall.max(0.01) / 2.0,
    );
    let off = |at: f64, side: f64, core: f64| (at - side / 2.0) / core;
    let off = (off(at.0, sky.wide, core.0), off(at.1, sky.tall, core.1));
    (off, core)
}

/// How the dark matter in the sky pulls on a body at this place.
///
/// Nobody sees it, and it takes no part in anything else. Like the halo
/// round a real galaxy it is far wider than the stars in it, so it pulls
/// gently and towards the middle of the sky. What flies off comes back
/// before it reaches the edge.
pub fn halo(at: Point, sky: Extent) -> Point {
    let (off, core) = depth(at, sky);
    let pull = -HALO * HALO / (1.0 + dot(off, off));
    (pull * off.0 / core.0, pull * off.1 / core.1)
}

/// How much the dark matter slows a body that moves through it in a second.
///
/// It gathers behind a heavy body that passes and pulls it back. A star
/// hardly notices. A singularity of hundreds of suns gives up its speed and
/// sinks to the middle, as the heaviest one of a real galaxy does.
pub fn drag(body: Body, speed: Point, sky: Extent) -> Point {
    let (off, _) = depth(body.at, sky);
    let mass = body.mass.max(0.0);
    scaled(
        speed,
        -DRAG * mass / (mass + BURDEN) / (1.0 + dot(off, off)),
    )
}

/// Where a star is after some time, how fast it moves, and how much that
/// changes in a second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flight {
    /// Where it is.
    pub at: Point,
    /// How fast it moves.
    pub speed: Point,
    /// How much its speed changes in a second.
    pub bend: Point,
}

/// The way a star takes for `seconds` through everything that pulls on it.
///
/// Nothing but these pulls changes its speed, so it keeps its energy and
/// goes round and round. It takes steps short enough for its orbit, half
/// of each pull before and half of it after every move.
pub fn fly(at: Point, speed: Point, pulls: &Pulls, seconds: f64, sky: Extent) -> Flight {
    let seconds = seconds.clamp(0.0, 2.0);
    let halfway = |speed: Point, bend: Point, step: f64| plus(speed, scaled(bend, step / 2.0));
    let mut flight = Flight {
        at,
        speed,
        bend: pulls.bend(at, 0.0),
    };
    let mut gone = 0.0;
    // No step is shorter than a hundredth of a second, so these are enough
    // for the longest flight.
    for _ in 0..=200 {
        let left = seconds - gone;
        if left < 1e-9 {
            break;
        }
        // What counts is the pull halfway. Judged by where a step begins,
        // the way in and the way out would differ, and energy with them.
        let half = pulls.pace(flight.at) / 2.0;
        let midway = plus(flight.at, scaled(flight.speed, half));
        let step = pulls.pace(midway).min(left);
        gone += step;
        let pulled = halfway(flight.speed, flight.bend, step);
        let (at, speed) = drift(flight.at, pulled, step, sky);
        let bend = pulls.bend(at, gone);
        flight = Flight {
            at,
            speed: halfway(speed, bend, step),
            bend,
        };
    }
    flight
}

/// How long a star waits before it says again where it is.
///
/// That is its usual beat, or less when it is fast enough to get far in
/// that time or is pulled hard enough to change its course. `pull` is how
/// much its speed changes in a second.
pub fn stride(usual: Duration, speed: Point, pull: f64) -> Duration {
    let pace = length(speed);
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
pub struct Currents {
    waves: Vec<(Point, f64)>,
    sky: Extent,
}

impl Currents {
    /// Currents as the dice fall: waves that cross the sky every way.
    pub fn new(sky: Extent, dice: &mut Dice) -> Self {
        let waves = (0..8).map(|_| {
            let length = 0.4f64.mul_add(dice.roll(), 0.2);
            let (sin, cos) = (TAU * dice.roll()).sin_cos();
            let turns = TAU / length;
            ((turns * cos, turns * sin), TAU * dice.roll())
        });
        Self {
            waves: waves.collect(),
            sky,
        }
    }

    /// How fast the gas flows at this place, and which way: all of it
    /// slowly round the middle of the halo, and here and there its own
    /// way.
    pub fn at(&self, place: Point) -> Point {
        let (off, _) = depth(place, self.sky);
        let whirl = SPIN * HALO / (1.0 + dot(off, off)).sqrt();
        let round = (-off.1 * whirl, off.0 * whirl);
        let (x, y) = self.waves.iter().fold(round, |(x, y), (wave, phase)| {
            let height = wave.0.mul_add(place.0, wave.1.mul_add(place.1, *phase));
            let flow = CURRENT * height.cos() / wave.0.hypot(wave.1).max(1e-9);
            // It flows along the crests, so it never piles up.
            (wave.1.mul_add(flow, x), wave.0.mul_add(-flow, y))
        });
        // None of it comes from beyond the edge or goes there.
        let shore = |at: f64, side: f64| (at.min(side - at) / SHORE).clamp(0.0, 1.0);
        (
            x * shore(place.0, self.sky.wide),
            y * shore(place.1, self.sky.tall),
        )
    }
}

/// Where a body is and how fast it drifts after `seconds` in which
/// nothing pulled on it. It never exceeds the swiftest drift, and turns
/// back at the edges of the sky.
pub fn drift(at: Point, speed: Point, seconds: f64, sky: Extent) -> (Point, Point) {
    let seconds = seconds.clamp(0.0, 2.0);
    let pace = dot(speed, speed).sqrt();
    let speed = scaled(speed, LIGHT / pace.max(LIGHT));
    let (mut vx, mut vy) = speed;
    let (mut x, mut y) = plus(at, scaled(speed, seconds));
    if x < 0.0 || x > sky.wide {
        (x, vx) = (x.clamp(0.0, sky.wide), -vx);
    }
    if y < 0.0 || y > sky.tall {
        (y, vy) = (y.clamp(0.0, sky.tall), -vy);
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
        let whole = scaled(self.at, self.mass / mass);
        Self {
            at: plus(whole, scaled(other.at, -other.mass / mass)),
            mass,
        }
    }
}

/// Spreads whole numbers over a table.
///
/// The numbers of stars, clusters and squares come from here and not from
/// outside, so nobody can pick ones that all land in the same spot, and one
/// multiplication is enough.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spread(u64);

impl Hasher for Spread {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u32(u32::from(*byte));
        }
    }

    fn write_u32(&mut self, number: u32) {
        let mixed = (self.0 ^ u64::from(number)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = mixed ^ mixed >> 32;
    }
}

/// Things that are looked up by their number.
pub type Numbered<T> = HashMap<u32, T, BuildHasherDefault<Spread>>;

/// What is known of each star, by where it last said it was. Finding the
/// ones near a place does not mean looking at all of them.
#[derive(Clone, Debug)]
pub struct Swarm<T> {
    // The square each star is in, and which of the stars there it is.
    stars: Numbered<(u32, usize)>,
    squares: Numbered<Vec<Spotted<T>>>,
}

/// A star in a square, where it is, and what it said.
#[derive(Clone, Copy, Debug)]
struct Spotted<T> {
    star: u32,
    at: Point,
    known: T,
}

impl<T> Default for Swarm<T> {
    fn default() -> Self {
        Self {
            stars: Numbered::default(),
            squares: Numbered::default(),
        }
    }
}

/// How wide the squares are that the stars are sorted into.
const SQUARE: f64 = 0.03;

/// The column and the row of the square this place is in.
fn square(at: Point) -> (u32, u32) {
    // The largest whole number that is not above a positive float.
    let whole = |length: f64| steps(length / SQUARE - 0.5, 16);
    (whole(at.0), whole(at.1))
}

/// One number for a square.
const fn numbered(col: u32, row: u32) -> u32 {
    col << 16 | row
}

impl<T: Copy> Swarm<T> {
    /// The number of stars.
    pub fn len(&self) -> usize {
        self.stars.len()
    }

    /// Whether there is no star.
    pub fn is_empty(&self) -> bool {
        self.stars.is_empty()
    }

    /// What this star last said.
    pub fn get(&self, star: u32) -> Option<T> {
        let (square, nth) = self.stars.get(&star)?;
        let spotted = self.squares.get(square)?.get(*nth)?;
        Some(spotted.known)
    }

    /// Every star, with what it last said, in no order.
    pub fn each(&self) -> impl Iterator<Item = (u32, T)> + '_ {
        let stars = self.squares.values().flatten();
        stars.map(|spotted| (spotted.star, spotted.known))
    }

    /// Notes where a star is now, and what it says.
    pub fn place(&mut self, star: u32, at: Point, known: T) {
        let (col, row) = square(at);
        let key = numbered(col, row);
        let now = Spotted { star, at, known };
        // Mostly it is still in the square it was in.
        if let Some((_, nth)) = self.stars.get(&star).filter(|(was, _)| *was == key) {
            let inside = self.squares.get_mut(&key);
            if let Some(spotted) = inside.and_then(|inside| inside.get_mut(*nth)) {
                *spotted = now;
                return;
            }
        }
        self.remove(star);
        let inside = self.squares.entry(key).or_default();
        self.stars.insert(star, (key, inside.len()));
        inside.push(now);
    }

    /// Forgets a star.
    pub fn remove(&mut self, star: u32) {
        let Some((key, nth)) = self.stars.remove(&star) else {
            return;
        };
        let Some(inside) = self.squares.get_mut(&key) else {
            return;
        };
        inside.swap_remove(nth);
        // The last one there has taken its place.
        if let Some(moved) = inside.get(nth) {
            self.stars.insert(moved.star, (key, nth));
        }
        if inside.is_empty() {
            self.squares.remove(&key);
        }
    }

    /// Shows `each` star within `radius` of a place, in no order.
    pub fn near(&self, at: Point, radius: f64, mut each: impl FnMut(u32, &T)) {
        let (left, top) = square(plus(at, (-radius, -radius)));
        let (right, bottom) = square(plus(at, (radius, radius)));
        let most = radius * radius;
        for col in left..=right {
            for row in top..=bottom {
                let Some(inside) = self.squares.get(&numbered(col, row)) else {
                    continue;
                };
                for spotted in inside {
                    let way = plus(spotted.at, scaled(at, -1.0));
                    if dot(way, way) <= most {
                        each(spotted.star, &spotted.known);
                    }
                }
            }
        }
    }
}

/// How many times its own width a part of the sky has to be away before
/// everything in it pulls as one mass.
const OPEN: f64 = 2.0;

/// Masses sorted by where they are, so that the pull of a great many adds
/// up quickly.
///
/// The sky is halved again and again until each part holds a single mass.
/// Seen from far away a whole part pulls as one. That is how Barnes and
/// Hut add up galaxies.
#[derive(Clone, Debug)]
pub struct Masses<T> {
    // Each part is followed by all the parts inside it.
    parts: Vec<Part<T>>,
}

/// A part of the sky with masses in it.
#[derive(Clone, Copy, Debug)]
struct Part<T> {
    // All of its mass as one, and its corners.
    whole: Well,
    low: Point,
    high: Point,
    // Where the first part begins that is not inside this one.
    past: usize,
    // What the mass is, if there is only one.
    one: Option<T>,
}

impl<T> Default for Masses<T> {
    fn default() -> Self {
        Self { parts: Vec::new() }
    }
}

impl<T: Copy> Part<T> {
    fn holds(&self, at: Point) -> bool {
        let inside = |at: f64, low: f64, high: f64| (low..=high).contains(&at);
        inside(at.0, self.low.0, self.high.0) && inside(at.1, self.low.1, self.high.1)
    }

    /// Whether it is so far from a place that it pulls there as one.
    fn distant(&self, at: Point) -> bool {
        let across = plus(self.high, scaled(self.low, -1.0));
        let room = OPEN * across.0.max(across.1);
        let way = plus(self.whole.body.at, scaled(at, -1.0));
        dot(way, way) > room * room
    }

    /// Sorts some masses into `parts`, halving the longer side.
    fn sort(masses: &mut [(Well, T)], parts: &mut Vec<Self>) {
        let Some((first, others)) = masses.split_first() else {
            return;
        };
        let at = first.0.body.at;
        let mut part = Self {
            whole: first.0,
            low: at,
            high: at,
            past: parts.len() + 1,
            one: Some(first.1),
        };
        if others.is_empty() {
            parts.push(part);
            return;
        }
        for (well, _) in others {
            let at = well.body.at;
            part.low = (part.low.0.min(at.0), part.low.1.min(at.1));
            part.high = (part.high.0.max(at.0), part.high.1.max(at.1));
        }
        let bodies: Vec<Body> = masses.iter().map(|(well, _)| well.body).collect();
        part.whole = Well {
            body: middle(&bodies),
            ..Well::default()
        };
        part.one = None;
        let here = parts.len();
        parts.push(part);
        let across = plus(part.high, scaled(part.low, -1.0));
        let along = |(well, _): &(Well, T)| {
            if across.0 > across.1 {
                well.body.at.0
            } else {
                well.body.at.1
            }
        };
        let half = masses.len() / 2;
        masses.select_nth_unstable_by(half, |a, b| along(a).total_cmp(&along(b)));
        let (left, right) = masses.split_at_mut(half);
        Self::sort(left, parts);
        Self::sort(right, parts);
        let end = parts.len();
        if let Some(whole) = parts.get_mut(here) {
            whole.past = end;
        }
    }
}

impl<T: Copy> Masses<T> {
    /// Sorts masses, each with what it is.
    pub fn new(mut masses: Vec<(Well, T)>) -> Self {
        let mut parts = Vec::with_capacity(2 * masses.len());
        Part::sort(&mut masses, &mut parts);
        Self { parts }
    }

    /// All of them together.
    pub fn mass(&self) -> f64 {
        self.parts.first().map_or(0.0, |all| all.whole.body.mass)
    }

    /// Each of them, with what it is.
    pub fn each(&self) -> impl Iterator<Item = (Well, T)> + '_ {
        let parts = self.parts.iter();
        parts.filter_map(|part| Some((part.whole, part.one?)))
    }

    /// Shows everything that pulls at a place, and all of it once: a mass
    /// with what it is, or a distant part of the sky as one mass. The one
    /// at the place `known` is never part of another.
    pub fn seen(&self, at: Point, known: Option<Point>, mut see: impl FnMut(Well, Option<T>)) {
        let mut next = 0;
        while let Some(part) = self.parts.get(next) {
            let whole = part.distant(at) && !known.is_some_and(|known| part.holds(known));
            if part.one.is_some() || whole {
                see(part.whole, part.one);
                next = part.past;
            } else {
                next += 1;
            }
        }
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
    let at = bodies.iter().fold((0.0, 0.0), |sum, body| {
        plus(sum, scaled(body.at, weigh(body)))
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
    pub fn well(&self) -> Well {
        Well::spread(self.body, self.speed, self.radius.max(SOFT))
    }

    /// The same cluster some `seconds` later: it has drifted on.
    #[must_use]
    pub fn later(self, seconds: f64) -> Self {
        let at = plus(self.body.at, scaled(self.speed, seconds));
        Self {
            body: Body { at, ..self.body },
            ..self
        }
    }

    /// The same cluster a little after it was `before`.
    ///
    /// Which way it turns changes slowly. When about as many of its stars
    /// go one way as the other, chance would turn it round again and again,
    /// and what forms in it would never go round together.
    #[must_use]
    pub fn after(self, before: Self) -> Self {
        Self {
            turning: HABIT.mul_add(self.turning - before.turning, before.turning),
            ..self
        }
    }

    /// How fast the gas among its stars moves at a place, given what
    /// pulls there: with the cluster, and round its middle the way most of
    /// the stars go. Gas that did not go round would have fallen in long
    /// ago. The more mass a singularity in the middle holds, the faster
    /// the gas close to it goes round.
    pub fn swirl(&self, at: Point, wells: &[Well]) -> Point {
        let from = plus(at, scaled(self.body.at, -1.0));
        let far = dot(from, from).sqrt().max(1e-9);
        let bend = wells
            .iter()
            .fold((0.0, 0.0), |sum, well| well.adds(sum, at));
        // The pull that a circle of this size takes at that speed.
        let pace = (-dot(bend, from)).max(0.0).sqrt().copysign(self.turning) / far;
        plus(self.speed, scaled((-from.1, from.0), pace))
    }

    /// How fast the stars at a place move, taken together. That is less
    /// than it takes for a circle as long as some go the other way.
    fn stream(&self, at: Point) -> Point {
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

    /// How much the lighter stars slow a body among them in a second.
    ///
    /// They fall together behind it as it passes and pull it back, until
    /// it moves along with them. So one that goes round with the others
    /// keeps going round. It is nothing for a star like the others, and
    /// more the more of the cluster the body makes up: a singularity of
    /// many suns loses its speed to them and sinks to the middle.
    pub fn wake(&self, body: Body, speed: Point) -> Point {
        let share = (CLUMP * body.mass / self.body.mass.max(1e-9)).min(1.0);
        let apart = plus(self.stream(body.at), scaled(speed, -1.0));
        scaled(apart, sinks(body.mass) * share / WAKE)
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
    let speed = stars.iter().fold((0.0, 0.0), |sum, (part, speed)| {
        plus(sum, scaled(*speed, share(part)))
    });
    let from = |at: Point| plus(at, scaled(body.at, -1.0));
    let spread: f64 = stars
        .iter()
        .map(|(part, _)| dot(from(part.at), from(part.at)))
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
        let ((x, y), way) = (from(part.at), plus(pace, scaled(speed, -1.0)));
        share(part) * dot((x, -y), (way.1, way.0))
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
    /// How far a red giant is on its way to its end, from 0 to 1.
    pub swell: f64,
    /// The hydrogen it has burned since it formed.
    pub ash: f64,
}

impl Bulk {
    /// How hard it pulls: by the mass it has and the mass it had.
    pub fn weight(&self) -> f64 {
        self.matter.mass() + self.ghost
    }
}

/// A place or a speed between two, this share of the way to the second.
fn between(one: Point, other: Point, share: f64) -> Point {
    let way = plus(other, scaled(one, -1.0));
    plus(one, scaled(way, share))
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
            swell: between((self.swell, 0.0), (other.swell, 0.0), mixed).0,
            ash: self.ash + other.ash,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apart, approach, captures, dot, drag, drift, fly, force, gathered, halo, horizon, huddle,
        middle, plus, pull, scaled, scatter, shove, sinks, span, spiral, spirals, stride, tears,
        width, Body, Bulk, Currents, Dice, Duration, Extent, Flight, Gathering, Masses, Matter,
        Point, Pulls, Swarm, Well, BLAST, CLOSE, COMMON, DENSITY, GRAVITY, HEFT, HUDDLE, KICK,
        LIGHT, NEARBY, SHORTEST, SOFT, SPIRAL, SQUARE, TIGHT, TOUCH,
    };
    use crate::stellar::steps;

    const SKY: Extent = Extent {
        wide: 1.6,
        tall: 1.0,
    };

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 1e-9
    }

    #[test]
    fn expansion_makes_up_for_the_pull_of_a_sky_filled_evenly() {
        let across = 160;
        let each = 2000.0 / f64::from(across * 100);
        let pulled = |at: Point| {
            (0..across * 100).fold((0.0, 0.0), |sum, one| {
                let place = (
                    (f64::from(one % across) + 0.5) / 100.0,
                    (f64::from(one / across) + 0.5) / 100.0,
                );
                plus(sum, scaled(pull(at, place, each, 0.01), GRAVITY))
            })
        };
        for at in [(0.95, 0.5), (0.8, 0.6), (0.65, 0.42)] {
            let (pulled, pushed) = (pulled(at), apart(at, SKY, 2000.0));
            let left = plus(pulled, pushed);
            let share = (dot(left, left) / dot(pulled, pulled)).sqrt();
            assert!(share < 0.2, "{share} of the pull is left at {at:?}");
        }
        // It presses nothing against the edges, and moves nothing in the
        // very middle.
        for still in [(0.8, 0.5), (0.0, 0.5), (1.6, 0.5), (0.8, 0.0), (0.8, 1.0)] {
            let push = apart(still, SKY, 2000.0);
            assert!(dot(push, push) < 1e-20, "{push:?} at {still:?}");
        }
    }

    #[test]
    fn scattered_points_cover_the_sky_evenly() {
        let mut dice = Dice::new(5);
        let points = scatter(2400, SKY, &mut dice);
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
        assert_eq!(scatter(0, SKY, &mut dice), []);
        assert_eq!(scatter(1, SKY, &mut dice).len(), 1);
    }

    #[test]
    fn more_stars_get_more_room_and_not_less_of_it_each() {
        let room = |sky: Extent| sky.wide * sky.tall;
        let (some, more) = (Extent::of(3000, 1.6), Extent::of(12_000, 1.6));
        assert!((room(more) / room(some) - 4.0).abs() < 1e-9);
        assert!((more.wide / more.tall - 1.6).abs() < 1e-9);
        assert!((3000.0 / room(some) - DENSITY).abs() < 1e-6);
        // They begin everywhere in it.
        let points = scatter(12_000, more, &mut Dice::new(5));
        assert!(points
            .iter()
            .any(|(x, y)| *x > 0.95 * more.wide && *y > 0.95 * more.tall));
        assert!(points
            .iter()
            .all(|(x, y)| *x <= more.wide && *y <= more.tall));
        // Even a sky for nobody is there.
        assert!(room(Extent::of(0, 0.0)) > 0.0);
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
    fn a_star_follows_the_hardest_pulls_and_adds_up_the_rest() {
        let at = (0.8, 0.5);
        let wells: Vec<Well> = (1..=9u32)
            .map(|nth| well(f64::from(nth).mul_add(0.05, 0.8), 0.5, 10.0))
            .collect();
        let pulls = Pulls::of(at, wells.iter().rev().copied().collect());
        assert_eq!(pulls.wells.len(), CLOSE);
        assert!(wells[..CLOSE].iter().all(|near| pulls.wells.contains(near)));
        // None is lost.
        let all: f64 = wells.iter().map(|well| well.field(at).0 * GRAVITY).sum();
        assert!(close(pulls.bend(at, 0.0).0, all) && pulls.steady.0 > 0.0);
        assert_eq!(Pulls::of(at, Vec::new()), Pulls::default());
    }

    #[test]
    fn a_star_forgets_a_neighbour_that_its_region_no_longer_names() {
        let mut pulls = Pulls::default();
        pulls.hear(3, well(0.5, 0.5, 1.0));
        pulls.hear(4, well(0.6, 0.5, 1.0));
        pulls.hear(3, well(0.7, 0.5, 2.0));
        assert_eq!(pulls.close.len(), 2);
        let news = Pulls::of((0.1, 0.1), vec![well(0.2, 0.2, 5.0)]);
        let named = [(3, well(0.1, 0.1, 9.0)), (9, well(0.4, 0.5, 3.0))];
        pulls.renew(news.clone(), &named);
        // What one has said itself counts for more than what the region
        // says of it.
        assert_eq!(pulls.close, vec![(3, well(0.7, 0.5, 2.0)), named[1]]);
        assert_eq!(pulls.wells, news.wells);
        // Everything in it goes on moving until it is heard of again.
        pulls.close[0].1.speed = (0.1, -0.2);
        pulls.pass(0.5);
        let on = pulls.close[0].1.body.at;
        assert!(close(on.0, 0.75) && close(on.1, 0.4));
    }

    #[test]
    fn a_star_keeps_its_energy_and_its_way_round_on_a_long_orbit() {
        let heavy = Well::of(well(0.8, 0.5, 200.0).body, (0.0, 0.0));
        let start = (0.9, 0.5);
        let circle = heavy.orbit(start).1;
        let energy = |flight: &Flight| {
            let pace = flight.speed.0.hypot(flight.speed.1);
            let far = span(flight.at, heavy.body.at).hypot(heavy.soft);
            pace * pace / 2.0 - GRAVITY * 200.0 / far
        };
        let round = |flight: &Flight| {
            let (x, y) = (flight.at.0 - 0.8, flight.at.1 - 0.5);
            x.mul_add(flight.speed.1, -y * flight.speed.0)
        };
        let pulls = Pulls::of(start, vec![heavy]);
        // Far too slow for a circle, it falls close past the middle and
        // comes back out as far as it was, however uneven its beats are.
        let mut flight = Flight {
            at: start,
            speed: (0.0, 0.35 * circle),
            ..Flight::default()
        };
        let (first, spin) = (energy(&flight), round(&flight));
        let (mut least, mut most, mut seconds) = (f64::MAX, 0.0f64, 0.0);
        for beat in 0..600u32 {
            let step = [0.9, 0.25, 0.6, 0.31][usize::try_from(beat % 4).unwrap_or(0)];
            flight = fly(flight.at, flight.speed, &pulls, step, SKY);
            seconds += step;
            let far = span(flight.at, heavy.body.at);
            (least, most) = (least.min(far), most.max(far));
            assert!(
                (energy(&flight) / first - 1.0).abs() < 0.02,
                "after {seconds} s"
            );
            assert!(
                (round(&flight) / spin - 1.0).abs() < 0.02,
                "after {seconds} s"
            );
        }
        assert!(
            least < 0.03 && most > 0.095 && most < 0.105,
            "{least} to {most}"
        );
    }

    #[test]
    fn a_star_without_a_pull_never_slows_down() {
        let flight = fly((0.1, 0.5), (0.05, 0.0), &Pulls::default(), 2.0, SKY);
        assert!(close(flight.at.0, 0.2) && close(flight.speed.0, 0.05));
        assert_eq!(flight.bend, (0.0, 0.0));
    }

    #[test]
    fn a_star_follows_a_cluster_that_moves() {
        // Both move alike, so to the star the cluster stands still.
        let along = (0.03, 0.01);
        let heavy = Well {
            speed: along,
            ..well(0.3, 0.3, 200.0)
        };
        let mut pulls = Pulls::of((0.36, 0.3), vec![heavy]);
        let (mut at, mut speed) = ((0.36, 0.3), heavy.orbit((0.36, 0.3)));
        for _ in 0..60 {
            let flight = fly(at, speed, &pulls, 0.4, SKY);
            (at, speed) = (flight.at, flight.speed);
            pulls.pass(0.4);
        }
        let far = span(at, pulls.wells[0].body.at);
        assert!((far - 0.06).abs() < 0.002, "it is {far} away");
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
        // It stays as far from the well as it started for a whole turn.
        let turn = core::f64::consts::TAU * 0.05 / speed.1;
        let mut state = (start, speed);
        let (mut nearest, mut furthest) = (f64::INFINITY, 0.0f64);
        let pulls = Pulls::of(start, vec![heavy]);
        for _ in 0..steps(turn / 0.25, 16) {
            let flight = fly(state.0, state.1, &pulls, 0.25, SKY);
            state = (flight.at, flight.speed);
            let far = span(state.0, (0.8, 0.5));
            nearest = nearest.min(far);
            furthest = furthest.max(far);
        }
        assert!(
            nearest > 0.0495 && furthest < 0.0505,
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
        let faint = Body { mass: 0.2, ..light };
        assert!(close(Well::of(faint, still).soft, SOFT));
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
        let pulls = Pulls::of(start, vec![heavy]);
        let (mut at, mut speed) = (start, still);
        let mut fastest = 0.0f64;
        for _ in 0..240 {
            let flight = fly(at, speed, &pulls, SHORTEST, SKY);
            (at, speed) = (flight.at, flight.speed);
            fastest = fastest.max(speed.0.hypot(speed.1));
            let far = span(at, heavy.body.at);
            assert!(far < 1.02 * span(start, heavy.body.at), "it got {far} away");
        }
        assert!(fastest > 0.03 && fastest < 0.12, "it reached {fastest}");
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
        let swirl = cluster.swirl((0.52, 0.5), &[cluster.well()]);
        assert!(close(swirl.0, 0.01) && close(swirl.1, circling));
        // The other way round, it turns the other way.
        let other = [
            star(0.52, 0.5, 1.0, (0.0, -0.02)),
            star(0.48, 0.5, 1.0, (0.0, 0.02)),
        ];
        let other = gathered(&other);
        assert!(close(other.turning, -cluster.turning));
        assert!(close(
            other.swirl((0.52, 0.5), &[other.well()]).1,
            -circling
        ));
        // Two that only fall towards each other turn no way at all. Their
        // gas goes round all the same, or it would fall in.
        let falling = gathered(&[
            star(0.52, 0.5, 1.0, (0.01, 0.0)),
            star(0.48, 0.5, 1.0, (0.03, 0.0)),
        ]);
        assert!(close(falling.turning, 0.0));
        let at = (0.5, 0.53);
        let (gas, circle) = (
            falling.swirl(at, &[falling.well()]),
            falling.well().orbit(at),
        );
        assert!(close(gas.0, circle.0) && close(gas.1, circle.1));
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
        let slowed = turning.wake(light, (0.3, 0.2));
        assert!(close(slowed.0, 0.0) && close(slowed.1, 0.0));
        // A light giant among many is slowed less than a singularity that
        // makes up much of its cluster.
        let push = |mass: f64| {
            let push = turning.wake(Body { at, mass }, turning.speed);
            dot(push, push).sqrt()
        };
        assert!(push(4.0) < 0.4 * push(20.0), "{} {}", push(4.0), push(20.0));
        // Where all go round, it goes round with them.
        let along = turning.wake(Body { at, mass: 50.0 }, turning.well().orbit(at));
        assert!(close(along.0, 0.0) && close(along.1, 0.0));
        // Where they do not, it gives up its way round and falls in, and
        // stays with the cluster wherever that goes.
        let mut hub = Gathering {
            turning: 0.0,
            ..turning
        };
        let mut body = Body { at, mass: 50.0 };
        let mut speed = turning.well().orbit(at);
        // Fifty seconds, a shortest beat at a time.
        for _ in 0..500 {
            let pulls = Pulls {
                steady: hub.wake(body, speed),
                ..Pulls::of(body.at, vec![hub.well()])
            };
            let flight = fly(body.at, speed, &pulls, SHORTEST, SKY);
            (body.at, speed) = (flight.at, flight.speed);
            (hub.body.at, hub.speed) = drift(hub.body.at, hub.speed, SHORTEST, SKY);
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
                let there = Pulls::of(one.at, vec![Well::of(other, slow)]);
                let back = Pulls::of(other.at, vec![Well::of(one, fast)]);
                let flight = fly(one.at, fast, &there, SHORTEST, SKY);
                (one.at, fast) = (flight.at, flight.speed);
                let flight = fly(other.at, slow, &back, SHORTEST, SKY);
                (other.at, slow) = (flight.at, flight.speed);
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
        // Right there the speed it takes to get away is that of light.
        let away = (2.0 * GRAVITY * 400.0 / horizon(400.0)).sqrt();
        assert!(close(away, LIGHT));
        assert!(horizon(2.1) < TOUCH / 5.0 && close(horizon(-1.0), 0.0));
        // Eight times the mass of a star reaches twice as far.
        assert!(close(width(1.0), 1.0) && close(tears(1.0, 1.0), TOUCH));
        assert!(close(tears(8.0, 1.0), 2.0 * TOUCH));
        // A small star is denser, and gets closer in one piece.
        assert!(tears(4.0, 0.1) < tears(4.0, 0.5) && tears(4.0, 0.5) < tears(4.0, 3.0));
        assert!(close(tears(0.2, 0.5), TOUCH * width(0.5)));
        // Nothing crosses the horizon and gets away.
        assert!(tears(1000.0, 50.0) >= horizon(1000.0));
    }

    #[test]
    fn the_pull_of_a_singularity_grows_with_its_mass_right_down_to_it() {
        let strength = |mass: f64, far: f64| {
            let body = Body {
                at: (0.0, 0.0),
                mass,
            };
            let (x, y) = Well::of(body, (0.0, 0.0)).adds((0.0, 0.0), (far, 0.0));
            x.hypot(y)
        };
        for mass in [50.0, 100.0, 200.0, 400.0, 800.0, 1600.0] {
            // As close as half a horizon above it, for the heavy ones.
            let far = f64::max(0.04, 1.5 * horizon(mass));
            let newton = GRAVITY * mass / far.powi(2);
            let share = strength(mass, far) / newton;
            assert!(share > 0.85 && share <= 1.0, "{mass} suns: {share}");
            let twice = strength(2.0 * mass, 0.2) / strength(mass, 0.2);
            assert!(twice > 1.85, "{mass} suns twice over: {twice}");
        }
    }

    #[test]
    fn two_that_will_meet_are_seen_to_before_they_do() {
        let still = ((0.5, 0.5), (0.0, 0.0));
        // It comes from the left and passes a hundredth below in half a
        // second.
        let coming = ((0.45, 0.51), (0.1, 0.0));
        let (when, far) = approach(still, coming, 0.9);
        assert!(close(when, 0.5) && close(far, 0.01));
        assert_eq!(approach(still, coming, 0.9), approach(coming, still, 0.9));
        // Within a fifth of a second it only gets nearer.
        let (when, far) = approach(still, coming, 0.2);
        assert!(close(when, 0.2) && close(far, 0.03f64.hypot(0.01)));
        // One that goes away is closest now, and so is one that stays.
        let leaving = ((0.45, 0.51), (-0.1, 0.0));
        assert!(close(approach(still, leaving, 0.9).0, 0.0));
        assert!(close(approach(still, still, 0.9).1, 0.0));
        // What a star will pass by counts as close, even if something
        // heavier is nearer now.
        let passed = Well {
            soft: SOFT,
            ..well(0.54, 0.5, 0.4)
        };
        let others = (1..=6u32).map(|nth| well(0.5, f64::from(nth).mul_add(0.01, 0.51), 1.0));
        let wells: Vec<Well> = others.chain([passed]).collect();
        let at = (0.5, 0.5);
        assert!(!Pulls::of(at, wells.clone()).wells.contains(&passed));
        assert!(Pulls::along(at, (0.05, 0.0), 0.9, wells)
            .wells
            .contains(&passed));
    }

    #[test]
    fn two_stars_that_meet_add_up_to_one() {
        let light = Bulk {
            matter: Matter::pristine(0.5),
            heat: 0.2,
            at: (0.2, 0.5),
            speed: (0.04, 0.0),
            ghost: 0.0,
            swell: 0.0,
            ash: 0.1,
        };
        let heavy = Bulk {
            matter: Matter::pristine(1.5),
            heat: 0.6,
            at: (0.6, 0.5),
            speed: (0.0, 0.0),
            ghost: 0.0,
            swell: 0.8,
            ash: 0.2,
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
        // So does how far they are: what is fresh sets a giant back.
        assert!(close(one.swell, 0.6) && close(one.ash, 0.3));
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
        let shortest = Duration::from_millis(100);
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
        let currents = Currents::new(SKY, &mut Dice::new(3));
        let here = currents.at((0.5, 0.5));
        assert!(span(here, currents.at((0.503, 0.5))) < 0.2 * span(here, (0.0, 0.0)));
        let places = || (0..400u32).map(|n| (f64::from(n % 20), f64::from(n / 20)));
        let all: Vec<(Point, Point)> = places()
            .map(|(col, row)| ((col + 0.5) / 20.0 * SKY.wide, (row + 0.5) / 20.0 * SKY.tall))
            .map(|at| (at, currents.at(at)))
            .collect();
        let pace = |speed: Point| dot(speed, speed).sqrt();
        assert!(all.iter().all(|(_, speed)| pace(*speed) < LIGHT / 2.0));
        assert!(all.iter().any(|(_, speed)| pace(*speed) > 0.004));
        // Taken together it goes round the middle of the sky.
        let round: f64 = all
            .iter()
            .map(|((x, y), (vx, vy))| (x - SKY.wide / 2.0) * vy - (y - SKY.tall / 2.0) * vx)
            .sum();
        assert!(round > 0.0, "{round}");
        // Nothing flows over an edge.
        for step in 0..20u32 {
            let along = f64::from(step) / 20.0;
            assert!(close(currents.at((0.0, along)).0, 0.0));
            assert!(close(currents.at((SKY.wide, along)).0, 0.0));
            assert!(close(currents.at((along, 0.0)).1, 0.0));
            assert!(close(currents.at((along, SKY.tall)).1, 0.0));
        }
    }

    #[test]
    fn dark_matter_brings_the_heaviest_bodies_to_the_middle_of_the_sky() {
        // How far from the middle each still gets after a minute and a half,
        // from the same place and with the same speed.
        let swing = |mass: f64| {
            let (mut at, mut speed, mut most) = ((0.3, 0.5), (0.0, 0.02), 0.0f64);
            for step in 0..3600 {
                let body = Body { at, mass };
                let (dark, drag) = (halo(at, SKY), drag(body, speed, SKY));
                let pulls = Pulls {
                    steady: plus(dark, drag),
                    ..Pulls::default()
                };
                let flight = fly(at, speed, &pulls, 0.05, SKY);
                (at, speed) = (flight.at, flight.speed);
                if step >= 1800 {
                    most = most.max((at.0 - SKY.wide / 2.0).hypot(at.1 - SKY.tall / 2.0));
                }
            }
            most
        };
        let (star, giant) = (swing(1.0), swing(500.0));
        assert!(star > 0.3, "a star slowed down: {star}");
        assert!(giant < 0.5 * star, "{giant} against {star}");
        // It slows them all, whichever way they go, and never pushes.
        let body = Body {
            at: (0.4, 0.4),
            mass: 200.0,
        };
        let slowed = drag(body, (0.03, -0.01), SKY);
        assert!(slowed.0 < 0.0 && slowed.1 > 0.0);
        assert_eq!(drag(body, (0.0, 0.0), SKY), (0.0, 0.0));
    }

    #[test]
    fn dark_matter_holds_the_sky_together_but_gently() {
        let middle = (SKY.wide / 2.0, SKY.tall / 2.0);
        assert!(close(halo(middle, SKY).0, 0.0) && close(halo(middle, SKY).1, 0.0));
        assert!(halo((0.1, 0.9), SKY).0 > 0.0 && halo((0.1, 0.9), SKY).1 < 0.0);
        // A small cluster pulls harder on the stars close to it.
        let cluster = Well::of(
            Body {
                at: (0.35, 0.3),
                mass: 60.0,
            },
            (0.0, 0.0),
        );
        let cluster = cluster.adds((0.0, 0.0), (0.3, 0.3));
        let dark = halo((0.3, 0.3), SKY);
        assert!(dot(dark, dark).sqrt() < 0.2 * dot(cluster, cluster).sqrt());
        // What flies off from the middle turns round before the edge, and
        // comes back as fast as it left.
        for way in [(0.02, 0.0), (0.0, -0.02), (0.014, 0.014)] {
            let (mut at, mut speed, mut least) = (middle, way, f64::MAX);
            for _ in 0..4000 {
                let pulls = Pulls {
                    steady: halo(at, SKY),
                    ..Pulls::default()
                };
                let flight = fly(at, speed, &pulls, SHORTEST / 4.0, SKY);
                (at, speed) = (flight.at, flight.speed);
                let edge = at.0.min(SKY.wide - at.0).min(at.1).min(SKY.tall - at.1);
                least = least.min(edge);
            }
            assert!(least > 0.02, "{way:?} came as close as {least}");
        }
    }

    #[test]
    fn a_cluster_keeps_the_way_it_turns() {
        let turns = |turning: f64| Gathering {
            turning,
            radius: 0.05,
            ..Gathering::default()
        };
        // Chance alone does not turn it round.
        let mut hub = turns(0.3);
        for look in 0..20u32 {
            hub = turns(if look % 2 == 0 { -0.2 } else { 0.1 }).after(hub);
        }
        assert!(hub.turning > 0.0, "{}", hub.turning);
        assert!(close(hub.radius, 0.05));
        // When its stars go the other way for good, so does the gas.
        for _ in 0..100 {
            hub = turns(-0.4).after(hub);
        }
        assert!(hub.turning < -0.3, "{}", hub.turning);
    }

    #[test]
    fn gas_goes_round_faster_close_to_a_singularity() {
        let hub = Gathering {
            body: Body {
                at: (0.5, 0.5),
                mass: 200.0,
            },
            radius: 0.05,
            turning: 0.2,
            ..Gathering::default()
        };
        let hole = Well::of(
            Body {
                at: (0.5, 0.5),
                mass: 100.0,
            },
            (0.0, 0.0),
        );
        let rest = Well {
            body: Body {
                mass: 100.0,
                ..hub.body
            },
            ..hub.well()
        };
        let at = (0.52, 0.5);
        let (even, heavy) = (hub.swirl(at, &[hub.well()]), hub.swirl(at, &[hole, rest]));
        assert!(heavy.1 > 1.5 * even.1, "{heavy:?} {even:?}");
        // A star that forms there goes round for good.
        let (mut here, mut speed) = (at, heavy);
        for _ in 0..200 {
            let flight = fly(
                here,
                speed,
                &Pulls::of(here, vec![hole, rest]),
                SHORTEST,
                SKY,
            );
            (here, speed) = (flight.at, flight.speed);
            assert!(
                (0.018..0.022).contains(&span(here, hub.body.at)),
                "{here:?}"
            );
        }
    }

    #[test]
    fn a_body_drifts_by_its_own_speed_and_turns_back_at_the_edges() {
        let (at, speed) = drift((0.5, 0.5), (0.1, -0.05), 1.0, SKY);
        assert!(close(at.0, 0.6) && close(at.1, 0.45));
        assert_eq!(speed, (0.1, -0.05));
        // Never past the swiftest drift.
        let (_, speed) = drift((0.5, 0.5), (0.0, 50.0), 1.0, SKY);
        assert!(close(speed.0, 0.0) && close(speed.1, 0.2));
        // At an edge it stays inside and comes back as fast.
        let (at, speed) = drift((1.59, 0.5), (0.2, 0.0), 1.0, SKY);
        assert!(close(at.0, 1.6) && close(speed.0, -0.2));
        let (at, speed) = drift((0.5, 0.01), (0.0, -0.2), 1.0, SKY);
        assert!(close(at.1, 0.0) && close(speed.1, 0.2));
        // No time, no change.
        assert_eq!(
            drift((0.5, 0.5), (0.1, 0.1), 0.0, SKY),
            ((0.5, 0.5), (0.1, 0.1))
        );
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
    fn a_swarm_finds_the_stars_near_a_place() {
        let mut swarm = Swarm::default();
        assert!(swarm.is_empty());
        swarm.place(1, (0.50, 0.50), 'a');
        swarm.place(2, (0.53, 0.50), 'b');
        swarm.place(3, (0.50, 0.58), 'c');
        swarm.place(4, (1.20, 0.90), 'd');
        // Across the line between two squares of the index.
        swarm.place(5, (SQUARE.mul_add(15.0, -0.001), 0.50), 'e');
        swarm.place(6, (SQUARE.mul_add(15.0, 0.001), 0.50), 'f');
        assert_eq!(swarm.len(), 6);
        let near = |swarm: &Swarm<char>, at: Point, radius: f64| {
            let mut found = Vec::new();
            swarm.near(at, radius, |star, known| found.push((star, *known)));
            found.sort_unstable();
            found
        };
        let around = near(&swarm, (0.5, 0.5), 0.085);
        assert_eq!(around, [(1, 'a'), (2, 'b'), (3, 'c'), (5, 'e'), (6, 'f')]);
        assert_eq!(near(&swarm, (0.5, 0.5), 0.04), [(1, 'a'), (2, 'b')]);

        // A star that moves is found where it is now, and only there.
        swarm.place(2, (1.21, 0.90), 'g');
        assert_eq!(swarm.len(), 6);
        assert_eq!(near(&swarm, (0.5, 0.5), 0.04), [(1, 'a')]);
        assert_eq!(near(&swarm, (1.2, 0.9), 0.04), [(2, 'g'), (4, 'd')]);
        assert_eq!(swarm.get(2), Some('g'));
        swarm.remove(2);
        swarm.remove(2);
        assert_eq!((swarm.len(), swarm.get(2)), (5, None));
        let mut left: Vec<u32> = swarm.each().map(|(star, _)| star).collect();
        left.sort_unstable();
        assert_eq!(left, [1, 3, 4, 5, 6]);
        assert_eq!(near(&swarm, (1.2, 0.9), 0.04), [(4, 'd')]);
        // A place at the very corner of the sky has neighbours too.
        swarm.place(7, (0.0, 0.0), 'h');
        assert_eq!(near(&swarm, (0.01, 0.01), 0.05), [(7, 'h')]);
    }

    #[test]
    fn far_masses_pull_as_one_and_none_is_left_out_or_counted_twice() {
        let mut dice = Dice::new(11);
        let masses: Vec<(Well, u32)> = (0..400)
            .map(|nth| {
                let at = (6.0 * dice.roll(), 4.0 * dice.roll());
                let mass = 200.0f64.mul_add(dice.roll(), 1.0);
                (Well::of(Body { at, mass }, (0.0, 0.0)), nth)
            })
            .collect();
        let whole: f64 = masses.iter().map(|(well, _)| well.body.mass).sum();
        let sorted = Masses::new(masses.clone());
        assert!((sorted.mass() - whole).abs() < 1e-6);
        let mut each: Vec<u32> = sorted.each().map(|(_, nth)| nth).collect();
        each.sort_unstable();
        assert!(each.into_iter().eq(0..400));

        let known = masses[7].0.body.at;
        for _ in 0..50 {
            let at = (6.0 * dice.roll(), 4.0 * dice.roll());
            let exact = masses
                .iter()
                .fold((0.0, 0.0), |sum, (well, _)| well.adds(sum, at));
            let (mut sum, mut mass, mut looks, mut alone) = ((0.0, 0.0), 0.0, 0, false);
            sorted.seen(at, Some(known), |well, one| {
                sum = well.adds(sum, at);
                mass += well.body.mass;
                looks += 1;
                alone |= one == Some(7);
            });
            assert!((mass - whole).abs() < 1e-6, "{mass} of {whole}");
            assert!(alone && looks < 150, "{looks} looks at {at:?}");
            let off = plus(sum, scaled(exact, -1.0));
            let share = (dot(off, off) / dot(exact, exact)).sqrt();
            assert!(share < 0.1, "off by {share} at {at:?}");
        }
        let mut none = 0;
        Masses::<u32>::default().seen((0.0, 0.0), None, |_, _| none += 1);
        assert_eq!(none, 0);
    }

    #[test]
    fn a_cluster_pulls_from_its_edge_unless_its_mass_reaches_further() {
        let hub = |mass: f64, radius: f64| Gathering {
            body: Body {
                at: (0.5, 0.5),
                mass,
            },
            radius,
            ..Gathering::default()
        };
        let alone = |mass: f64| Well::of(hub(mass, 0.0).body, (0.0, 0.0)).soft;
        for mass in [1.0, 40.0, 900.0, 40_000.0] {
            for radius in [0.0, SOFT, 0.01, 0.05] {
                let soft = hub(mass, radius).well().soft;
                assert!((soft - alone(mass).max(radius)).abs() < 1e-12);
            }
        }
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

//! The actors behind the sky.
//!
//! Every star is a [`Star`] actor that owns two vectors: where it is and
//! how fast it moves. On each beat it moves by its own velocity and says
//! where it is. Nothing else moves it. Its velocity changes only when a
//! message from another body arrives: the light of a neighbour carries
//! that neighbour's pull, a cluster pulls on its stars with the mass of
//! all of them, a supernova pushes, and a star that is absorbed brings
//! its momentum. Whoever looks on is told each star's two vectors and
//! draws from those alone.
//!
//! Every star is supervised by the [`Region`] it is in. The sky is one,
//! and every cluster in it is another, smaller one: the same actor with
//! the same rules, supervised by the sky. A region knows where its stars
//! are, tells each what everything it cannot feel by itself adds up to,
//! passes supernovae on, has stars that touch become one, and makes new
//! stars of its gas. Where enough stars of the sky have gathered, it
//! founds a cluster. A star inside a cluster that is slower than the
//! escape speed there moves into it, and one that gets away moves back
//! out: it hands everything it is to the other region, which supervises
//! it from then on. A cluster is nowhere and turns no way of its own.
//! Its middle, its drift and its spin are what the vectors of its stars
//! add up to.
//!
//! Two stars that meet become one, with the matter and the momentum of
//! both. A light star that has burned its hydrogen settles as a white
//! dwarf. A massive one goes supernova: the actor stops, and what its
//! supervisor starts in its place is what the collapse left, a neutron
//! star or a singularity. A singularity radiates its matter away as gas for
//! new stars, and pulls as hard as before.
//!
//! Matter only ever moves. A star hands it to another in a message, and
//! whatever a message could not deliver, or a star still held when it
//! stopped, falls back to its region as gas.

use crate::dice::Dice;
use crate::matter::Matter;
use crate::space::{
    apart, approach, captures, drag, fly, force, gathered, halo, huddle, length, plus, scaled,
    shove, span, spirals, stride, tears, Body, Bulk, Care, Currents, Extent, Gathering, Masses,
    Numbered, Point, Pulls, Swarm, Well, BLAST, CLEARANCE, COMMON, GRAIN, HIT, HUDDLE, NEARBY,
    QUORUM, STRIDE, TOUCH,
};
use crate::stellar::{
    buried, burned, collapses, core, ending, forged, fuel, level, might, overgrown, overloaded,
    remnant, revived, spilt, steps, sweep, thirst, Ending, Kind, Laws, Light, EJECTED, HAWKING,
    HEAVY, NURSERY, RAIN, SEED, SWELLING,
};
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use acton_reactive::runtime::time::Instant;
use core::f64::consts::TAU;
use core::ops::AddAssign;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Why the sky stopped.
pub type Trouble = Box<dyn Error + Send + Sync>;

/// What a handler still has to send once it has changed its actor.
type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Something that happened in the sky, for whoever is looking.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sighting {
    /// So many stars have started. None of them shines before all have.
    Waiting(u32),
    /// A star says where it is, how it moves and how it looks.
    Seen {
        /// The star.
        star: u32,
        /// Where it is.
        at: Point,
        /// How fast it moves, in sky heights a second.
        speed: Point,
        /// How much that changes in a second, by what pulls on it.
        bend: Point,
        /// How it shines.
        light: Light,
        /// Its mass in suns.
        mass: f64,
        /// What it is.
        kind: Kind,
        /// How far a red giant is on its way to its end, from 0 to 1.
        swell: f64,
    },
    /// A star exploded.
    Burst {
        /// Its number.
        star: u32,
        /// What it was made of. That is what its gas glows of.
        matter: Matter,
        /// What it was.
        kind: Kind,
        /// Whether its core collapsed, which is a supernova and not a nova.
        supernova: bool,
    },
    /// A light star at its end let its outer layers drift off.
    Shed {
        /// The star, which is a white dwarf from now on.
        star: u32,
        /// What it let go.
        matter: Matter,
    },
    /// A star stopped.
    Faded(u32),
    /// Two stars met, and this one became part of the other.
    Merged {
        /// The star that is no more.
        star: u32,
        /// The star it is part of now.
        into: u32,
    },
    /// Free stars gathered, and a cluster formed around them.
    Founded {
        /// Its number.
        cluster: u32,
        /// Where its middle is.
        at: Point,
    },
    /// A cluster took a star under supervision.
    Enrolled {
        /// The star.
        star: u32,
        /// The cluster.
        cluster: u32,
        /// How many stars the cluster had taken in before it.
        turn: u32,
    },
    /// A star got away from its cluster and is free again.
    Thrown {
        /// The star.
        star: u32,
        /// The cluster it left.
        cluster: u32,
    },
    /// A star began to burn. Carries how many had its number before.
    Formed {
        /// The star.
        star: u32,
        /// How many stars had this number before it.
        life: u32,
    },
    /// A cluster counted its stars and its gas.
    Weighed {
        /// Its number.
        cluster: u32,
        /// How many stars it supervises.
        members: u32,
        /// The mass of its stars.
        stars: f64,
        /// The mass of its gas.
        cloud: f64,
        /// The share of its gas that is heavier than helium.
        metals: f64,
    },
    /// The mass of the gas between the stars.
    Medium(f64),
    /// Every star the sky began with has started. Carries their number.
    Ready(u32),
    /// A cluster says where the middle of its stars is and how far
    /// across they are.
    Moved {
        /// Its number.
        cluster: u32,
        /// The middle of its stars.
        at: Point,
        /// How far from it they are, taken together.
        radius: f64,
    },
    /// A cluster lost its last star and stopped.
    Dissolved(u32),
}

impl Sighting {
    /// Five words for a page that draws this sky. The kind is in the top
    /// four bits of the first, above what it is about.
    pub fn packed(self, sky: Extent) -> [u32; 5] {
        const WHO: u32 = 0x00ff_ffff;
        // The root of a mass is sent, up to that of this many suns, so
        // that both a light star and a heavy singularity can be told.
        const MOST: f64 = 100.0;
        let place = |at: Point| {
            let share = |part: f64, whole: f64| steps(part / whole.max(1e-9) * 65535.0, 16);
            share(at.0, sky.wide) | share(at.1, sky.tall) << 16
        };
        // From minus `most` to `most` in 65536 steps.
        let signed = |part: f64, most: f64| steps(f64::midpoint(part / most, 1.0) * 65535.0, 16);
        // What it is made of, and the root of how much there is.
        let gas = |matter: Matter| {
            let mass = matter.mass();
            let share = |part: f64| level(part / mass.max(1e-9));
            share(matter.hydrogen) | share(matter.helium) << 8 | level((mass / MOST).sqrt()) << 16
        };
        let [first, second, third, fourth] = match self {
            Self::Seen {
                star,
                at,
                speed,
                light,
                mass,
                kind,
                swell,
                ..
            } => [
                1 << 28 | star & WHO,
                place(at),
                signed(speed.0, 0.25) | signed(speed.1, 0.25) << 16,
                // A singularity gives off no light. How heavy it is shows in
                // its size, however far beyond that of a star it grows.
                if kind == Kind::Hole {
                    steps(mass * 16.0, 16)
                } else {
                    let (bright, hot) = light.shares();
                    level(bright) | level(hot) << 8
                } | level((mass / MOST).sqrt()) << 16
                    | kind.code() << 24
                    | steps(swell * 31.0, 5) << 27,
            ],
            Self::Burst {
                star,
                matter,
                kind,
                supernova,
            } => [
                3 << 28 | star & WHO,
                gas(matter) | kind.code() << 24,
                u32::from(supernova),
                0,
            ],
            Self::Shed { star, matter } => [15 << 28 | star & WHO, gas(matter), 0, 0],
            Self::Faded(star) => [4 << 28 | star & WHO, 0, 0, 0],
            Self::Founded { cluster, at } => [5 << 28 | cluster & WHO, place(at), 0, 0],
            Self::Enrolled {
                star,
                cluster,
                turn,
            } => [6 << 28 | star & WHO, cluster, turn, 0],
            Self::Formed { star, life } => [7 << 28 | star & WHO, life, 0, 0],
            Self::Weighed {
                cluster,
                members,
                stars,
                cloud,
                metals,
            } => [
                8 << 28 | cluster & WHO,
                steps(stars * 64.0, 16) | steps(cloud * 64.0, 16) << 16,
                members.min(0xffff) | level(metals) << 16,
                0,
            ],
            Self::Medium(mass) => [9 << 28, steps(mass * 256.0, 32), 0, 0],
            Self::Ready(count) => [10 << 28 | count & WHO, 0, 0, 0],
            Self::Waiting(count) => [2 << 28 | count & WHO, 0, 0, 0],
            Self::Thrown { star, cluster } => [11 << 28 | star & WHO, cluster, 0, 0],
            Self::Moved {
                cluster,
                at,
                radius,
            } => [
                12 << 28 | cluster & WHO,
                place(at),
                steps(radius * 65535.0, 16),
                0,
            ],
            Self::Dissolved(cluster) => [13 << 28 | cluster & WHO, 0, 0, 0],
            Self::Merged { star, into } => [14 << 28 | star & WHO, into, 0, 0],
        };
        let bent = if let Self::Seen { bend, .. } = self {
            signed(bend.0, 1.0) | signed(bend.1, 1.0) << 16
        } else {
            0
        };
        [first, second, third, fourth, bent]
    }
}

/// What the actors report to whoever is looking.
#[derive(Clone, Debug)]
pub struct Watch {
    sightings: UnboundedSender<Sighting>,
    counts: Arc<Counts>,
}

/// How much the actors do, and whether they keep up.
#[derive(Debug, Default)]
struct Counts {
    // The messages they handled.
    handled: AtomicU32,
    // How often a star has beaten, how often of that it was late, and the
    // most milliseconds one was late since someone last asked.
    beats: AtomicU32,
    late: AtomicU32,
    latest: AtomicU32,
}

/// Whether the stars beat when they said they would.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Punctuality {
    /// How often a star has beaten, wrapping at `u32::MAX`.
    pub beats: u32,
    /// How many of those beats came later than [`LATE`].
    pub late: u32,
    /// The most milliseconds a beat was late since the last call.
    pub latest: u32,
}

/// A beat that comes this much later than it was due is late. Nobody sees
/// less than that, because a star moves on by itself until it beats.
pub const LATE: Duration = Duration::from_millis(100);

impl Watch {
    /// A watch and the stream of sightings it feeds.
    pub fn new() -> (Self, UnboundedReceiver<Sighting>) {
        let (sightings, seen) = unbounded_channel();
        let counts = Arc::default();
        (Self { sightings, counts }, seen)
    }

    /// The number of messages the actors have handled, wrapping at
    /// `u32::MAX`.
    pub fn handled(&self) -> u32 {
        self.counts.handled.load(Ordering::Relaxed)
    }

    /// Whether the actors keep up with the sky.
    pub fn punctuality(&self) -> Punctuality {
        Punctuality {
            beats: self.counts.beats.load(Ordering::Relaxed),
            late: self.counts.late.load(Ordering::Relaxed),
            latest: self.counts.latest.swap(0, Ordering::Relaxed),
        }
    }

    fn report(&self, sighting: Sighting) {
        // An onlooker that has left is no reason to stop shining.
        self.sightings.send(sighting).ok();
    }

    fn count(&self) {
        self.counts.handled.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts a beat that came so long after it was due.
    fn beaten(&self, behind: Duration) {
        self.counts.beats.fetch_add(1, Ordering::Relaxed);
        if behind > LATE {
            self.counts.late.fetch_add(1, Ordering::Relaxed);
            let behind = u32::try_from(behind.as_millis()).unwrap_or(u32::MAX);
            self.counts.latest.fetch_max(behind, Ordering::Relaxed);
        }
    }
}

/// How a sky begins.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dawn {
    /// How large the sky is.
    pub extent: Extent,
    /// Where each star begins.
    pub stars: Vec<Point>,
    /// How every cluster looks after its stars.
    pub care: Care,
    /// What makes one sky differ from the next.
    pub seed: u32,
}

/// Something the onlooker asks of the sky.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// Pour this much heat into each of these stars.
    Heat(Vec<u32>, f64),
    /// Change the laws for every star.
    Decree(Laws),
    /// Ask this star to describe itself.
    Inspect(u32),
    /// Ask the sky and every cluster for their books and add them up.
    Audit,
}

/// An answer to an [`Order`].
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    /// A star's answer to [`Order::Inspect`].
    Portrait(Portrait),
    /// No star has this number now.
    Nobody(u32),
    /// The answer to [`Order::Audit`].
    Books(Books),
}

/// A star's description of itself.
#[acton_message]
#[derive(PartialEq)]
pub struct Portrait {
    /// The star.
    pub star: u32,
    /// How many stars had this number before it.
    pub life: u32,
    /// The cluster that supervises it and how many joined that before
    /// it, unless it is free.
    pub bound: Option<(u32, u32)>,
    /// What it is.
    pub kind: Kind,
    /// What it is made of.
    pub matter: Matter,
    /// The mass of its burned-out core.
    pub core: f64,
    /// The mass it has radiated away as a singularity, which still
    /// pulls.
    pub ghost: f64,
    /// How fast it moves, in sky heights a second.
    pub speed: f64,
    /// Its heat now, as a share of the limit.
    pub heat: f64,
    /// How it shines.
    pub light: Light,
    /// The heat its supernova would throw at each neighbour now.
    pub blast: f64,
    /// How often it has burned and shone.
    pub beats: u32,
    /// How many supernovae have hit it.
    pub shocks: u32,
    /// How many neighbours it exchanges light with.
    pub neighbours: u32,
    /// Its full actor name.
    pub name: String,
}

/// Where all the matter is that no star holds, and what the sky and
/// the clusters count.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Books {
    /// The gas between the stars.
    pub medium: Matter,
    /// The gas in the clouds of the clusters.
    pub clouds: Matter,
    /// The mass of the stars in clusters, as they last reported it.
    pub counted: f64,
    /// The mass of the free stars, as they last reported it.
    pub loose: f64,
    /// The number of free stars.
    pub free: u32,
    /// The number of stars that have joined a cluster.
    pub bound: u32,
    /// The number of clusters.
    pub clusters: u32,
}

/// What a body knows of another close by.
#[derive(Clone, Debug)]
struct Neighbour {
    handle: Arc<ActorHandle>,
    at: Point,
    // How hard it pulls.
    weight: f64,
}

/// How far along its life a star is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    /// It has started but has nothing to burn yet.
    #[default]
    Forming,
    /// It is there: it moves, and it burns if it is of a kind that does.
    Alive,
    /// It has reached the limit, or collapses, and its supernova is on
    /// its way.
    Teetering,
    /// It has exploded and is about to stop.
    Ended,
    /// It stops to go on elsewhere: under a cluster, or as part of the
    /// star that absorbed it.
    Leaving,
}

impl Stage {
    /// Whether the star is there to be pulled, heated and seen.
    const fn lives(self) -> bool {
        matches!(self, Self::Alive | Self::Teetering)
    }
}

#[acton_actor]
struct Star {
    id: u32,
    life: u32,
    laws: Laws,
    dice: Dice,
    // Its lifelong pace, from -1 for the quickest to 1 for the slowest.
    pace: f64,
    kind: Kind,
    matter: Matter,
    heat: f64,
    heated_at: Option<Instant>,
    // How it shines: how wide it is, how bright and how hot outside. That
    // follows from all the above, so it changes whenever they do.
    light: Light,
    // The mass it has radiated away as a singularity, which still pulls.
    ghost: f64,
    // How far it is on its way to its end as a red giant, from 0 to 1.
    swell: f64,
    // The hydrogen it has burned since it formed.
    ash: f64,
    // Its two vectors: where it is and how fast it moves. Only the second
    // changes the first, and only messages change the second.
    at: Point,
    speed: Point,
    moved_at: Option<Instant>,
    // When it last beat, and when it said it would beat next.
    beat_at: Option<Instant>,
    due: Option<Instant>,
    // Everything that pulls on it, as messages last said, and how much
    // that changes its speed in a second.
    pulls: Pulls,
    bend: Point,
    extent: Extent,
    // The bodies close by, as whoever keeps track of it last said.
    near: Arc<[Neighbour]>,
    // The region that supervises it, and the sky, which is the last to
    // take what nobody else is there to take.
    region: Option<Arc<ActorHandle>>,
    sky: Option<Arc<ActorHandle>>,
    // The number of its cluster and how many stars that had taken in
    // before it, unless it is out in the sky.
    bound: Option<(u32, u32)>,
    // It came to its region as it is, and does not form of gas there.
    joined: bool,
    stage: Stage,
    beats: u32,
    shocks: u32,
}

impl Star {
    /// Cools down to `now`, then takes in this much heat.
    fn warm(&mut self, heat: f64, now: Instant) {
        let since = self
            .heated_at
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        self.heat = self.laws.cooled(self.heat, since) + heat;
        self.heated_at = Some(now);
        self.relight();
    }

    /// Works out anew how it shines, now that it is another star.
    fn relight(&mut self) {
        let metals = self.matter.metal_share();
        self.light = Light::of(self.kind, self.weight(), self.heat, metals, self.swell);
    }

    /// How hard it pulls.
    fn weight(&self) -> f64 {
        self.matter.mass() + self.ghost
    }

    fn bulk(&self) -> Bulk {
        // A white dwarf is the dead core of whatever it becomes part of.
        let ash = if self.kind == Kind::Dwarf {
            burned(self.matter.mass() - self.matter.hydrogen)
        } else {
            self.ash
        };
        Bulk {
            matter: self.matter,
            heat: self.heat,
            at: self.at,
            speed: self.speed,
            ghost: self.ghost,
            swell: self.swell,
            ash,
        }
    }

    fn looks(&self) -> Sighting {
        Sighting::Seen {
            star: self.id,
            at: self.at,
            speed: self.speed,
            bend: self.bend,
            light: self.light,
            mass: self.weight(),
            kind: self.kind,
            swell: self.swell,
        }
    }

    /// How many seconds ago it last moved. What it knows of the pulls on
    /// it is as of then.
    fn moved(&self, now: Instant) -> f64 {
        self.moved_at
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
            .as_secs_f64()
    }

    /// Moves on to where its orbit has taken it by `now`.
    fn coast(&mut self, now: Instant) {
        let since = self.moved(now);
        self.moved_at = Some(now);
        let flight = fly(self.at, self.speed, &self.pulls, since, self.extent);
        (self.at, self.speed, self.bend) = (flight.at, flight.speed, flight.bend);
        self.pulls.pass(since);
    }

    /// Begins its life and says so.
    fn appear(&mut self, watch: &Watch) {
        let now = Instant::now();
        self.stage = Stage::Alive;
        self.heated_at = Some(now);
        self.moved_at = Some(now);
        self.beat_at = Some(now);
        self.relight();
        watch.report(Sighting::Formed {
            star: self.id,
            life: self.life,
        });
        watch.report(self.looks());
    }

    /// The mass of what is burned out in it.
    fn core(&self) -> f64 {
        core(self.kind, self.matter.mass(), self.ash)
    }

    /// Lives through `share` of a beat by what it is. A star burns
    /// the hydrogen of its core and swells up as a red giant when that is
    /// gone. At the end a massive one collapses, and a light one sheds
    /// its outer layers and settles as a white dwarf. What does not burn cools. A singularity
    /// radiates matter away and keeps its pull. Says whether it
    /// collapses now and hands back the gas it gave off.
    fn age(&mut self, share: f64, now: Instant) -> (bool, Matter) {
        let mass = self.matter.mass();
        let mut gas = Matter::default();
        let collapses = match self.kind {
            Kind::Star => {
                let wanted = thirst(mass) * share;
                let fuel = fuel(self.matter.hydrogen, self.ash);
                let burnt = self.matter.burn(wanted.min(fuel));
                self.ash += burnt;
                // A star short of fuel gives that much less heat.
                let fed = if wanted > 0.0 { burnt / wanted } else { 0.0 };
                self.warm(self.laws.burn(mass) * share * fed, now);
                self.swell = 0.0;
                if burnt < wanted {
                    self.kind = Kind::Giant;
                }
                false
            }
            Kind::Giant => {
                // What it burns now is heavier than hydrogen.
                self.warm(self.laws.burn(mass) * share, now);
                self.swell = (self.swell + share / SWELLING).min(1.0);
                let end = ending(mass, self.core(), self.swell);
                if revived(mass, fuel(self.matter.hydrogen, self.ash)) {
                    self.kind = Kind::Star;
                } else if end == Some(Ending::Shed) {
                    // Its outer layers drift off and bare the core.
                    self.kind = Kind::Dwarf;
                    gas = self.matter.peel();
                }
                if self.kind != Kind::Giant {
                    self.swell = 0.0;
                }
                self.kind == Kind::Giant && end.is_some()
            }
            Kind::Dwarf => {
                self.warm(0.0, now);
                let buried = buried(mass, self.matter.hydrogen);
                if buried {
                    self.ash = self.bulk().ash;
                    self.kind = Kind::Giant;
                }
                // One that has gathered too much explodes after all.
                !buried && overgrown(Kind::Dwarf, mass)
            }
            Kind::Neutron => {
                self.warm(0.0, now);
                if overgrown(Kind::Neutron, mass) {
                    self.kind = Kind::Hole;
                }
                false
            }
            Kind::Hole => {
                self.heat = 0.0;
                gas = self.matter.take(HAWKING * share);
                self.ghost += gas.mass();
                false
            }
        };
        self.relight();
        (collapses, gas)
    }

    /// What it sends every body close by on a beat, and the wind for each.
    ///
    /// It always sends its pull. A star of a cluster also sends its light
    /// and a share of its wind, most of that to whoever pulls hardest.
    fn shine(&mut self, share: f64) -> (Shine, Vec<Matter>) {
        let lit = self.kind.burns() && self.bound.is_some();
        let heat = if lit {
            self.laws.radiance(self.heat) * share
        } else {
            0.0
        };
        let shed = if lit {
            self.laws.shed(self.matter.mass(), self.heat) * share
        } else {
            0.0
        };
        let body = Body {
            at: self.at,
            mass: self.weight(),
        };
        let weights: Vec<f64> = self
            .near
            .iter()
            .map(|other| {
                let far = length((span(other.at, self.at) / GRAIN, 1.0));
                other.weight / (far * far)
            })
            .collect();
        let winds = if shed > 0.0 && weights.iter().any(|weight| *weight > 0.0) {
            self.matter.take(shed).split(&weights)
        } else {
            Vec::new()
        };
        let shine = Shine {
            star: self.id,
            heat,
            pull: Well::of(body, self.speed),
        };
        (shine, winds)
    }
}

impl AddAssign<Bulk> for Star {
    /// Takes in a star it met: the two are one from now on. A white dwarf
    /// sinks to the middle of one that has hydrogen.
    fn add_assign(&mut self, other: Bulk) {
        let both = self.bulk() + other;
        self.matter = both.matter;
        self.heat = both.heat;
        self.at = both.at;
        self.speed = both.speed;
        self.ghost = both.ghost;
        self.swell = both.swell;
        self.ash = both.ash;
        if self.kind == Kind::Dwarf && buried(self.matter.mass(), self.matter.hydrogen) {
            self.kind = Kind::Giant;
        }
        self.relight();
    }
}

/// A star's own timer: time to move, burn and say where it is.
#[acton_message]
struct Beat;

/// A star tells its region its two vectors, what it is and how heavy.
#[acton_message]
#[derive(Copy)]
struct Where {
    star: u32,
    // Where it is and how hard it pulls.
    body: Body,
    speed: Point,
    bend: Point,
    kind: Kind,
    // The matter it holds.
    mass: f64,
    // How many seconds it goes on before it says so again.
    next: f64,
}

/// The answer: everything that pulls on the star, except for the bodies
/// it `names`, which say so themselves, and who is close to its way.
#[acton_message]
struct Around {
    pulls: Pulls,
    names: Vec<(u32, Well)>,
    near: Arc<[Neighbour]>,
}

/// A region tells a star of its own to move to another: into a cluster
/// inside it, or out of one that has no hold on it any more.
#[acton_message]
struct Move {
    to: Arc<ActorHandle>,
    // The number of the cluster it moves into.
    cluster: Option<u32>,
}

/// A star is moving, and is no longer supervised here. Says which actor
/// that was, because the star may be back as another one by the time this
/// arrives.
#[acton_message]
struct Left {
    star: u32,
    actor: Ern,
    cluster: Option<u32>,
}

/// A star hands itself over to the region it moves to.
#[acton_message]
#[derive(Copy)]
struct Enrol {
    star: u32,
    life: u32,
    kind: Kind,
    bulk: Bulk,
}

/// What a body sends each body close by on its beat: where it is, how
/// heavy and how fast, which is how it pulls, and its light.
#[acton_message]
#[derive(Copy)]
struct Shine {
    star: u32,
    heat: f64,
    pull: Well,
}

/// Matter a star sheds onto a neighbour, or gas that falls onto a star.
#[acton_message]
#[derive(Copy)]
struct Wind {
    matter: Matter,
}

/// A supernova reaches a star: heat, matter, and a push.
#[acton_message]
#[derive(Copy)]
struct Shock {
    heat: f64,
    matter: Matter,
    kick: Point,
}

/// A star exploded and gives its region all it throws off.
#[acton_message]
#[derive(Copy)]
struct Burst {
    star: u32,
    at: Point,
    heat: f64,
    // How many times as far and as hard as a nova it strikes.
    might: f64,
    matter: Matter,
}

/// A cluster tells the region around it of an explosion inside, for the
/// stars out there that are near.
#[acton_message]
#[derive(Copy)]
struct Blast {
    at: Point,
    heat: f64,
    might: f64,
}

/// The region two stars are in tells one that it met the other and is
/// to become part of it.
#[acton_message]
struct Fuse {
    star: u32,
    into: Arc<ActorHandle>,
}

/// A star gives everything it is to the star it met.
#[acton_message]
#[derive(Copy)]
struct Absorb {
    bulk: Bulk,
    // What it was.
    kind: Kind,
}

/// A star is no more, and nothing is to be started in its place. Goes
/// outwards to the sky, which hands out the numbers of stars. Says which
/// cluster the star was in, because its number may have gone to another
/// star by the time this arrives.
#[acton_message]
#[derive(Copy)]
struct Gone {
    star: u32,
    cluster: Option<u32>,
}

/// A star stopped and leaves its region what it still held.
#[acton_message]
#[derive(Copy)]
struct Stopped {
    star: u32,
    remains: Remains,
}

/// What is left of a star: what the one started in its place begins as,
/// or only gas.
#[derive(Clone, Copy, Debug, Default)]
struct Remains {
    kind: Kind,
    matter: Matter,
    ash: f64,
    ghost: f64,
}

/// Heat from the onlooker.
#[acton_message]
#[derive(Copy)]
struct Heat {
    heat: f64,
}

/// A star's own timer: its fuse has run out.
#[acton_message]
struct Blow;

#[acton_message]
struct Describe;

impl Request for Describe {
    type Response = Portrait;
}

/// A star started and tells its region its handle.
#[acton_message]
struct Arrived {
    star: u32,
    handle: Arc<ActorHandle>,
}

/// A region tells a star it started the laws, and one that it started
/// again where the star before it was, how that moved and what it left.
#[acton_message]
#[derive(Copy)]
struct Welcome {
    laws: Laws,
    at: Point,
    speed: Point,
    remains: Option<Remains>,
}

/// New laws, for everyone.
#[acton_message]
#[derive(Copy)]
struct Decree(Laws);

#[acton_message]
struct Decreed;

impl Request for Decree {
    type Response = Decreed;
}

/// The onlooker pours heat into some stars. A region passes it on to
/// its stars and to the clusters in it that have the others.
#[acton_message]
struct Pour {
    stars: Vec<u32>,
    heat: f64,
}

#[acton_message]
struct Find(u32);

/// Where a star is to be found.
#[acton_message]
enum Found {
    /// Here it is.
    Star(Arc<ActorHandle>),
    /// This cluster knows.
    Within(Arc<ActorHandle>),
    /// No star has that number.
    Nobody,
}

impl Request for Find {
    type Response = Found;
}

/// A star that forms asks its region for gas.
#[acton_message]
struct Gather {
    star: u32,
    mass: f64,
    handle: Arc<ActorHandle>,
}

#[acton_message]
#[derive(Copy)]
struct Gathered(Matter);

/// Matter nobody holds any more.
#[acton_message]
#[derive(Copy)]
struct Fallback(Matter);

/// A cluster started and tells the region around it its handle.
#[acton_message]
struct Opened {
    cluster: u32,
    handle: Arc<ActorHandle>,
}

/// A cluster tells the region around it what its stars add up to.
#[acton_message]
#[derive(Copy)]
struct Roamed {
    cluster: u32,
    hub: Gathering,
    closing: bool,
}

/// The sky tells a cluster of all the others out there, which pull on its
/// stars.
#[acton_message]
struct Outside(Arc<Atlas>);

/// A cluster has gas enough for a new star and asks for a number no
/// star has.
#[acton_message]
#[derive(Copy)]
struct Want {
    cluster: u32,
    stars: u32,
}

/// The answer: a number for a new star.
#[acton_message]
#[derive(Copy)]
struct Grant {
    star: u32,
    life: u32,
}

/// A cluster lost its last star and stops. The region around it takes
/// its gas.
#[acton_message]
#[derive(Copy)]
struct Dissolved {
    cluster: u32,
    matter: Matter,
}

/// A region's own timers: time for gas to fall onto its stars, and time
/// to look at what its stars add up to.
#[acton_message]
struct Rain;

#[acton_message]
struct Survey;

/// Asks the sky to let its first stars shine as soon as so many of them
/// have started.
#[acton_message]
struct FirstLight(u32);

/// They shine.
#[acton_message]
struct Lights;

impl Request for FirstLight {
    type Response = Lights;
}

#[acton_message]
struct Audit;

/// What a region holds: its gas, the mass and number of its stars, and
/// the clusters in it with the number of theirs.
#[acton_message]
struct Ledger {
    gas: Matter,
    stars: f64,
    members: u32,
    bound: u32,
    clusters: Vec<Arc<ActorHandle>>,
}

impl Request for Audit {
    type Response = Ledger;
}

/// A region forms a new star this long after the old one stopped. The
/// limit is far above what a sky can do, so no region gives up.
const PATIENCE: RestartLimiterConfig = RestartLimiterConfig {
    enabled: true,
    max_restarts: 1_000_000,
    window_secs: 1,
    initial_backoff_ms: 700,
    max_backoff_ms: 700,
    backoff_multiplier: 1.0,
};

/// How many messages can wait for a region: as many as there are.
///
/// A region waits for others to take what it sends them. Were they to wait
/// for it as well, because it has no room, both would wait forever.
const ROOM: usize = usize::MAX;

/// How many messages a region handles before it lets others go on. Its
/// stars each have one to handle at a time, and every one of them sends the
/// region another.
const SITTING: usize = 1024;

/// How a region is set up, whether it is the sky or a cluster.
const fn regional(config: ActorConfig) -> ActorConfig {
    let config = config.with_inbox_capacity(ROOM);
    match TurnBudget::new(SITTING) {
        Some(sitting) => config.with_turn_budget(sitting),
        None => config,
    }
}

/// How often a region looks at what its stars add up to.
const TICK: Duration = Duration::from_millis(400);

/// How long a region waits for a star it told to move before it listens
/// to it again.
const PATIENT: Duration = Duration::from_secs(3);

/// Two stars that meet within this many seconds are together already.
const SOON: f64 = 0.03;

/// How long after two stars were to become one they may meet others, in
/// case that has come to nothing.
const BEAT_LATE: Duration = Duration::from_millis(200);

/// After this many looks a cluster with fewer stars than this is none.
const SETTLED: u32 = 20;
const FEW: usize = 4;

/// How many of the bodies closest to it a star pulls on, and lights, by
/// itself. The pull of everything else reaches it through its region.
const CLOSEST: usize = 4;

/// How close a cluster has to be for a star to follow where it goes.
const CLOSE_BY: f64 = 0.25;

/// How far a cluster looks for the bodies close to one of its stars.
const VICINITY: f64 = 3.0 * GRAIN;

/// How many times its size a cluster takes stars in, and how far out it
/// lets go of one that is too fast to come back. A disc filled evenly
/// ends at 1.4 times its size. Were the first much more, a cluster would
/// grow by its own reach and not by its gravity.
const REACH: f64 = 1.6;
const FAR: f64 = 3.0;

/// How much harder than its own cluster another has to pull on a star
/// for that star to be let go.
const TIDAL: f64 = 1.5;

/// How many singularities a cluster lets pull on its stars each by
/// itself.
const GIANTS: usize = 4;

/// How many of the stars near a supernova take its heat and its matter.
/// The others near it are only pushed away.
const TOUCHED: usize = 6;

/// How many stars the gas between the stars can gather into at a time.
const LITTER: u32 = 5;

const fn strategy(care: Care) -> SupervisionStrategy {
    match care {
        Care::OneForOne => SupervisionStrategy::OneForOne,
        Care::OneForAll => SupervisionStrategy::OneForAll,
        Care::RestForOne => SupervisionStrategy::RestForOne,
    }
}

/// Sends a message without minding whether anyone is there to get it.
async fn tell(to: &ActorHandle, message: impl ActonMessage + 'static) {
    to.create_envelope(None).try_send(message).await.ok();
}

/// Sends a message that carries matter. If nobody is there to get it, the
/// matter is added to `lost`.
async fn carry(
    to: &ActorHandle,
    message: impl ActonMessage + 'static,
    matter: Matter,
    lost: &mut Matter,
) {
    if to.create_envelope(None).try_send(message).await.is_err() {
        *lost += matter;
    }
}

/// Gives matter that reached nobody to whoever keeps what nobody holds:
/// its region, as gas.
async fn recover(keeper: Option<&ActorHandle>, lost: Matter) {
    if let (Some(keeper), true) = (keeper, lost.mass() > 0.0) {
        tell(keeper, Fallback(lost)).await;
    }
}

/// Lights the fuse of a star: its supernova follows in a moment.
fn ignite(actor: &mut ManagedActor<Started, Star>) {
    let model = &mut actor.model;
    if model.stage != Stage::Alive {
        return;
    }
    model.stage = Stage::Teetering;
    let wait = model.laws.fuse_of(&mut model.dice);
    // The timer keeps running when its handle is dropped.
    drop(actor.handle().send_after(Blow, wait));
}

/// Lights the fuse of a star or a white dwarf that has reached the
/// limit. Nothing else explodes of heat.
fn kindle(actor: &mut ManagedActor<Started, Star>) {
    let model = &actor.model;
    if overloaded(model.heat) && model.kind.heats() {
        ignite(actor);
    }
}

/// The dice of one star: the same for the same sky, number and life.
fn dice_of(seed: u32, star: u32, life: u32) -> Dice {
    Dice::new(u64::from(seed) << 40 ^ u64::from(life) << 24 ^ u64::from(star) ^ 0x5354_4152)
}

/// On each beat a star moves by its own velocity, lives on by what it
/// is, says where it is, and sends each body close by its pull and its
/// light.
fn beat(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let watch = watch.clone();
    star.mutate_on::<Beat>(move |actor, _| {
        watch.count();
        let now = Instant::now();
        let model = &mut actor.model;
        if !model.stage.lives() {
            return Reply::ready();
        }
        let usual = model.laws.beat_of(model.pace);
        let since = model
            .beat_at
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        model.beat_at = Some(now);
        watch.beaten(
            model
                .due
                .map_or(Duration::ZERO, |due| now.saturating_duration_since(due)),
        );
        let seconds = since.as_secs_f64().min(2.0);
        model.coast(now);
        let share = (seconds / usual.as_secs_f64().max(1e-6)).min(1.5);
        let was = model.kind;
        let (collapses, gas) = model.age(share, now);
        if (was, model.kind) == (Kind::Giant, Kind::Dwarf) && gas.mass() > 0.0 {
            watch.report(Sighting::Shed {
                star: model.id,
                matter: gas,
            });
        }
        model.beats = model.beats.saturating_add(1);
        watch.report(model.looks());
        // A fast star says where it is more often,
        // and so does one that something heavy pulls round.
        let next = stride(usual, model.speed, length(model.bend));
        model.due = Some(now + next);
        let here = Where {
            star: model.id,
            body: Body {
                at: model.at,
                mass: model.weight(),
            },
            speed: model.speed,
            bend: model.bend,
            kind: model.kind,
            mass: model.matter.mass(),
            next: next.as_secs_f64(),
        };
        let (shine, winds) = model.shine(share);
        let near = Arc::clone(&model.near);
        let (region, sky) = (model.region.clone(), model.sky.clone());
        if collapses {
            ignite(actor);
        }
        kindle(actor);
        drop(actor.handle().send_after(Beat, next));
        Reply::pending(async move {
            let mut lost = gas;
            for (nth, other) in near.iter().enumerate() {
                tell(&other.handle, shine).await;
                let wind = winds.get(nth).copied().unwrap_or_default();
                if wind.mass() > 0.0 {
                    carry(&other.handle, Wind { matter: wind }, wind, &mut lost).await;
                }
            }
            if let Some(region) = &region {
                tell(region, here).await;
            }
            recover(region.as_deref().or(sky.as_deref()), lost).await;
        })
    });
}

/// What reaches a star from other bodies. Each of these messages is the
/// only way its velocity ever changes.
fn receive(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let count = watch.clone();
    star.mutate_on::<Around>(move |actor, ctx| {
        count.count();
        let around = ctx.message();
        let model = &mut actor.model;
        if model.stage.lives() {
            let since = model.moved(Instant::now());
            let mut news = around.pulls.clone();
            news.pass(-since);
            let names = around.names.iter();
            let names: Vec<(u32, Well)> = names
                .map(|(star, well)| (*star, well.later(-since)))
                .collect();
            model.pulls.renew(news, &names);
            model.near = Arc::clone(&around.near);
        }
        Reply::ready()
    });
    let count = watch.clone();
    star.mutate_on::<Shine>(move |actor, ctx| {
        count.count();
        let shine = *ctx.message();
        let model = &mut actor.model;
        if model.stage.lives() {
            let since = model.moved(Instant::now());
            model.pulls.hear(shine.star, shine.pull.later(-since));
            if shine.heat > 0.0 && model.kind.heats() {
                model.warm(shine.heat, Instant::now());
                kindle(actor);
            }
        }
        Reply::ready()
    });
    let count = watch.clone();
    star.mutate_on::<Wind>(move |actor, ctx| {
        count.count();
        actor.model.matter += ctx.message().matter;
        Reply::ready()
    });
    let report = watch.clone();
    star.mutate_on::<Shock>(move |actor, ctx| {
        report.count();
        let shock = *ctx.message();
        let model = &mut actor.model;
        model.matter += shock.matter;
        if model.stage.lives() {
            model.shocks = model.shocks.saturating_add(1);
            model.coast(Instant::now());
            model.speed = (model.speed.0 + shock.kick.0, model.speed.1 + shock.kick.1);
            if model.kind.heats() {
                model.warm(shock.heat, Instant::now());
            }
            report.report(model.looks());
            kindle(actor);
        }
        Reply::ready()
    });
    let report = watch.clone();
    star.mutate_on::<Heat>(move |actor, ctx| {
        report.count();
        let model = &mut actor.model;
        if model.stage.lives() {
            let now = Instant::now();
            model.warm(ctx.message().heat, now);
            model.coast(now);
            report.report(model.looks());
            kindle(actor);
        }
        Reply::ready()
    });
    let report = watch.clone();
    star.mutate_on::<Absorb>(move |actor, ctx| {
        report.count();
        let Absorb { mut bulk, kind } = *ctx.message();
        let model = &mut actor.model;
        if !model.stage.lives() {
            // Whoever keeps what it leaves gets this as well.
            model.matter += bulk.matter;
            return Reply::ready();
        }
        let gas = bulk
            .matter
            .take(spilt(model.kind, kind) * bulk.matter.mass());
        model.coast(Instant::now());
        *model += bulk;
        report.report(model.looks());
        let keeper = model.region.clone().or_else(|| model.sky.clone());
        kindle(actor);
        Reply::pending(async move { recover(keeper.as_deref(), gas).await })
    });
}

/// When its fuse runs out a star explodes. It forges heavy elements, gives
/// its region everything it throws off, and stops. If its core outlasts
/// that, its region starts it again as what it has become. How heavy the
/// core is decides whether this is a nova or a supernova.
fn explode(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let watch = watch.clone();
    star.mutate_on::<Blow>(move |actor, _| {
        watch.count();
        let me = actor.handle().clone();
        let model = &mut actor.model;
        if model.stage != Stage::Teetering {
            return Reply::ready();
        }
        model.stage = Stage::Ended;
        let mass = model.matter.mass();
        let core = model.core();
        let left = remnant(model.kind, mass, core);
        model.matter.forge(forged(model.kind, mass));
        watch.report(Sighting::Burst {
            star: model.id,
            matter: model.matter,
            kind: model.kind,
            supernova: collapses(core),
        });
        let matter = model.matter.bare(left.map_or(0.0, |(_, mass)| mass));
        model.kind = left.map_or(Kind::Star, |(kind, _)| kind);
        if left.is_none() {
            model.ash = 0.0;
        }
        let burst = Burst {
            star: model.id,
            at: model.at,
            heat: model.laws.blast(mass),
            might: might(core),
            matter,
        };
        let (region, sky) = (model.region.clone(), model.sky.clone());
        Reply::pending(async move {
            let mut lost = Matter::default();
            if let Some(region) = &region {
                carry(region, burst, matter, &mut lost).await;
            }
            recover(sky.as_deref(), lost).await;
            // Its region starts another in its place once this one has
            // stopped.
            tell(&me, SystemSignal::Terminate).await;
        })
    });
}

/// Follows new laws and describes itself when asked.
fn attend(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let count = watch.clone();
    star.mutate_on::<Decree>(move |actor, ctx| {
        count.count();
        actor.model.laws = ctx.message().0;
        Reply::ready()
    });
    let count = watch.clone();
    star.mutate_on::<Describe>(move |actor, ctx| {
        count.count();
        let name = actor.handle().id().to_string();
        let model = &mut actor.model;
        if model.stage != Stage::Forming {
            model.warm(0.0, Instant::now());
        }
        let portrait = Portrait {
            star: model.id,
            life: model.life,
            bound: model.bound,
            kind: model.kind,
            matter: model.matter,
            core: model.core(),
            ghost: model.ghost,
            speed: length(model.speed),
            heat: model.heat,
            light: model.light,
            blast: model.laws.blast(model.matter.mass()),
            beats: model.beats,
            shocks: model.shocks,
            neighbours: u32::try_from(model.near.len()).unwrap_or(u32::MAX),
            name,
        };
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(portrait).await })
    });
}

/// How hot a star is that has just gathered this much matter: not yet
/// as hot as it will get.
fn newborn(matter: Matter) -> f64 {
    0.3 * matter.mass()
}

/// What a star does when it stops, whatever it was: it leaves its region
/// what it still held.
fn farewell(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let watch = watch.clone();
    star.after_stop(move |actor| {
        // The mailbox is empty by now, so this is everything.
        let model = &actor.model;
        // A star that moves is still to be seen, and one that became part
        // of another was reported as that.
        if model.stage != Stage::Leaving {
            watch.report(Sighting::Faded(model.id));
        }
        let matter = model.matter;
        let stopped = Stopped {
            star: model.id,
            remains: Remains {
                kind: model.kind,
                matter,
                ash: model.ash,
                ghost: model.ghost,
            },
        };
        // One that has moved has nobody here to tell.
        let (region, sky) = (model.region.clone(), model.sky.clone());
        async move {
            let mut lost = matter;
            if let Some(region) = region {
                lost = Matter::default();
                // A cluster that dissolved is gone before its last stars.
                carry(&region, stopped, matter, &mut lost).await;
            }
            recover(sky.as_deref(), lost).await;
        }
    });
}

/// Everything a star can do, free or in a cluster.
fn equip(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    farewell(star, watch);
    roam(star, watch);
    fuse(star, watch);
    settle(star, watch);
    beat(star, watch);
    receive(star, watch);
    explode(star, watch);
    attend(star, watch);
}

/// Moves to another region: the star has itself released from
/// supervision here, hands everything it is to the other region, which
/// starts it again under its own, and stops.
fn roam(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let watch = watch.clone();
    star.mutate_on::<Move>(move |actor, ctx| {
        watch.count();
        let Move { to, cluster } = ctx.message().clone();
        let me = actor.handle().clone();
        let model = &mut actor.model;
        if model.stage != Stage::Alive {
            return Reply::ready();
        }
        let Some(region) = model.region.take() else {
            return Reply::ready();
        };
        model.stage = Stage::Leaving;
        model.warm(0.0, Instant::now());
        let star = model.id;
        let enrol = Enrol {
            star,
            life: model.life,
            kind: model.kind,
            bulk: model.bulk(),
        };
        model.matter = Matter::default();
        let (watch, sky) = (watch.clone(), model.sky.clone());
        Reply::pending(async move {
            let matter = enrol.bulk.matter;
            let mut lost = Matter::default();
            // It cannot be released when its region is starting it again
            // anyway, or is gone.
            if region.release(&me.id()).await.is_ok() {
                let left = Left {
                    star,
                    actor: me.id(),
                    cluster,
                };
                // The sky is to hear of it from this star first, and from
                // the cluster it goes to or comes from after that.
                if cluster.is_some() {
                    tell(&region, left).await;
                    carry(&to, enrol, matter, &mut lost).await;
                    if lost.mass() > 0.0 {
                        tell(&region, Gone { star, cluster }).await;
                    }
                } else {
                    carry(&to, enrol, matter, &mut lost).await;
                    tell(&region, left).await;
                }
            } else {
                lost = matter;
            }
            if lost.mass() > 0.0 {
                watch.report(Sighting::Faded(star));
                recover(sky.as_deref(), lost).await;
            }
            tell(&me, SystemSignal::Terminate).await;
        })
    });
}

/// Becomes part of a star it met, with everything it is.
fn fuse(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let watch = watch.clone();
    star.mutate_on::<Fuse>(move |actor, ctx| {
        watch.count();
        let Fuse { star: other, into } = ctx.message().clone();
        let me = actor.handle().clone();
        let model = &mut actor.model;
        if model.stage != Stage::Alive || other == model.id {
            return Reply::ready();
        }
        model.stage = Stage::Leaving;
        model.warm(0.0, Instant::now());
        let (star, bulk, kind) = (model.id, model.bulk(), model.kind);
        model.matter = Matter::default();
        watch.report(Sighting::Merged { star, into: other });
        let (region, sky) = (model.region.take(), model.sky.clone());
        Reply::pending(async move {
            let mut lost = Matter::default();
            carry(&into, Absorb { bulk, kind }, bulk.matter, &mut lost).await;
            recover(sky.as_deref(), lost).await;
            if let Some(region) = region {
                // Nobody is to start another star in its place.
                if region.release(&me.id()).await.is_ok() {
                    let gone = Gone {
                        star,
                        cluster: None,
                    };
                    tell(&region, gone).await;
                }
            }
            tell(&me, SystemSignal::Terminate).await;
        })
    });
}

/// A star's place under the supervision of a region.
#[derive(Clone, Debug)]
struct Place {
    bound: Option<(u32, u32)>,
    seed: u32,
    extent: Extent,
    // The star as it joined, or as the region formed it.
    first: Enrol,
    region: Arc<ActorHandle>,
    sky: Arc<ActorHandle>,
    watch: Watch,
}

impl Place {
    /// How to build the star of this place, each time its region starts
    /// one: first the star that joined, then whatever comes after it.
    fn blueprint(self) -> impl Fn(&mut ManagedActor<Idle, Star>) + Send + Sync + 'static {
        let starts = AtomicU32::new(0);
        move |star| {
            let again = starts.fetch_add(1, Ordering::Relaxed);
            let life = self.first.life.saturating_add(again);
            let mut dice = dice_of(self.seed, self.first.star, life);
            let model = &mut star.model;
            model.id = self.first.star;
            model.life = life;
            model.pace = dice.swing();
            model.dice = dice;
            model.extent = self.extent;
            model.region = Some(self.region.clone());
            model.sky = Some(self.sky.clone());
            model.bound = self.bound;
            model.joined = again == 0;
            if model.joined {
                let bulk = self.first.bulk;
                model.kind = self.first.kind;
                model.matter = bulk.matter;
                model.heat = bulk.heat;
                model.ghost = bulk.ghost;
                model.swell = bulk.swell;
                model.ash = bulk.ash;
                model.at = bulk.at;
                model.speed = bulk.speed;
            }

            self.announce(star);
            equip(star, &self.watch);
        }
    }

    /// Tells the region the handle of a star that started.
    fn announce(&self, star: &mut ManagedActor<Idle, Star>) {
        let (place, region) = (self.first.star, self.region.clone());
        star.after_start(move |actor| {
            let (me, region) = (actor.handle().clone(), region.clone());
            async move {
                let arrived = Arrived {
                    star: place,
                    handle: Arc::new(me.clone()),
                };
                tell(&region, arrived).await;
            }
        });
    }
}

/// Begins to live. A star that joined goes on as it was. One that is
/// started where another stopped goes on from there: as what that one
/// left, or as a new star once it has gathered gas.
fn settle(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let seen = watch.clone();
    star.mutate_on::<Welcome>(move |actor, ctx| {
        seen.count();
        let Welcome {
            laws,
            at,
            speed,
            remains,
        } = *ctx.message();
        let me = actor.handle().clone();
        let model = &mut actor.model;
        model.laws = laws;
        if !model.joined {
            (model.at, model.speed) = (at, speed);
            if let Some(remains) = remains {
                model.kind = remains.kind;
                model.matter += remains.matter;
                model.ash = remains.ash;
                model.ghost = remains.ghost;
                // It is white hot when it forms, and cools from there.
                model.heat = 0.8;
            }
        }
        if model.joined || remains.is_some() {
            awake(actor, &seen);
            return Reply::ready();
        }
        let rank = model.dice.roll();
        let gather = Gather {
            star: model.id,
            mass: model.laws.appetite(rank),
            handle: Arc::new(me),
        };
        let region = model.region.clone();
        Reply::pending(async move {
            if let Some(region) = region {
                tell(&region, gather).await;
            }
        })
    });
    let seen = watch.clone();
    star.mutate_on::<Gathered>(move |actor, ctx| {
        seen.count();
        let model = &mut actor.model;
        model.matter += ctx.message().0;
        model.heat = newborn(model.matter);
        awake(actor, &seen);
        Reply::ready()
    });
}

/// Lights a star and sets off its beat.
fn awake(actor: &mut ManagedActor<Started, Star>, watch: &Watch) {
    let model = &mut actor.model;
    model.appear(watch);
    let first = model.laws.beat_of(model.pace).mul_f64(model.dice.roll());
    model.due = Some(Instant::now() + first);
    drop(actor.handle().send_after(Beat, first));
    kindle(actor);
}

/// Tells a star that meets another to become part of it, once they are
/// together.
async fn joined(meeting: Option<(Arc<ActorHandle>, Fuse, Duration)>) {
    match meeting {
        Some((goes, fuse, Duration::ZERO)) => tell(&goes, fuse).await,
        Some((goes, fuse, wait)) => drop(goes.send_after(fuse, wait)),
        None => {}
    }
}

/// Two stars meet: the one that goes, the one it becomes part of, and in
/// how many seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Meeting {
    goes: u32,
    stays: u32,
    when: f64,
}

/// A body that is close to a star, or will be before that says again
/// where it is.
#[derive(Clone, Copy, Debug)]
struct Passer {
    star: u32,
    // Where it is by now, how fast it moves, how it pulls and what it is.
    well: Well,
    kind: Kind,
    // In how many seconds they are closest, and how far apart then.
    when: f64,
    far: f64,
}

/// What a star last said of itself to its region.
#[derive(Clone, Copy, Debug)]
struct Told {
    // Where it was, how fast it moved, and how it pulls.
    well: Well,
    bend: Point,
    kind: Kind,
    when: Instant,
}

/// What a region has to do with a star.
#[derive(Clone, Debug, Default)]
struct Charted {
    // It is about to become one with another, and until when.
    fated: Option<Instant>,
    // The bodies it pulls on by itself, and those that pull on it so.
    pulls: Vec<u32>,
    pulled: Vec<u32>,
    // Where it was and how heavy when the region last added itself up,
    // if it was there.
    counted: Option<Body>,
}

/// The stars of a region, as each last said where it was.
#[derive(Clone, Debug, Default)]
struct Chart {
    swarm: Swarm<Told>,
    moves: Numbered<Charted>,
}

impl Told {
    /// Where the star is by now, how fast it moves and how it pulls.
    fn by(&self, now: Instant) -> Well {
        let (at, since) = (self.well.body.at, now.saturating_duration_since(self.when));
        // One that has not been heard of for long may be anywhere.
        let since = since.as_secs_f64().min(1.0);
        let (speed, half) = (self.well.speed, scaled(self.bend, since / 2.0));
        let at = plus(at, scaled(plus(speed, half), since));
        let mass = self.well.body.mass;
        Well {
            body: Body { at, mass },
            speed: plus(speed, scaled(half, 2.0)),
            ..self.well
        }
    }
}

impl Charted {
    /// Whether it is about to become one with another.
    fn taken(&self, now: Instant) -> bool {
        self.fated.is_some_and(|until| now < until)
    }
}

impl Chart {
    fn hear(&mut self, here: &Where, now: Instant) {
        let told = Told {
            well: Well::of(here.body, here.speed),
            bend: here.bend,
            kind: here.kind,
            when: now,
        };
        self.swarm.place(here.star, here.body.at, told);
        self.moves.entry(here.star).or_default();
    }

    /// How this star pulls by now.
    fn well(&self, star: u32, now: Instant) -> Option<Well> {
        self.swarm.get(star).map(|told| told.by(now))
    }

    fn forget(&mut self, star: u32) {
        self.swarm.remove(star);
        self.moves.remove(&star);
    }

    /// The other stars that come within `radius` of this one before it
    /// says again where it is, the closest first.
    fn near(&self, here: &Where, radius: f64, now: Instant) -> Vec<Passer> {
        let mut near = self.passing((here.body.at, here.speed), here.next, radius, now);
        near.retain(|other| other.star != here.star);
        near
    }

    /// The stars that come within `radius` of a way in the next `ahead`
    /// seconds, the closest first.
    fn passing(&self, way: (Point, Point), ahead: f64, radius: f64, now: Instant) -> Vec<Passer> {
        let mut passing = Vec::new();
        // Each has moved since it was charted, but not far.
        self.swarm.near(way.0, radius + STRIDE, |star, told| {
            let well = told.by(now);
            let (when, far) = approach(way, (well.body.at, well.speed), ahead);
            if far <= radius {
                passing.push(Passer {
                    star,
                    well,
                    kind: told.kind,
                    when,
                    far,
                });
            }
        });
        passing.sort_unstable_by(|a, b| a.far.total_cmp(&b.far).then(a.star.cmp(&b.star)));
        passing
    }

    /// Notes that two stars are about to become one, so that neither is
    /// taken to meet a third before.
    fn promise(&mut self, meeting: Meeting, now: Instant) {
        let until = now + Duration::from_secs_f64(meeting.when) + BEAT_LATE;
        for star in [meeting.goes, meeting.stays] {
            if let Some(charted) = self.moves.get_mut(&star) {
                charted.fated = Some(until);
            }
        }
    }

    /// Notes which bodies a star pulls on by itself from now on, so that
    /// the region does not do it as well.
    fn assign(&mut self, star: u32, others: Vec<u32>) {
        let Some(charted) = self.moves.get_mut(&star) else {
            return;
        };
        // Mostly they are the ones it had before.
        if charted.pulls == others {
            return;
        }
        for other in std::mem::replace(&mut charted.pulls, others.clone()) {
            if let Some(charted) = self.moves.get_mut(&other) {
                charted.pulled.retain(|puller| *puller != star);
            }
        }
        for other in others {
            if let Some(charted) = self.moves.get_mut(&other) {
                charted.pulled.push(star);
            }
        }
    }

    /// The bodies that pull on this star by themselves.
    fn pullers(&self, star: u32) -> Vec<u32> {
        let pulled = self.moves.get(&star).map(|charted| &charted.pulled);
        pulled
            .into_iter()
            .flatten()
            .filter(|other| self.moves.contains_key(other))
            .copied()
            .collect()
    }

    /// What the stars add up to. It keeps in mind what it counted.
    fn count(&mut self) -> Gathering {
        for (star, charted) in &mut self.moves {
            charted.counted = self.swarm.get(*star).map(|told| told.well.body);
        }
        self.gathering()
    }

    /// What of that is left without some of the stars.
    ///
    /// Each is taken out as it was counted. Taken out where it is now, a
    /// heavy one would leave some of its weight behind on the other side,
    /// and stars there would seem to be pushed away from it.
    fn rest<'a>(&self, hub: Body, gone: impl IntoIterator<Item = &'a u32>) -> Body {
        gone.into_iter()
            .filter_map(|star| self.moves.get(star)?.counted)
            .fold(hub, Body::without)
    }

    fn gathering(&self) -> Gathering {
        let parts: Vec<(Body, Point)> = self
            .swarm
            .each()
            .map(|(_, told)| (told.well.body, told.well.speed))
            .collect();
        gathered(&parts)
    }

    /// The heaviest singularities among them.
    fn giants(&self) -> Vec<u32> {
        let mut giants: Vec<(u32, f64)> = self
            .swarm
            .each()
            .filter(|(_, told)| told.kind == Kind::Hole)
            .map(|(star, told)| (star, told.well.body.mass))
            .collect();
        giants.sort_by(|(_, a), (_, b)| b.total_cmp(a));
        giants.truncate(GIANTS);
        giants.into_iter().map(|(star, _)| star).collect()
    }

    /// Whether this star has met another: the star that goes, and the
    /// one it becomes part of. A singularity takes in whatever it meets,
    /// a neutron star any star, and otherwise the heavier the lighter.
    fn met(&self, here: &Where, near: &[Passer], now: Instant) -> Option<Meeting> {
        let rank = |kind: Kind| match kind {
            Kind::Star | Kind::Giant | Kind::Dwarf => 0,
            Kind::Neutron => 1,
            Kind::Hole => 2,
        };
        // A singularity takes in any number at a time.
        let taken = |star: u32, kind: Kind| {
            let charted = self.moves.get(&star);
            kind != Kind::Hole && charted.is_some_and(|charted| charted.taken(now))
        };
        if taken(here.star, here.kind) {
            return None;
        }
        near.iter().find_map(|other| {
            let (far, kind, body) = (other.far, other.kind, other.well.body);
            // Only a singularity reaches further, and none is that light.
            let light = here.kind != Kind::Hole && body.mass < HEAVY;
            if light && far > TOUCH || taken(other.star, kind) {
                return None;
            }
            // Nothing is too fast for a singularity.
            let fatal = |kind: Kind, weight: f64, mass: f64| {
                kind == Kind::Hole && far <= tears(weight, mass)
            };
            let then = |well: Well| (well.later(other.when).body, well.speed);
            let one = then(Well::of(here.body, here.speed));
            let two = then(other.well);
            let whirls = here.kind == Kind::Hole
                && kind == Kind::Hole
                && spirals((here.body, here.speed), (body, other.well.speed));
            let meets = far <= HIT
                || fatal(kind, body.mass, here.body.mass)
                || fatal(here.kind, here.body.mass, body.mass)
                || captures(one, two, TOUCH)
                || whirls;
            if !meets {
                return None;
            }
            // Whoever of the two asks, the answer is the same.
            let mine = (rank(here.kind), here.body.mass, here.star);
            let (goes, stays) = if mine < (rank(kind), body.mass, other.star) {
                (here.star, other.star)
            } else {
                (other.star, here.star)
            };
            let when = if whirls { 0.0 } else { other.when };
            Some(Meeting { goes, stays, when })
        })
    }
}

/// A cluster on the map of all of them.
#[derive(Clone, Copy, Debug)]
struct Site {
    cluster: u32,
    hub: Gathering,
    // It takes in no more stars.
    closing: bool,
}

/// All the clusters there are, as they were when it was drawn.
///
/// The sky draws one now and then, and shares it with every cluster.
#[derive(Clone, Debug, Default)]
struct Atlas {
    sites: Masses<Site>,
    drawn: Option<Instant>,
}

impl Atlas {
    fn draw(sites: impl IntoIterator<Item = Site>, now: Instant) -> Self {
        let wells = sites.into_iter().map(|site| (site.hub.well(), site));
        Self {
            sites: Masses::new(wells.collect()),
            drawn: Some(now),
        }
    }

    /// How many seconds old it is.
    fn age(&self, now: Instant) -> f64 {
        self.drawn
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
            .as_secs_f64()
    }

    /// Where this cluster is on it, and how heavy.
    fn site(&self, cluster: u32) -> Option<Body> {
        let mut each = self.sites.each();
        each.find_map(|(well, site)| (site.cluster == cluster).then_some(well.body))
    }
}

/// A star of a region.
#[derive(Clone, Debug, Default)]
struct Member {
    // Nobody is there while it starts, or starts again.
    handle: Option<Arc<ActorHandle>>,
    // Where it was last and how fast, for the one started in its place.
    at: Point,
    speed: Point,
    // The matter it holds.
    mass: f64,
    // What the one before it left.
    remains: Option<Remains>,
    // When it was told to move.
    sent: Option<Instant>,
}

/// A cluster, as the region around it knows it.
#[derive(Clone, Debug, Default)]
struct Inner {
    hub: Gathering,
    // When it last said what it adds up to.
    heard: Option<Instant>,
    handle: Option<Arc<ActorHandle>>,
    // Stars that are to move in once it has started.
    waiting: Vec<u32>,
    // It takes in no more stars.
    closing: bool,
}

/// The first stars of a sky, which begin to shine together.
///
/// Did each begin as it starts, the first would meet and burn while the
/// last still wait for their turn, and so many burning stars would leave
/// little time to start the others.
#[derive(Clone, Debug, Default)]
struct First {
    arrived: u32,
    // How many there will be, and who wants to know when they shine.
    awaited: Option<(u32, OutboundEnvelope)>,
}

/// How many first stars start before the onlooker hears of it again.
const HERALD: u32 = 250;

/// A part of space with stars in it: the whole sky, or a cluster.
#[acton_actor]
struct Region {
    id: u32,
    seed: u32,
    extent: Extent,
    laws: Laws,
    dice: Dice,
    // How the gas between the stars flows. A cluster has none of its own.
    currents: Currents,
    // The region around it. The sky has none.
    around: Option<Arc<ActorHandle>>,
    gas: Matter,
    stars: Numbered<Member>,
    chart: Chart,
    // The clusters in it, and which star is in which. A star it lists
    // here is supervised by that cluster and not by this region.
    clusters: BTreeMap<u32, Inner>,
    homes: Numbered<u32>,
    founded: u32,
    // The numbers no star has, and how often each has been given out.
    spare: BTreeSet<u32>,
    lives: Numbered<u32>,
    // What its stars add up to, and the singularities among them.
    hub: Gathering,
    counted_at: Option<Instant>,
    giants: Vec<u32>,
    // All the clusters, and where on that map this one is, if it is one.
    atlas: Arc<Atlas>,
    site: Option<Body>,
    // Its first stars, for as long as they wait for each other.
    first: Option<First>,
    // Stars that wait for gas to form of.
    hopeful: Vec<Gather>,
    // How many stars it has taken in, and how often it has looked.
    taken: u32,
    looks: u32,
    // It has too little hold on its stars to go on, or has stopped.
    closing: bool,
    gone: bool,
    // What the onlooker was last told: its stars and gas.
    told: (usize, f64, f64),
}

impl Region {
    /// Everything that pulls on a star, and the bodies among that which
    /// tell it so themselves.
    ///
    /// Every body close by pulls by itself, and so does every heavy
    /// singularity. If it does not send this star its pull, because
    /// others are closer to it, the region passes that on. So two that
    /// are close always pull on each other.
    fn pulls(&self, here: &Where, near: &[Passer], now: Instant) -> (Pulls, Vec<(u32, Well)>) {
        let (star, chart, at) = (here.star, &self.chart, here.body.at);
        let names = chart.pullers(star);
        let mut steady = (0.0, 0.0);
        let mut others = Vec::new();
        let mut wells = Vec::new();
        for other in near.iter().filter(|other| !names.contains(&other.star)) {
            if other.well.body.mass > HEAVY || other.far <= VICINITY {
                others.push(other.star);
                wells.push(other.well);
            } else if self.around.is_none() {
                // Out in the sky nobody pulls for the light ones further
                // off.
                steady = other.well.adds(steady, at);
            }
        }
        for giant in &self.giants {
            if *giant != star && !names.contains(giant) && !others.contains(giant) {
                others.push(*giant);
                wells.extend(chart.well(*giant, now));
            }
        }
        // What holds itself together does not expand. Did a cluster count
        // its own mass, it would push itself to the edge of the sky, the
        // harder the heavier the singularity in it.
        let mut mass = self.atlas.sites.mass();
        if self.around.is_some() {
            mass -= self.site.map_or(0.0, |site| site.mass);
            // The rest of a cluster pulls as one mass.
            let hub = self.hub.well();
            let rest = Well {
                body: chart.rest(hub.body, others.iter().chain(&names).chain([&star])),
                ..hub
            };
            let since = self
                .counted_at
                .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
                .as_secs_f64();
            wells.push(rest.later(since));
            steady = plus(steady, self.hub.wake(here.body, here.speed));
        } else {
            mass += wells.iter().map(|well| well.body.mass).sum::<f64>();
        }
        let age = self.atlas.age(now);
        let own = self.site.map(|site| site.at);
        self.atlas.sites.seen(at, own, |well, site| {
            if site.is_some_and(|site| self.around.is_some() && site.cluster == self.id) {
                return;
            }
            let well = well.later(age);
            // Only what is close is somewhere else before the next beat.
            if site.is_some() && span(at, well.body.at) < CLOSE_BY {
                wells.push(well);
            } else {
                steady = well.adds(steady, at);
            }
        });
        let around = apart(at, self.extent, mass);
        let mut pulls = Pulls::along(at, here.speed, here.next, wells);
        let dark = halo(at, self.extent);
        let drag = drag(here.body, here.speed, self.extent);
        for pull in [steady, around, dark, drag] {
            pulls.steady = plus(pulls.steady, pull);
        }
        let as_told = |star: u32| Some((star, chart.well(star, now)?));
        (pulls, names.into_iter().filter_map(as_told).collect())
    }

    /// What pulls inside this cluster: its heaviest singularities, and
    /// all the rest as one mass.
    fn within(&self, now: Instant) -> Vec<Well> {
        let (hub, giants) = (self.hub.well(), &self.giants);
        let rest = Well {
            body: self.chart.rest(hub.body, giants.iter()),
            ..hub
        };
        let giants = giants.iter().filter_map(|star| self.chart.well(*star, now));
        giants.chain([rest]).collect()
    }

    /// The cluster in it that holds this star, if that is too slow to get
    /// away from it.
    ///
    /// A star inside a cluster is one of its own. The pull there says
    /// little, because in the very middle it is nothing at all. Outside
    /// it counts which one pulls the hardest. The next best will not do,
    /// because it would lose the star to the best at once.
    fn holder(&self, here: &Where) -> Option<u32> {
        let (at, now) = (here.body.at, Instant::now());
        let age = self.atlas.age(now);
        let within = |site: &Site, reach: f64| {
            let hub = site.hub.later(age);
            span(hub.body.at, at) <= reach * hub.radius && hub.captures(here.body, here.speed)
        };
        let mut inside: Option<Site> = None;
        let mut close = false;
        self.atlas.sites.seen(at, None, |_, site| {
            let Some(site) = site.filter(|site| !site.closing) else {
                return;
            };
            close |= within(&site, REACH);
            let heavier = inside.is_none_or(|best| site.hub.body.mass > best.hub.body.mass);
            if heavier && within(&site, 1.0) {
                inside = Some(site);
            }
        });
        // Mostly it is close to none of them.
        let hardest = || {
            let open = self.atlas.sites.each().filter(|(_, site)| !site.closing);
            open.map(|(well, site)| (length(well.later(age).field(at)), site))
                .max_by(|(a, _), (b, _)| a.total_cmp(b))
                .map(|(_, held)| held)
                .filter(|site| within(site, REACH))
        };
        let held = inside.or_else(|| if close { hardest() } else { None });
        held.map(|site| site.cluster)
    }

    /// The clusters around this one, or in the sky.
    fn outside(&self) -> impl Iterator<Item = Well> + '_ {
        let own = self.around.as_ref().map(|_| self.id);
        let sites = self.atlas.sites.each();
        sites
            .filter(move |(_, site)| Some(site.cluster) != own)
            .map(|(well, _)| well)
    }

    /// Draws the clusters in this region anew.
    fn draw(&self, now: Instant) -> Atlas {
        let sites = self.clusters.iter().map(|(cluster, inner)| {
            let since = inner
                .heard
                .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
            Site {
                cluster: *cluster,
                hub: inner.hub.later(since.as_secs_f64()),
                closing: inner.closing,
            }
        });
        Atlas::draw(sites, now)
    }

    /// Whether a cluster has no hold on a star of its own any more: it
    /// got away, or something outside pulls harder.
    fn loses(&self, here: &Where) -> bool {
        let (well, at) = (self.hub.well(), here.body.at);
        let far = span(self.hub.body.at, at) / self.hub.radius;
        let own = length(well.field(at));
        let torn = || {
            self.outside()
                .any(|other| length(other.field(at)) > TIDAL * own)
        };
        self.closing || far > FAR && !well.holds(at, here.speed) || far > 1.0 && torn()
    }

    /// Whether a heavier cluster takes this one in.
    fn swallowed(&self) -> bool {
        self.outside()
            .any(|other| other.body.mass > self.hub.body.mass && self.hub.joins(&other))
    }

    /// The bodies this star is to pull on from now on.
    fn assign(&mut self, star: u32, near: &[Passer]) -> Arc<[Neighbour]> {
        let closest: Vec<(u32, Neighbour)> = near
            .iter()
            .filter_map(|other| {
                let neighbour = Neighbour {
                    handle: self.stars.get(&other.star)?.handle.clone()?,
                    at: other.well.body.at,
                    weight: other.well.body.mass,
                };
                Some((other.star, neighbour))
            })
            .take(CLOSEST)
            .collect();
        let others = closest.iter().map(|(other, _)| *other).collect();
        self.chart.assign(star, others);
        closest.into_iter().map(|(_, other)| other).collect()
    }

    /// What tells one star to become part of another, and in how long.
    fn fuse(&self, meeting: Meeting) -> Option<(Arc<ActorHandle>, Fuse, Duration)> {
        let known = |star: u32| self.stars.get(&star)?.handle.clone();
        let (goes, into) = known(meeting.goes).zip(known(meeting.stays))?;
        let wait = if meeting.when > SOON {
            Duration::from_secs_f64(meeting.when)
        } else {
            Duration::ZERO
        };
        let star = meeting.stays;
        Some((goes, Fuse { star, into }, wait))
    }

    /// The stars an explosion of this might at this place reaches, each
    /// with the share of its force that gets there and the push it gives.
    fn struck(&self, at: Point, might: f64) -> Vec<(Arc<ActorHandle>, f64, Point)> {
        let still = (at, (0.0, 0.0));
        self.chart
            .passing(still, 0.0, BLAST * might, Instant::now())
            .into_iter()
            .filter_map(|other| Some((other, self.stars.get(&other.star)?.handle.clone()?)))
            .enumerate()
            .map(|(nth, (Passer { well, kind, .. }, handle))| {
                let body = well.body;
                let force = force(span(at, body.at) / might);
                // Nearest first: the first few take the heat as well.
                let heat = if nth < TOUCHED { force } else { 0.0 };
                // A heavy star is harder to push, and what has collapsed
                // is too small to catch any of the blast.
                let push = if matches!(kind, Kind::Neutron | Kind::Hole) {
                    0.0
                } else {
                    force / (body.mass / COMMON).max(1.0)
                };
                (handle, heat, scaled(shove(at, body.at, push), might))
            })
            .collect()
    }

    /// Tells a star to move into a cluster, or has it wait until that
    /// has started.
    fn send(&mut self, star: u32, cluster: u32) -> Option<(Arc<ActorHandle>, Move)> {
        let inner = self.clusters.get_mut(&cluster)?;
        let member = self.stars.get_mut(&star)?;
        member.sent = Some(Instant::now());
        // It is as good as gone, for the stars around it.
        self.chart.forget(star);
        let Some(to) = inner.handle.clone() else {
            inner.waiting.push(star);
            return None;
        };
        let cluster = Some(cluster);
        Some((member.handle.clone()?, Move { to, cluster }))
    }

    /// Forgets a star for good. Its number is free, which the sky keeps
    /// and a cluster passes outwards.
    fn strike(&mut self, star: u32) -> Option<(Arc<ActorHandle>, Gone)> {
        let known = self.stars.remove(&star).is_some() | self.homes.remove(&star).is_some();
        self.chart.forget(star);
        if !known {
            return None;
        }
        let free = self.free(star);
        if free.is_none() {
            self.spare.insert(star);
        }
        free
    }

    /// What tells the region around a cluster that a number is free.
    fn free(&self, star: u32) -> Option<(Arc<ActorHandle>, Gone)> {
        let cluster = Some(self.id);
        Some((self.around.clone()?, Gone { star, cluster }))
    }

    /// The matter its stars hold.
    fn held(&self) -> f64 {
        self.stars
            .values()
            .map(|member| member.mass + member.remains.map_or(0.0, |left| left.matter.mass()))
            .sum()
    }
}

/// What every region is built with, and what its handlers share.
#[derive(Clone, Debug)]
struct Making {
    care: Care,
    broker: BrokerRef,
    watch: Watch,
}

/// What a cluster begins with.
#[derive(Clone, Debug)]
struct Founding {
    cluster: u32,
    hub: Gathering,
    extent: Extent,
    seed: u32,
    laws: Laws,
    around: Arc<ActorHandle>,
}

impl Making {
    /// How to build a cluster.
    fn blueprint(
        self,
        founding: Founding,
    ) -> impl Fn(&mut ManagedActor<Idle, Region>) + Send + Sync + 'static {
        move |region| {
            let cluster = founding.cluster;
            let model = &mut region.model;
            model.id = cluster;
            model.seed = founding.seed;
            model.extent = founding.extent;
            model.laws = founding.laws;
            model.hub = founding.hub;
            model.around = Some(founding.around.clone());
            model.dice = Dice::new(u64::from(founding.seed) << 32 ^ u64::from(cluster) ^ 0x4355);
            // Clusters do not all rain at the same moment.
            let first = founding.laws.rain.mul_f64(model.dice.roll());
            let around = founding.around.clone();
            region.after_start(move |actor| {
                let (me, around) = (actor.handle().clone(), around.clone());
                drop(me.send_after(Rain, first));
                drop(me.send_after(Survey, TICK));
                async move {
                    let handle = Arc::new(me);
                    tell(&around, Opened { cluster, handle }).await;
                }
            });
            self.equip(region);
        }
    }

    /// Everything a region can do.
    fn equip(&self, region: &mut ManagedActor<Idle, Region>) {
        self.track(region);
        self.part(region);
        self.scatter(region);
        self.keep(region);
        self.adopt(region);
        self.surround(region);
        self.survey(region);
        self.serve(region);
    }

    /// Hears where a star is. Tells it what pulls on it, unless it is to
    /// go elsewhere: into a cluster it has drifted into, out of a cluster
    /// that has lost hold of it, or into a star it has met.
    fn track(&self, region: &mut ManagedActor<Idle, Region>) {
        let making = self.clone();
        region.mutate_on::<Where>(move |actor, ctx| {
            making.watch.count();
            let here = *ctx.message();
            let star = here.star;
            let model = &mut actor.model;
            let Some(member) = model.stars.get_mut(&star) else {
                return Reply::ready();
            };
            let leaving = member
                .sent
                .is_some_and(|since| Instant::now().saturating_duration_since(since) < PATIENT);
            let Some(handle) = member.handle.clone().filter(|_| !leaving) else {
                return Reply::ready();
            };
            let now = Instant::now();
            (member.at, member.speed) = (here.body.at, here.speed);
            member.mass = here.mass;
            model.chart.hear(&here, now);
            if let Some(cluster) = model.holder(&here) {
                let moving = model.send(star, cluster);
                return Reply::pending(async move {
                    if let Some((star, into)) = moving {
                        tell(&star, into).await;
                    }
                });
            }
            if let Some(to) = model.around.clone().filter(|_| model.loses(&here)) {
                if let Some(member) = model.stars.get_mut(&star) {
                    member.sent = Some(Instant::now());
                }
                let out = Move { to, cluster: None };
                return Reply::pending(async move { tell(&handle, out).await });
            }
            // A singularity looks further, for others of its kind.
            let radius = if model.around.is_some() && here.kind != Kind::Hole {
                VICINITY
            } else {
                NEARBY
            };
            let mut near = model.chart.near(&here, radius, now);
            let meeting = model.chart.met(&here, &near, now);
            match meeting {
                // Nobody else is to meet it.
                Some(Meeting { goes, when, .. }) if when <= SOON => {
                    model.chart.forget(goes);
                    near.retain(|other| other.star != goes);
                }
                // They go on until then, but nobody else is to meet them.
                Some(meeting) => model.chart.promise(meeting, now),
                None => {}
            }
            let ending = meeting.and_then(|meeting| model.fuse(meeting));
            // One that swallows others all the time gathers a cluster too.
            let stays = model.chart.moves.contains_key(&star);
            if stays && model.around.is_none() && making.found(actor, &here, &near) {
                return Reply::pending(async move { joined(ending).await });
            }
            let model = &mut actor.model;
            let (pulls, names) = model.pulls(&here, &near, now);
            let around = Around {
                pulls,
                names,
                near: model.assign(star, &near),
            };
            Reply::pending(async move {
                tell(&handle, around).await;
                joined(ending).await;
            })
        });
    }

    /// Founds a cluster around a star if enough others are close to it
    /// that hold each other by their gravity, clear of every other
    /// cluster. Says whether it did.
    fn found(
        &self,
        actor: &mut ManagedActor<Started, Region>,
        here: &Where,
        near: &[Passer],
    ) -> bool {
        let model = &actor.model;
        // A singularity gathers stars from further away the heavier it
        // is, and next to another cluster too as long as that would not
        // swallow the new one at once.
        let (within, reach, room) = if here.kind == Kind::Hole {
            (huddle(here.body.mass), 1.0, 0.0)
        } else {
            (HUDDLE, REACH, CLEARANCE)
        };
        let mut crowd: Vec<(u32, (Body, Point))> = near
            .iter()
            .filter(|other| span(other.well.body.at, here.body.at) <= within)
            .map(|other| (other.star, (other.well.body, other.well.speed)))
            .collect();
        crowd.push((here.star, (here.body, here.speed)));
        if crowd.len() < QUORUM {
            return false;
        }
        let sum = |crowd: &[(u32, (Body, Point))]| {
            let parts: Vec<(Body, Point)> = crowd.iter().map(|(_, part)| *part).collect();
            gathered(&parts)
        };
        let well = sum(&crowd).well();
        crowd.retain(|(_, (body, speed))| well.holds(body.at, *speed));
        let clear = model.clusters.values().all(|inner| {
            let far = span(inner.hub.body.at, well.body.at);
            far - room > inner.hub.radius * reach
        });
        if crowd.len() < QUORUM || !clear {
            return false;
        }

        let me = actor.handle().clone();
        let (cluster, hub) = (model.founded, sum(&crowd));
        let founding = Founding {
            cluster,
            hub,
            extent: model.extent,
            seed: model.seed,
            laws: model.laws,
            around: Arc::new(me.clone()),
        };
        let name = format!("cluster-{cluster}");
        let supervised = ActorConfig::for_supervised_child(name, me, Some(self.broker.clone()))
            .ok()
            .map(|config| {
                // The cluster restarts its stars the way the sky was told.
                // It is not started again itself once it has dissolved.
                regional(config)
                    .with_supervision_strategy(strategy(self.care))
                    .with_restart_policy(RestartPolicy::Transient)
                    .with_restart_limiter(PATIENCE)
            })
            .and_then(|config| {
                let blueprint = self.clone().blueprint(founding);
                actor.supervise_deferred(config, blueprint).ok()
            });
        if supervised.is_none() {
            return false;
        }
        let model = &mut actor.model;
        model.founded = model.founded.saturating_add(1);
        self.watch.report(Sighting::Founded {
            cluster,
            at: hub.body.at,
        });
        let now = Instant::now();
        let inner = Inner {
            hub,
            heard: Some(now),
            ..Inner::default()
        };
        model.clusters.insert(cluster, inner);
        model.atlas = Arc::new(model.draw(now));
        for (star, _) in crowd {
            // The cluster has not started, so each of them waits.
            model.send(star, cluster);
        }
        true
    }

    /// Hears of stars that leave: for another region, for good, or to be
    /// started again.
    fn part(&self, region: &mut ManagedActor<Idle, Region>) {
        let count = self.watch.clone();
        region.mutate_on::<Left>(move |actor, ctx| {
            count.count();
            let Left {
                star,
                actor: who,
                cluster,
            } = ctx.message().clone();
            let model = &mut actor.model;
            let one = model.stars.get(&star).and_then(|it| it.handle.as_ref());
            if one.is_none_or(|one| one.id() != who) {
                return Reply::ready();
            }
            model.chart.forget(star);
            model.stars.remove(&star);
            if let Some(cluster) = cluster {
                model.homes.insert(star, cluster);
            }
            Reply::ready()
        });
        let count = self.watch.clone();
        region.mutate_on::<Gone>(move |actor, ctx| {
            count.count();
            let Gone { star, cluster } = *ctx.message();
            let model = &mut actor.model;
            if cluster.is_some() && model.homes.get(&star) != cluster.as_ref() {
                return Reply::ready();
            }
            let outwards = model.strike(star);
            Reply::pending(async move { outward(outwards).await })
        });
        let count = self.watch.clone();
        region.mutate_on::<Stopped>(move |actor, ctx| {
            count.count();
            let Stopped { star, remains } = *ctx.message();
            let model = &mut actor.model;
            model.chart.forget(star);
            let member = model
                .stars
                .get_mut(&star)
                .filter(|_| remains.kind != Kind::Star);
            if let Some(member) = member {
                (member.handle, member.mass) = (None, 0.0);
                member.remains = Some(remains);
                return Reply::ready();
            }
            model.gas += remains.matter;
            if let Some(member) = model.stars.get_mut(&star) {
                (member.handle, member.mass) = (None, 0.0);
            }
            Reply::ready()
        });
    }

    /// Passes a supernova on to the stars that are near, and keeps the
    /// rest of what it threw off as gas.
    fn scatter(&self, region: &mut ManagedActor<Idle, Region>) {
        let count = self.watch.clone();
        region.mutate_on::<Burst>(move |actor, ctx| {
            count.count();
            let burst = *ctx.message();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            let around = model.around.clone();
            model.chart.forget(burst.star);
            let hit = model.struck(burst.at, burst.might);
            let mut matter = burst.matter;
            let weights: Vec<f64> = hit.iter().map(|(_, force, _)| *force).collect();
            let parts = if hit.is_empty() {
                Vec::new()
            } else {
                matter.take(matter.mass() * EJECTED).split(&weights)
            };
            model.gas += matter;
            Reply::pending(async move {
                let mut lost = Matter::default();
                for ((star, force, kick), matter) in hit.iter().zip(parts) {
                    let shock = Shock {
                        heat: burst.heat * force,
                        matter,
                        kick: *kick,
                    };
                    carry(star, shock, matter, &mut lost).await;
                }
                recover(Some(&me), lost).await;
                if let Some(around) = around {
                    let blast = Blast {
                        at: burst.at,
                        heat: burst.heat,
                        might: burst.might,
                    };
                    tell(&around, blast).await;
                }
            })
        });
        let count = self.watch.clone();
        region.mutate_on::<Blast>(move |actor, ctx| {
            count.count();
            let blast = *ctx.message();
            let hit = actor.model.struck(blast.at, blast.might);
            Reply::pending(async move {
                for (star, force, kick) in &hit {
                    // Its matter stays in the cluster. Out here it is
                    // only felt.
                    let shock = Shock {
                        heat: blast.heat * force,
                        matter: Matter::default(),
                        kick: *kick,
                    };
                    tell(star, shock).await;
                }
            })
        });
    }

    /// Keeps the gas: takes back what falls back, hands it to stars that
    /// form, and lets some of a cluster's fall on the stars that are
    /// there.
    fn keep(&self, region: &mut ManagedActor<Idle, Region>) {
        let count = self.watch.clone();
        region.mutate_on::<Fallback>(move |actor, ctx| {
            count.count();
            actor.model.gas += ctx.message().0;
            Reply::ready()
        });
        let count = self.watch.clone();
        region.mutate_on::<Gather>(move |actor, ctx| {
            count.count();
            actor.model.hopeful.push(ctx.message().clone());
            let me = actor.handle().clone();
            let served = endow(&mut actor.model);
            Reply::pending(async move { endowed(served, &me).await })
        });
        let count = self.watch.clone();
        region.mutate_on::<Rain>(move |actor, _| {
            count.count();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            drop(me.send_after(Rain, model.laws.rain));
            // The heavier a star, the more of the gas it sweeps up.
            let (reached, weights): (Vec<Arc<ActorHandle>>, Vec<f64>) = model
                .stars
                .values()
                .filter(|member| member.mass > 0.0)
                .filter_map(|member| Some((member.handle.clone()?, sweep(member.mass))))
                .unzip();
            let parts = if reached.is_empty() {
                Vec::new()
            } else {
                let falling = RAIN * model.gas.mass();
                model.gas.take(falling).split(&weights)
            };
            Reply::pending(async move {
                let mut lost = Matter::default();
                for (star, matter) in reached.iter().zip(parts) {
                    carry(star, Wind { matter }, matter, &mut lost).await;
                }
                recover(Some(&me), lost).await;
            })
        });
    }

    /// Takes stars in: one that joins, one that started, and one formed
    /// of its own gas under a number it was given.
    fn adopt(&self, region: &mut ManagedActor<Idle, Region>) {
        let making = self.clone();
        region.mutate_on::<Enrol>(move |actor, ctx| {
            making.watch.count();
            let enrol = *ctx.message();
            actor.model.spare.remove(&enrol.star);
            if let Some(cluster) = actor.model.homes.remove(&enrol.star) {
                making.watch.report(Sighting::Thrown {
                    star: enrol.star,
                    cluster,
                });
            }
            let outwards = making.enrol(actor, enrol);
            Reply::pending(async move { outward(outwards).await })
        });
        let making = self.clone();
        region.mutate_on::<Grant>(move |actor, ctx| {
            making.watch.count();
            let outwards = making.form(actor, *ctx.message());
            Reply::pending(async move { outward(outwards).await })
        });
        let making = self.clone();
        region.mutate_on::<FirstLight>(move |actor, ctx| {
            making.watch.count();
            if let Some(first) = &mut actor.model.first {
                first.awaited = Some((ctx.message().0, ctx.reply_envelope()));
            }
            let lit = actor.model.lights();
            Reply::pending(async move { shone(lit).await })
        });
        let making = self.clone();
        region.mutate_on::<Arrived>(move |actor, ctx| {
            making.watch.count();
            let Arrived { star, handle } = ctx.message().clone();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            let laws = model.laws;
            let member = model.stars.entry(star).or_default();
            member.handle = Some(handle.clone());
            if let Some(first) = &mut model.first {
                first.arrived += 1;
                if first.arrived % HERALD == 0 {
                    making.watch.report(Sighting::Waiting(first.arrived));
                }
                let lit = model.lights();
                return Reply::pending(async move { shone(lit).await });
            }
            let remains = member.remains.take();
            let matter = remains.map_or_else(Matter::default, |left| left.matter);
            member.mass += matter.mass();
            if model.around.is_none() && remains.is_none() {
                // The gas between the stars gathers anywhere.
                member.at = model.extent.anywhere(&mut model.dice);
                member.speed = model.currents.at(member.at);
            }
            let welcome = Welcome {
                laws,
                at: member.at,
                speed: member.speed,
                remains,
            };
            Reply::pending(async move {
                let mut lost = Matter::default();
                carry(&handle, welcome, matter, &mut lost).await;
                recover(Some(&me), lost).await;
            })
        });
    }

    /// Forms a new star of its gas under the number it was given, or
    /// gives the number back if there is not enough. Out in the sky gas
    /// gathers anywhere. In a cluster it goes round as the stars do, and
    /// so does what forms of it.
    fn form(
        &self,
        actor: &mut ManagedActor<Started, Region>,
        grant: Grant,
    ) -> Option<(Arc<ActorHandle>, Gone)> {
        let Grant { star, life } = grant;
        let model = &mut actor.model;
        if model.gone || model.closing || model.gas.mass() < SEED {
            return model.free(star);
        }
        let rank = model.dice.roll();
        let matter = model.gas.take(model.laws.appetite(rank));
        let (at, speed) = if model.around.is_some() {
            let far = model.hub.radius * 1.5f64.mul_add(model.dice.roll(), 0.3);
            let (sin, cos) = (TAU * model.dice.roll()).sin_cos();
            let at = plus(model.hub.body.at, scaled((cos, sin), far));
            (at, model.hub.swirl(at, &model.within(Instant::now())))
        } else {
            let at = model.extent.anywhere(&mut model.dice);
            (at, model.currents.at(at))
        };
        let enrol = Enrol {
            star,
            life,
            kind: Kind::Star,
            bulk: Bulk {
                matter,
                heat: newborn(matter),
                at,
                speed,
                ghost: 0.0,
                swell: 0.0,
                ash: 0.0,
            },
        };
        self.enrol(actor, enrol)
    }

    /// Starts a star under this region's supervision. From now on the
    /// region starts another whenever this one stops. If it cannot, the
    /// matter stays as gas and the number goes back.
    fn enrol(
        &self,
        actor: &mut ManagedActor<Started, Region>,
        enrol: Enrol,
    ) -> Option<(Arc<ActorHandle>, Gone)> {
        let me = actor.handle().clone();
        let region = Arc::new(me.clone());
        let model = &mut actor.model;
        let (star, bulk) = (enrol.star, enrol.bulk);
        let place = Place {
            bound: model.around.is_some().then_some((model.id, model.taken)),
            seed: model.seed,
            extent: model.extent,
            first: enrol,
            sky: model.around.clone().unwrap_or_else(|| Arc::clone(&region)),
            region,
            watch: self.watch.clone(),
        };
        let open = !model.gone;
        // A star that comes back is another actor, and needs a name that no
        // actor here ever had. The end of the one it was before may still
        // be on its way, and would be taken for its own.
        let name = format!("star-{star}-{}", model.taken);
        let supervised = ActorConfig::for_supervised_child(name, me, Some(self.broker.clone()))
            .ok()
            .filter(|_| open)
            .map(|config| config.with_restart_limiter(PATIENCE))
            .and_then(|config| actor.supervise_deferred(config, place.blueprint()).ok());
        let model = &mut actor.model;
        if supervised.is_none() {
            model.gas += bulk.matter;
            self.watch.report(Sighting::Faded(star));
            return model.strike(star).or_else(|| model.free(star));
        }
        let member = Member {
            at: bulk.at,
            speed: bulk.speed,
            mass: bulk.matter.mass(),
            ..Member::default()
        };
        model.stars.insert(star, member);
        if model.around.is_some() {
            self.watch.report(Sighting::Enrolled {
                star,
                cluster: model.id,
                turn: model.taken,
            });
        }
        model.taken = model.taken.saturating_add(1);
        None
    }

    /// Hears from the clusters in it: one has started and can take in the
    /// stars that wait for it, one says what it adds up to, one has gas
    /// for a new star, and one has dissolved. A cluster hears what is
    /// around it.
    fn surround(&self, region: &mut ManagedActor<Idle, Region>) {
        let count = self.watch.clone();
        region.mutate_on::<Opened>(move |actor, ctx| {
            count.count();
            let Opened { cluster, handle } = ctx.message().clone();
            let model = &mut actor.model;
            let laws = model.laws;
            let waiting = model.clusters.get_mut(&cluster).map(|inner| {
                inner.handle = Some(handle.clone());
                std::mem::take(&mut inner.waiting)
            });
            let moving: Vec<(Arc<ActorHandle>, Move)> = waiting
                .into_iter()
                .flatten()
                .filter_map(|star| model.send(star, cluster))
                .collect();
            Reply::pending(async move {
                // A decree may have gone out while it was starting.
                tell(&handle, Decree(laws)).await;
                for (star, into) in moving {
                    tell(&star, into).await;
                }
            })
        });
        let count = self.watch.clone();
        region.mutate_on::<Roamed>(move |actor, ctx| {
            count.count();
            let roamed = *ctx.message();
            let model = &mut actor.model;
            let Some(inner) = model.clusters.get_mut(&roamed.cluster) else {
                return Reply::ready();
            };
            inner.hub = roamed.hub;
            inner.closing = roamed.closing;
            inner.heard = Some(Instant::now());
            Reply::ready()
        });
        let count = self.watch.clone();
        region.mutate_on::<Outside>(move |actor, ctx| {
            count.count();
            let model = &mut actor.model;
            model.atlas = Arc::clone(&ctx.message().0);
            model.site = model.atlas.site(model.id);
            Reply::ready()
        });
        let count = self.watch.clone();
        region.mutate_on::<Want>(move |actor, ctx| {
            count.count();
            let Want { cluster, stars } = *ctx.message();
            let model = &mut actor.model;
            let handle = model
                .clusters
                .get(&cluster)
                .and_then(|inner| inner.handle.clone());
            let Some(handle) = handle else {
                return Reply::ready();
            };
            let grants: Vec<Grant> = (0..stars).map_while(|_| model.number()).collect();
            for grant in &grants {
                model.homes.insert(grant.star, cluster);
            }
            Reply::pending(async move {
                for grant in grants {
                    tell(&handle, grant).await;
                }
            })
        });
        let count = self.watch.clone();
        region.mutate_on::<Dissolved>(move |actor, ctx| {
            count.count();
            let dissolved = *ctx.message();
            let model = &mut actor.model;
            model.gas += dissolved.matter;
            model.clusters.remove(&dissolved.cluster);
            model.atlas = Arc::new(model.draw(Instant::now()));
            // Whoever was still on its way there is gone with it.
            let gone: Vec<u32> = model
                .homes
                .iter()
                .filter(|(_, cluster)| **cluster == dissolved.cluster)
                .map(|(star, _)| *star)
                .collect();
            for star in gone {
                model.strike(star);
            }
            Reply::ready()
        });
    }

    /// Looks now and then at what its stars add up to and what its gas
    /// has gathered into.
    fn survey(&self, region: &mut ManagedActor<Idle, Region>) {
        let making = self.clone();
        region.mutate_on::<Survey>(move |actor, _| {
            making.watch.count();
            if actor.model.gone {
                return Reply::ready();
            }
            drop(actor.handle().send_after(Survey, TICK));
            actor.model.looks = actor.model.looks.saturating_add(1);
            let work = if let Some(around) = actor.model.around.clone() {
                making.add_up(actor, around)
            } else {
                making.condense(actor)
            };
            Reply::pending(work)
        });
    }

    /// Adds up what the stars of a cluster make of it, and tells the
    /// region around it. A cluster that has too few left, or whose middle
    /// is inside a heavier one, lets go of its stars, and stops when the
    /// last of them has left.
    fn add_up(&self, actor: &mut ManagedActor<Started, Region>, around: Arc<ActorHandle>) -> Work {
        let me = actor.handle().clone();
        let model = &mut actor.model;
        let living = model.chart.swarm.len();
        if living > 0 {
            model.hub = model.chart.count().after(model.hub);
            model.counted_at = Some(Instant::now());
            // The gas lies among the stars and pulls as they do.
            model.hub.body.mass += model.gas.mass();
        }
        model.giants = model.chart.giants();
        model.closing |= model.swallowed() || model.looks > SETTLED && model.stars.len() < FEW;
        self.watch.report(Sighting::Moved {
            cluster: model.id,
            at: model.hub.body.at,
            radius: model.hub.radius,
        });
        self.weigh(model);
        if model.closing && living == 0 {
            model.gone = true;
            self.watch.report(Sighting::Dissolved(model.id));
            let mut matter = std::mem::take(&mut model.gas);
            for member in model.stars.values_mut() {
                matter += member.remains.take().unwrap_or_default().matter;
            }
            let dissolved = Dissolved {
                cluster: model.id,
                matter,
            };
            return Box::pin(async move {
                tell(&around, dissolved).await;
                tell(&me, SystemSignal::Terminate).await;
            });
        }
        let roamed = Roamed {
            cluster: model.id,
            hub: model.hub,
            closing: model.closing,
        };
        let served = endow(model);
        // The more gas it has, the more stars form of it at a time.
        let spare = if model.closing {
            0.0
        } else {
            model.gas.mass() / NURSERY
        };
        let want = Want {
            cluster: model.id,
            stars: steps(spare - 0.5, 8).min(LITTER),
        };
        Box::pin(async move {
            endowed(served, &me).await;
            tell(&around, roamed).await;
            if want.stars > 0 {
                tell(&around, want).await;
            }
        })
    }

    /// Tells the onlooker what a cluster holds, if that has changed
    /// enough to see.
    fn weigh(&self, model: &mut Region) {
        let (members, stars, gas) = (model.stars.len(), model.held(), model.gas.mass());
        let moved = (stars - model.told.1).abs() + (gas - model.told.2).abs();
        if moved < 0.02 && members == model.told.0 {
            return;
        }
        model.told = (members, stars, gas);
        self.watch.report(Sighting::Weighed {
            cluster: model.id,
            members: u32::try_from(members).unwrap_or(u32::MAX),
            stars,
            cloud: gas,
            metals: model.gas.metal_share(),
        });
    }

    /// Makes stars of the gas between the stars, under the numbers of
    /// stars that became part of others. The more gas there is, the more
    /// of them at once. Then draws the clusters anew and tells each of all
    /// the others.
    fn condense(&self, actor: &mut ManagedActor<Started, Region>) -> Work {
        let me = actor.handle().clone();
        let model = &mut actor.model;
        let mass = model.gas.mass();
        if (mass - model.told.2).abs() > 0.05 {
            model.told.2 = mass;
            self.watch.report(Sighting::Medium(mass));
        }
        let served = endow(model);
        let litter = steps(mass / SEED / 40.0, 8).clamp(1, LITTER);
        for _ in 0..litter {
            if actor.model.gas.mass() < SEED {
                break;
            }
            let Some(grant) = actor.model.number() else {
                break;
            };
            self.form(actor, grant);
        }
        let model = &mut actor.model;
        model.atlas = Arc::new(model.draw(Instant::now()));
        let clusters = model.clusters.values();
        let clusters: Vec<Arc<ActorHandle>> =
            clusters.filter_map(|inner| inner.handle.clone()).collect();
        let atlas = Arc::clone(&model.atlas);
        Box::pin(async move {
            endowed(served, &me).await;
            for cluster in clusters {
                tell(&cluster, Outside(Arc::clone(&atlas))).await;
            }
        })
    }

    /// Answers the onlooker: passes heat on, says where a star is, takes
    /// new laws and opens its books.
    fn serve(&self, region: &mut ManagedActor<Idle, Region>) {
        let count = self.watch.clone();
        region.mutate_on::<Pour>(move |actor, ctx| {
            count.count();
            let Pour { stars, heat } = ctx.message();
            let (heat, model) = (*heat, &actor.model);
            let mut here = Vec::new();
            let mut within: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for star in stars {
                if let Some(member) = model.stars.get(star) {
                    here.extend(member.handle.clone());
                } else if let Some(cluster) = model.homes.get(star) {
                    within.entry(*cluster).or_default().push(*star);
                }
            }
            let within: Vec<(Arc<ActorHandle>, Pour)> = within
                .into_iter()
                .filter_map(|(cluster, stars)| {
                    let handle = model.clusters.get(&cluster)?.handle.clone()?;
                    Some((handle, Pour { stars, heat }))
                })
                .collect();
            Reply::pending(async move {
                for star in &here {
                    tell(star, Heat { heat }).await;
                }
                for (cluster, pour) in within {
                    tell(&cluster, pour).await;
                }
            })
        });
        let count = self.watch.clone();
        region.mutate_on::<Find>(move |actor, ctx| {
            count.count();
            let (star, model) = (ctx.message().0, &actor.model);
            let here = model.stars.get(&star).and_then(|star| star.handle.clone());
            let within = || {
                let cluster = model.clusters.get(model.homes.get(&star)?)?;
                cluster.handle.clone()
            };
            let found = here
                .map(Found::Star)
                .or_else(|| within().map(Found::Within))
                .unwrap_or(Found::Nobody);
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(found).await })
        });
        let count = self.watch.clone();
        region.mutate_on::<Decree>(move |actor, ctx| {
            count.count();
            let decree = *ctx.message();
            let model = &mut actor.model;
            model.laws = decree.0;
            // One that has yet to say that it started is told then.
            let stars = model.stars.values().map(|member| &member.handle);
            let clusters = model.clusters.values().map(|inner| &inner.handle);
            let inside: Vec<Arc<ActorHandle>> = stars.chain(clusters).flatten().cloned().collect();
            // Only the onlooker waits for an answer.
            let reply = model.around.is_none().then(|| ctx.reply_envelope());
            Reply::pending(async move {
                for other in &inside {
                    tell(other, decree).await;
                }
                if let Some(reply) = reply {
                    reply.send(Decreed).await;
                }
            })
        });
        let count = self.watch.clone();
        region.mutate_on::<Audit>(move |actor, ctx| {
            count.count();
            let model = &actor.model;
            let ledger = Ledger {
                gas: model.gas,
                stars: model.held(),
                members: u32::try_from(model.stars.len()).unwrap_or(u32::MAX),
                bound: u32::try_from(model.homes.len()).unwrap_or(u32::MAX),
                clusters: model
                    .clusters
                    .values()
                    .filter_map(|inner| inner.handle.clone())
                    .collect(),
            };
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(ledger).await })
        });
    }
}

/// The first stars with what makes each of them shine, and who waits for
/// that.
type Lit = Option<(Vec<(Arc<ActorHandle>, Welcome)>, OutboundEnvelope)>;

/// Lights the first stars, and says so.
async fn shone(lit: Lit) {
    if let Some((stars, reply)) = lit {
        for (star, welcome) in &stars {
            tell(star, *welcome).await;
        }
        reply.send(Lights).await;
    }
}

impl Region {
    /// Lets the first stars shine once every one of them has started and
    /// someone waits for that.
    fn lights(&mut self) -> Lit {
        let first = self.first.as_ref()?;
        let all = first.awaited.as_ref().map(|(all, _)| *all)?;
        if first.arrived < all {
            return None;
        }
        let (_, reply) = self.first.take()?.awaited?;
        let laws = self.laws;
        let lit = self.stars.values().filter_map(|member| {
            let welcome = Welcome {
                laws,
                at: member.at,
                speed: member.speed,
                remains: None,
            };
            Some((member.handle.clone()?, welcome))
        });
        Some((lit.collect(), reply))
    }

    /// A number for a new star, with how many stars had it before.
    fn number(&mut self) -> Option<Grant> {
        let star = self.spare.pop_first()?;
        let life = self.lives.entry(star).or_default();
        *life = life.saturating_add(1);
        Some(Grant { star, life: *life })
    }
}

/// Tells the region around a cluster of a number that is free.
async fn outward(gone: Option<(Arc<ActorHandle>, Gone)>) {
    if let Some((around, gone)) = gone {
        tell(&around, gone).await;
    }
}

/// Gives gas to the stars that wait for it, the first to ask first, as
/// long as there is enough for a star.
fn endow(model: &mut Region) -> Vec<(Arc<ActorHandle>, Matter)> {
    let mut served = Vec::new();
    while model.gas.mass() >= SEED && !model.hopeful.is_empty() {
        let Gather { star, mass, handle } = model.hopeful.remove(0);
        let matter = model.gas.take(mass);
        if let Some(member) = model.stars.get_mut(&star) {
            member.mass = matter.mass();
        }
        served.push((handle, matter));
    }
    served
}

/// Sends the gas on its way. What a star that stopped meanwhile does not
/// get falls back.
async fn endowed(served: Vec<(Arc<ActorHandle>, Matter)>, me: &ActorHandle) {
    let mut lost = Matter::default();
    for (star, matter) in served {
        carry(&star, Gathered(matter), matter, &mut lost).await;
    }
    recover(Some(me), lost).await;
}

/// Starts the sky, then every star it begins with, for as long as
/// someone is there to give it orders.
async fn begin(
    app: &mut ActorRuntime,
    dawn: &Dawn,
    laws: Laws,
    watch: &Watch,
    orders: &UnboundedReceiver<Order>,
) -> Result<ActorHandle, Trouble> {
    let making = Making {
        care: dawn.care,
        broker: app.broker(),
        watch: watch.clone(),
    };
    let config = regional(ActorConfig::new_with_name("sky")?);
    let mut sky = app.new_actor_with_config::<Region>(config);
    sky.model.first = Some(First::default());
    sky.model.extent = dawn.extent;
    sky.model.seed = dawn.seed;
    sky.model.laws = laws;
    sky.model.dice = Dice::new(u64::from(dawn.seed) ^ 0x5350_4143_4500_0000);
    let mut dice = Dice::new(u64::from(dawn.seed) ^ 0x4441_574e_0000_0000);
    let currents = Currents::new(dawn.extent, &mut dice);
    sky.model.currents = currents.clone();
    making.equip(&mut sky);
    sky.after_start(move |actor| {
        drop(actor.handle().send_after(Survey, TICK));
        async {}
    });
    let sky = sky.start().await;

    for (index, at) in dawn.stars.iter().enumerate() {
        if orders.is_closed() {
            return Ok(sky);
        }
        let star = u32::try_from(index)?;
        let matter = Matter::pristine(laws.appetite(dice.roll()));
        let enrol = Enrol {
            star,
            life: 0,
            kind: Kind::Star,
            bulk: Bulk {
                matter,
                heat: newborn(matter),
                at: *at,
                speed: currents.at(*at),
                ghost: 0.0,
                swell: 0.0,
                ash: 0.0,
            },
        };
        tell(&sky, enrol).await;
    }
    let stars = u32::try_from(dawn.stars.len())?;
    sky.ask_with_timeout(FirstLight(stars), Duration::from_secs(60))
        .await?;
    watch.report(Sighting::Ready(stars));
    Ok(sky)
}

/// Asks the sky and every cluster for their books and adds them up.
async fn audit(sky: &ActorHandle) -> Result<Books, Trouble> {
    let ledger = sky.ask(Audit).await?;
    let mut books = Books {
        medium: ledger.gas,
        free: ledger.members,
        loose: ledger.stars,
        bound: ledger.bound,
        clusters: u32::try_from(ledger.clusters.len())?,
        ..Books::default()
    };
    for cluster in &ledger.clusters {
        // One that dissolved since then has given its gas away.
        let Ok(ledger) = cluster.ask(Audit).await else {
            continue;
        };
        books.clouds += ledger.gas;
        books.counted += ledger.stars;
    }
    Ok(books)
}

/// Finds a star, wherever it is now, and asks it to describe itself.
async fn inspect(sky: &ActorHandle, star: u32) -> Result<Report, Trouble> {
    let found = match sky.ask(Find(star)).await? {
        // The cluster may have dissolved just now.
        Found::Within(cluster) => cluster.ask(Find(star)).await.unwrap_or(Found::Nobody),
        found => found,
    };
    let Found::Star(handle) = found else {
        return Ok(Report::Nobody(star));
    };
    // A star that stopped a moment ago cannot answer.
    let portrait = handle
        .ask_with_timeout(Describe, Duration::from_millis(300))
        .await;
    Ok(portrait.map_or(Report::Nobody(star), Report::Portrait))
}

/// Runs a sky until the sender of `orders` is dropped, then shuts every
/// actor down.
///
/// # Errors
///
/// Fails when an actor cannot be started or stops answering.
pub async fn tend(
    dawn: Dawn,
    laws: Laws,
    watch: Watch,
    mut orders: UnboundedReceiver<Order>,
    reports: UnboundedSender<Report>,
) -> Result<(), Trouble> {
    let mut app = ActonApp::launch_async().await;
    let sky = begin(&mut app, &dawn, laws, &watch, &orders).await?;
    while let Some(order) = orders.recv().await {
        match order {
            Order::Heat(stars, heat) => tell(&sky, Pour { stars, heat }).await,
            Order::Decree(laws) => {
                // Every region passes them on before it does anything else,
                // so the next order finds them in force everywhere.
                sky.ask(Decree(laws)).await?;
            }
            Order::Inspect(star) => {
                reports.send(inspect(&sky, star).await?).ok();
            }
            Order::Audit => {
                reports.send(Report::Books(audit(&sky).await?)).ok();
            }
        }
    }
    app.shutdown_all().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        begin, fly, tell, unbounded_channel, ActorHandle, Atlas, Body, Bulk, Care, Chart, Dawn,
        Duration, Enrol, Extent, Find, Found, Gathering, Gone, Instant, Kind, Laws, Left, Light,
        Matter, Point, Punctuality, Region, Sighting, Site, Star, Watch, Where, LATE, NEARBY,
    };
    use acton_reactive::prelude::{ActonApp, ActorHandleInterface};
    use acton_test::prelude::*;
    use std::sync::Arc;

    /// A sky one unit high.
    const fn wide(wide: f64) -> Extent {
        Extent { wide, tall: 1.0 }
    }

    /// The actor that is this star now, for the region that supervises it.
    async fn who(region: &ActorHandle, star: u32) -> Option<Arc<ActorHandle>> {
        match region.ask(Find(star)).await {
            Ok(Found::Star(handle)) => Some(handle),
            _ => None,
        }
    }

    #[test]
    fn only_a_beat_that_comes_long_after_it_was_due_is_late() {
        let (watch, _seen) = Watch::new();
        for behind in [Duration::ZERO, LATE, 3 * LATE, 2 * LATE] {
            watch.beaten(behind);
        }
        let punctual = |latest| Punctuality {
            beats: 4,
            late: 2,
            latest,
        };
        assert_eq!(watch.punctuality(), punctual(300));
        // Whoever asks again hears of what came since.
        assert_eq!(watch.punctuality(), punctual(0));
    }

    #[acton_test]
    async fn a_star_that_comes_back_is_not_taken_for_the_one_it_was() {
        let mut app = ActonApp::launch_async().await;
        let (watch, mut seen) = Watch::new();
        let (_orders, desk) = unbounded_channel();
        let dawn = Dawn {
            extent: Extent::default(),
            stars: vec![(0.2, 0.2), (0.8, 0.8)],
            care: Care::OneForOne,
            seed: 7,
        };
        let sky = begin(&mut app, &dawn, Laws::default(), &watch, &desk)
            .await
            .expect("the sky starts");
        let formed = Sighting::Formed { star: 0, life: 0 };
        while seen.recv().await.expect("it forms") != formed {}
        let before = who(&sky, 0).await.expect("it is there");
        // It moves away and is back before its first actor has ended.
        let left = Left {
            star: 0,
            actor: before.id(),
            cluster: Some(9),
        };
        tell(&sky, left.clone()).await;
        assert!(who(&sky, 0).await.is_none());
        let back = Enrol {
            star: 0,
            life: 0,
            kind: Kind::Star,
            bulk: Bulk {
                matter: Matter::pristine(0.5),
                at: (0.4, 0.4),
                ..Bulk::default()
            },
        };
        tell(&sky, back).await;
        while seen.recv().await.expect("it forms again") != formed {}
        let after = who(&sky, 0).await.expect("it is back");
        assert_ne!(after.id(), before.id());
        // What is still on its way about the first does not touch it.
        tell(&sky, left).await;
        let gone = Gone {
            star: 0,
            cluster: Some(9),
        };
        tell(&sky, gone).await;
        let still = who(&sky, 0).await.expect("it stays");
        assert_eq!(still.id(), after.id());
        app.shutdown_all().await.expect("the sky ends");
    }

    #[acton_test]
    async fn a_heavy_cluster_drifts_to_the_middle_of_the_sky_and_not_to_its_edge() {
        let mut app = ActonApp::launch_async().await;
        let sky = app.new_actor::<Region>().start().await;
        let extent = wide(1.6);
        let hub = |at: Point, mass: f64| Gathering {
            body: Body { at, mass },
            radius: 0.05,
            ..Gathering::default()
        };
        // A star in the very middle of a cluster is pulled by nothing in it.
        let at = (1.3, 0.8);
        let here = Where {
            star: 1,
            body: Body { at, mass: 0.4 },
            speed: (0.0, 0.0),
            bend: (0.0, 0.0),
            kind: Kind::Star,
            mass: 0.4,
            next: 1.0,
        };
        let pulled = |own: f64, other: Option<Gathering>| {
            let site = |cluster: u32, hub: Gathering| Site {
                cluster,
                hub,
                closing: false,
            };
            let others = other.map(|hub| site(2, hub));
            let sites = others.into_iter().chain([site(1, hub(at, own))]);
            let atlas = Atlas::draw(sites, Instant::now());
            let region = Region {
                id: 1,
                around: Some(Arc::new(sky.clone())),
                hub: hub(at, own),
                site: atlas.site(1),
                atlas: Arc::new(atlas),
                extent,
                ..Region::default()
            };
            let (pulls, _) = region.pulls(&here, &[], Instant::now());
            // Where it goes in a while, if it starts at rest.
            let gone = fly(at, (0.0, 0.0), &pulls, 1.0, extent).at;
            (gone.0 - at.0, gone.1 - at.1)
        };
        let (light, heavy) = (pulled(50.0, None), pulled(5000.0, None));
        assert!(light.0 < 0.0 && light.1 < 0.0, "{light:?}");
        assert!(heavy.0 < 0.0 && heavy.1 < 0.0, "{heavy:?}");
        // Another one draws it closer.
        let other = pulled(5000.0, Some(hub((0.9, 0.6), 1000.0)));
        assert!(other.0 < heavy.0, "{other:?} {heavy:?}");
        app.shutdown_all().await.expect("the runtime stops");
    }

    #[test]
    fn a_heavy_star_that_moved_leaves_no_weight_behind() {
        let here = |star: u32, x: f64, mass: f64| Where {
            star,
            body: Body { at: (x, 0.5), mass },
            speed: (0.0, 0.0),
            bend: (0.0, 0.0),
            kind: Kind::Star,
            mass,
            next: 0.9,
        };
        let now = Instant::now();
        let mut chart = Chart::default();
        for told in [here(1, 0.4, 300.0), here(2, 0.5, 1.0), here(3, 0.6, 1.0)] {
            chart.hear(&told, now);
        }
        let hub = chart.count().body;
        // The heavy one goes on, and another star comes in.
        chart.hear(&here(1, 0.45, 300.0), now);
        chart.hear(&here(4, 0.7, 50.0), now);
        let rest = chart.rest(hub, &[1, 4]);
        assert!((rest.at.0 - 0.55).abs() < 1e-6 && (rest.at.1 - 0.5).abs() < 1e-6);
        assert!((rest.mass - 2.0).abs() < 1e-6);
        // Once the region has counted again it knows of both.
        let hub = chart.count().body;
        assert!((chart.rest(hub, &[1, 2, 3]).mass - 50.0).abs() < 1e-6);
    }

    #[test]
    fn a_star_without_hydrogen_swells_up_before_it_ends() {
        let burnt_out = |mass: f64| Star {
            matter: Matter {
                hydrogen: 0.45 * mass,
                helium: 0.55 * mass,
                metals: 0.0,
            },
            ash: 0.3 * mass,
            heat: 0.8,
            ..Star::default()
        };
        let now = Instant::now();
        // What it is after each beat, until it collapses or goes dark.
        let life = |star: &mut Star| -> (Vec<Kind>, bool) {
            let mut was = Vec::new();
            for _ in 0..20 {
                let (collapses, _) = star.age(1.0, now);
                was.push(star.kind);
                if collapses || !star.kind.burns() {
                    return (was, collapses);
                }
            }
            (was, false)
        };
        let mut heavy = burnt_out(2.0);
        let (was, collapses) = life(&mut heavy);
        assert!(collapses && was == [Kind::Giant; 7], "{was:?}");
        assert!((heavy.swell - 1.0).abs() < 1e-9);
        // It gives off no less light, but its surface has cooled.
        assert!(heavy.heat > 0.8 && heavy.light.temperature < 3500.0);
        assert!(heavy.light.luminosity > 100.0 && heavy.light.radius > 50.0);
        let mut light = burnt_out(0.6);
        let (was, collapses) = life(&mut light);
        assert!(!collapses && was.len() == 7, "{was:?}");
        assert_eq!((light.kind, was[5]), (Kind::Dwarf, Kind::Giant));
        assert!(light.light.temperature > 10_000.0 && light.light.radius < 0.02);
        // The hydrogen around its core is gone.
        assert!(light.matter.hydrogen <= 0.0 && (light.matter.mass() - 0.24).abs() < 1e-9);
        // One that takes in a star full of hydrogen burns on, and shrinks.
        let mut fed = burnt_out(1.2);
        for _ in 0..4 {
            fed.age(1.0, now);
        }
        assert!(fed.kind == Kind::Giant && fed.swell > 0.4);
        fed += Bulk {
            matter: Matter::pristine(0.8),
            ..Bulk::default()
        };
        assert!(!fed.age(1.0, now).0);
        assert_eq!((fed.kind, fed.swell), (Kind::Star, 0.0));
    }

    #[test]
    fn a_white_dwarf_becomes_the_core_of_the_star_it_meets() {
        let dwarf = || Star {
            kind: Kind::Dwarf,
            matter: Matter {
                helium: 0.6,
                ..Matter::default()
            },
            ..Star::default()
        };
        let star = Bulk {
            matter: Matter::pristine(1.0),
            ..Bulk::default()
        };
        // It weighs more than a dwarf can, but most of that is not its core.
        let mut one = dwarf();
        one += star;
        assert!(one.kind == Kind::Giant && (one.core() - 0.6).abs() < 1e-9);
        assert!(!one.age(1.0, Instant::now()).0);
        // It is the same the other way round.
        let mut other = Star {
            matter: star.matter,
            ..Star::default()
        };
        other += dwarf().bulk();
        assert!(other.kind == Kind::Star && (other.core() - 0.6).abs() < 1e-9);
        // Two dwarfs that meet have no hydrogen to burn, and are too heavy.
        let mut both = dwarf();
        both += dwarf().bulk();
        assert!(both.kind == Kind::Dwarf && !both.age(1.0, Instant::now()).0);
        both += dwarf().bulk();
        assert!(both.age(1.0, Instant::now()).0);
    }

    #[test]
    fn stars_that_run_into_each_other_between_two_reports_become_one() {
        let here = |star: u32, x: f64, y: f64, speed: f64, mass: f64| Where {
            star,
            body: Body { at: (x, y), mass },
            speed: (speed, 0.0),
            bend: (0.0, 0.0),
            kind: Kind::Star,
            mass,
            next: 0.5,
        };
        let now = Instant::now();
        let mut chart = Chart::default();
        // Two grains apart and a good deal too fast to hold each other,
        // the lighter one comes straight for the other.
        let (still, coming) = (here(1, 0.5, 0.5, 0.0, 1.0), here(2, 0.488, 0.5, 0.05, 0.4));
        chart.hear(&still, now);
        chart.hear(&coming, now);
        let meets = |chart: &Chart, one: &Where| chart.met(one, &chart.near(one, NEARBY, now), now);
        let meeting = meets(&chart, &coming).unwrap();
        assert_eq!((meeting.goes, meeting.stays), (2, 1));
        assert!((meeting.when - 0.24).abs() < 1e-6, "in {} s", meeting.when);
        // Whichever of them is asked.
        assert_eq!(meets(&chart, &still), Some(meeting));
        // Until then neither is there for a third.
        chart.promise(meeting, now);
        let third = here(3, 0.512, 0.5, -0.05, 0.4);
        chart.hear(&third, now);
        assert_eq!(meets(&chart, &third), None);
        // As fast, but past it by a whole grain: they go their ways.
        let mut chart = Chart::default();
        chart.hear(&still, now);
        let past = here(2, 0.488, 0.506, 0.05, 0.4);
        chart.hear(&past, now);
        assert_eq!(meets(&chart, &past), None);
    }

    #[test]
    fn a_packed_sighting_keeps_its_kind_apart_from_what_it_is_about() {
        let burst = |star| Sighting::Burst {
            star,
            matter: Matter {
                hydrogen: 0.4,
                helium: 0.2,
                metals: 0.4,
            },
            kind: Kind::Dwarf,
            supernova: true,
        };
        // Two fifths hydrogen and one fifth helium, of one sun in all.
        assert_eq!(
            burst(4262).packed(Extent::default()),
            [0x3000_10a6, 0x011a_3366, 1, 0, 0]
        );
        assert_eq!(
            Sighting::Faded(1).packed(Extent::default()),
            [0x4000_0001, 0, 0, 0, 0]
        );
        assert_eq!(
            Sighting::Formed { star: 7, life: 3 }.packed(Extent::default()),
            [0x7000_0007, 3, 0, 0, 0]
        );
        let enrolled = Sighting::Enrolled {
            star: 7,
            cluster: 2,
            turn: 9,
        };
        assert_eq!(
            enrolled.packed(Extent::default()),
            [0x6000_0007, 2, 9, 0, 0]
        );
        let thrown = Sighting::Thrown {
            star: 7,
            cluster: 2,
        };
        assert_eq!(thrown.packed(Extent::default()), [0xb000_0007, 2, 0, 0, 0]);
        let merged = Sighting::Merged { star: 7, into: 4 };
        assert_eq!(merged.packed(Extent::default()), [0xe000_0007, 4, 0, 0, 0]);
        assert_eq!(
            Sighting::Ready(4263).packed(Extent::default()),
            [0xa000_10a7, 0, 0, 0, 0]
        );
        // A number too large for its field cannot change the kind.
        assert_eq!(burst(u32::MAX).packed(Extent::default())[0] >> 28, 3);
    }

    #[test]
    fn a_packed_star_tells_its_place_its_speed_and_its_looks() {
        let seen = Sighting::Seen {
            star: 9,
            at: (1.6, 0.0),
            speed: (-0.25, 0.25),
            bend: (1.0, -1.0),
            light: Light {
                radius: 1.0,
                luminosity: 1e7,
                temperature: 1e3 * 50f64.powf(0.4),
            },
            mass: 25.0,
            kind: Kind::Dwarf,
            swell: 0.0,
        };
        // The right edge of a sky 1.6 wide, going down and left as fast as
        // the field holds, and pulled up and right as hard. The root of 25 is half that of the most.
        assert_eq!(
            seen.packed(wide(1.6)),
            [
                0x1000_0009,
                0x0000_ffff,
                0xffff_0000,
                0x0180_66ff,
                0x0000_ffff
            ]
        );
        // A singularity tells its mass to a sixteenth of a sun.
        let hole = Sighting::Seen {
            star: 9,
            at: (0.0, 0.0),
            speed: (0.0, 0.0),
            bend: (0.0, 0.0),
            light: Light::default(),
            mass: 412.5,
            kind: Kind::Hole,
            swell: 0.0,
        };
        assert_eq!(hole.packed(wide(1.6))[3], 0x03ff_19c8);
        // A red giant tells how far it has swollen, above what it is.
        let giant = Sighting::Seen {
            star: 9,
            at: (0.0, 0.0),
            speed: (0.0, 0.0),
            bend: (0.0, 0.0),
            light: Light {
                radius: 1.0,
                luminosity: 1e7,
                temperature: 1e3 * 50f64.powf(0.4),
            },
            mass: 25.0,
            kind: Kind::Giant,
            swell: 1.0,
        };
        assert_eq!(giant.packed(wide(1.6))[3], 0xfc80_66ff);
        let founded = Sighting::Founded {
            cluster: 3,
            at: (0.8, 1.0),
        };
        assert_eq!(
            founded.packed(wide(1.6)),
            [0x5000_0003, 0xffff_8000, 0, 0, 0]
        );
    }

    #[test]
    fn packed_counts_keep_fractions_of_a_sun() {
        let weighed = Sighting::Weighed {
            cluster: 5,
            members: 40,
            stars: 2.5,
            cloud: 1.0,
            metals: 1.0,
        };
        assert_eq!(
            weighed.packed(Extent::default()),
            [0x8000_0005, 0x0040_00a0, 0x00ff_0028, 0, 0]
        );
        assert_eq!(
            Sighting::Medium(1.5).packed(Extent::default()),
            [0x9000_0000, 0x180, 0, 0, 0]
        );
    }

    #[test]
    fn a_packed_cluster_tells_its_middle_and_its_size() {
        let moved = Sighting::Moved {
            cluster: 9,
            at: (1.0, 1.0),
            radius: 0.5,
        };
        assert_eq!(
            moved.packed(wide(2.0)),
            [0xc000_0009, 0xffff_8000, 0x8000, 0, 0]
        );
        assert_eq!(
            Sighting::Dissolved(9).packed(wide(2.0)),
            [0xd000_0009, 0, 0, 0, 0]
        );
    }
}

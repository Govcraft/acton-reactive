//! The actors behind the sky.
//!
//! Every star is a [`Star`] actor. It starts out free: nobody supervises
//! it, and when it goes supernova it is gone. One [`Space`] actor knows
//! where the free stars are, tells each what pulls on it, and founds a
//! [`Cluster`] where enough of them have gathered. A cluster supervises
//! the stars that join it, holds the gas they form from and counts their
//! mass. It is that count that pulls more stars in.
//!
//! A star that joins brings its drift with it: the cluster moves on with
//! the momentum of all its stars, and one that came in off-centre makes
//! it turn. Clusters pull on each other as well. Where two run into each
//! other, space has the lighter one give up its outer stars, a few at a
//! time, to be taken in by the heavier. A cluster that has given up its
//! last star stops for good.
//!
//! A supernova pushes away what is near. Inside a cluster it throws the
//! much lighter neighbours out: such a star asks its cluster to release
//! it from supervision and drifts on as a free star, the same actor as
//! before.
//!
//! Matter only ever moves. A star hands it to another in a message, and
//! whatever a message could not deliver, or a star still held when it
//! stopped, falls back to the cluster's cloud or to the gas between the
//! stars.

use crate::dice::Dice;
use crate::matter::Matter;
use crate::space::{
    coast, collided, elders, fall, force, haul, inertia, middle, pull, reach_of, shove, slot, span,
    stride, strongest, swept, turned, Body, Care, Motion, Point, Swarm, Well, BLAST, CATCH,
    CLEARANCE, GRAIN, HUDDLE, NEARBY, QUORUM,
};
use crate::stellar::{
    ending, lean, level, overloaded, steps, sweep, temperature, thirst, thrown, tug, Ending, Laws,
    EJECTED, FORGED, RAIN, SEED,
};
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use acton_reactive::runtime::time::Instant;
use core::f64::consts::TAU;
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

/// Something an onlooker can see happen in the sky.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sighting {
    /// A free star: where it is, where it drifts and how it looks.
    Seen {
        /// The star.
        star: u32,
        /// Where it is.
        at: Point,
        /// How fast it drifts, and which way.
        speed: Point,
        /// Its heat, as a share of the limit.
        heat: f64,
        /// Its surface temperature, which gives it its colour.
        warmth: f64,
        /// Its mass.
        mass: f64,
    },
    /// How a star of a cluster looks now.
    Shone {
        /// The star.
        star: u32,
        /// Its heat, as a share of the limit.
        heat: f64,
        /// Its surface temperature.
        warmth: f64,
        /// Its mass.
        mass: f64,
        /// How far its heavier neighbours draw it out of its place, and
        /// which way: at most one.
        lean: Point,
    },
    /// This star went supernova.
    Burst(u32),
    /// This star stopped, with or without a supernova. A free star that
    /// stops to join a cluster does not fade.
    Faded(u32),
    /// Enough free stars gathered here to found a cluster.
    Founded {
        /// The cluster.
        cluster: u32,
        /// Its middle.
        at: Point,
    },
    /// A free star came under the supervision of a cluster.
    Enrolled {
        /// The star.
        star: u32,
        /// The cluster.
        cluster: u32,
        /// Its place in the cluster. Places are numbered from the middle
        /// outwards.
        order: u32,
        /// How many stars the cluster took in before it. A cluster
        /// restarts its stars in this order.
        turn: u32,
    },
    /// A supernova threw this star out of its cluster. It is free again.
    Thrown {
        /// The star.
        star: u32,
        /// The cluster that supervised it.
        cluster: u32,
    },
    /// A star of a cluster burns: one that has just joined, or one the
    /// cluster formed in place of another. `life` counts the stars that
    /// had this number before it.
    Formed {
        /// The star.
        star: u32,
        /// How many stars had this number before it.
        life: u32,
    },
    /// What a cluster counts: its stars and their mass, and the mass of
    /// its cloud with the share of heavy elements in it.
    Weighed {
        /// The cluster.
        cluster: u32,
        /// How many stars have joined it.
        members: u32,
        /// The mass of its stars, as they last reported it.
        stars: f64,
        /// The mass of its cloud.
        cloud: f64,
        /// The share of the cloud that is heavier than helium.
        metals: f64,
    },
    /// The mass of the gas between the stars, which no cluster holds.
    Medium(f64),
    /// Every star the sky began with has started. Carries their number.
    Ready(u32),
    /// A cluster says where it is, how it drifts and how it turns.
    Moved {
        /// Its number.
        cluster: u32,
        /// Where its middle is.
        at: Point,
        /// How fast it drifts, in sky heights a second.
        speed: Point,
        /// How far it has turned, in radians.
        angle: f64,
        /// How fast it turns, in radians a second.
        spin: f64,
    },
    /// A cluster ran into a heavier one, let its stars go and stopped.
    Dissolved(u32),
}

impl Sighting {
    /// Four words for a page that draws a sky `wide` wide. The kind is in
    /// the top four bits of the first, above what it is about.
    pub fn packed(self, wide: f64) -> [u32; 4] {
        const WHO: u32 = 0x00ff_ffff;
        let look = |heat: f64, warmth: f64, mass: f64| {
            level(heat) | level(warmth) << 8 | level(mass / 2.0) << 16
        };
        let place = |at: Point| {
            steps(at.0 / wide.max(1e-9) * 65535.0, 16) | steps(at.1 * 65535.0, 16) << 16
        };
        // From minus `most` to `most` in 65536 steps.
        let signed = |part: f64, most: f64| steps(f64::midpoint(part / most, 1.0) * 65535.0, 16);
        match self {
            Self::Seen {
                star,
                at,
                speed,
                heat,
                warmth,
                mass,
            } => [
                1 << 28 | star & WHO,
                place(at),
                signed(speed.0, 0.25) | signed(speed.1, 0.25) << 16,
                look(heat, warmth, mass),
            ],
            Self::Shone {
                star,
                heat,
                warmth,
                mass,
                lean,
            } => [
                2 << 28 | star & WHO,
                0,
                signed(lean.0, 1.0) | signed(lean.1, 1.0) << 16,
                look(heat, warmth, mass),
            ],
            Self::Burst(star) => [3 << 28 | star & WHO, 0, 0, 0],
            Self::Faded(star) => [4 << 28 | star & WHO, 0, 0, 0],
            Self::Founded { cluster, at } => [5 << 28 | cluster & WHO, place(at), 0, 0],
            Self::Enrolled {
                star,
                cluster,
                order,
                turn,
            } => [6 << 28 | star & WHO, cluster, order, turn],
            Self::Thrown { star, cluster } => [11 << 28 | star & WHO, cluster, 0, 0],
            Self::Formed { star, life } => [7 << 28 | star & WHO, life, 0, 0],
            Self::Weighed {
                cluster,
                members,
                stars,
                cloud,
                metals,
            } => [
                8 << 28 | cluster & WHO,
                steps(stars * 256.0, 16) | steps(cloud * 256.0, 16) << 16,
                members.min(0xffff) | level(metals) << 16,
                0,
            ],
            Self::Medium(mass) => [9 << 28, steps(mass * 256.0, 32), 0, 0],
            Self::Ready(count) => [10 << 28 | count & WHO, 0, 0, 0],
            Self::Moved {
                cluster,
                at,
                speed,
                angle,
                spin,
            } => [
                12 << 28 | cluster & WHO,
                place(at),
                signed(speed.0, 0.25) | signed(speed.1, 0.25) << 16,
                steps(angle.rem_euclid(TAU) / TAU * 65535.0, 16) | signed(spin, 2.0) << 16,
            ],
            Self::Dissolved(cluster) => [13 << 28 | cluster & WHO, 0, 0, 0],
        }
    }
}

/// What the actors report to whoever is looking.
#[derive(Clone, Debug)]
pub struct Watch {
    sightings: UnboundedSender<Sighting>,
    handled: Arc<AtomicU32>,
}

impl Watch {
    /// A watch and the stream of sightings it feeds.
    pub fn new() -> (Self, UnboundedReceiver<Sighting>) {
        let (sightings, seen) = unbounded_channel();
        let handled = Arc::new(AtomicU32::new(0));
        (Self { sightings, handled }, seen)
    }

    /// The number of messages the actors have handled, wrapping at
    /// `u32::MAX`.
    pub fn handled(&self) -> u32 {
        self.handled.load(Ordering::Relaxed)
    }

    fn report(&self, sighting: Sighting) {
        // An onlooker that has left is no reason to stop shining.
        self.sightings.send(sighting).ok();
    }

    fn count(&self) {
        self.handled.fetch_add(1, Ordering::Relaxed);
    }
}

/// How a sky begins.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dawn {
    /// How wide the sky is. It is one unit high.
    pub wide: f64,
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
    /// Ask space and every cluster for their books and add them up.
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
    /// What it is made of.
    pub matter: Matter,
    /// Its heat now, as a share of the limit.
    pub heat: f64,
    /// Its surface temperature.
    pub warmth: f64,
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

/// Where all the matter is that no star holds, and what space and the
/// clusters count.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Books {
    /// The gas between the stars.
    pub medium: Matter,
    /// The gas in the clouds of the clusters.
    pub clouds: Matter,
    /// The mass of the stars in clusters, as they last reported it.
    pub counted: f64,
    /// The number of free stars.
    pub free: u32,
    /// The number of stars that have joined a cluster.
    pub bound: u32,
    /// The number of clusters.
    pub clusters: u32,
}

/// What a star of a cluster knows of a neighbour.
#[derive(Clone, Debug, Default)]
struct Peer {
    // Nobody is there until the cluster says so.
    handle: Option<ActorHandle>,
    // Its mass, as its last light told.
    mass: f64,
    // The way to it, in grains.
    reach: Point,
}

/// How far along its life a star is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    /// It has started but has no matter yet.
    #[default]
    Forming,
    /// It has its matter and burns.
    Burning,
    /// It has reached the limit, or collapses, and its supernova is on
    /// its way.
    Teetering,
    /// It never had hydrogen enough to burn out. It only glows with the
    /// heat it is given.
    Ember,
    /// It has exploded or gone out and is about to stop.
    Ended,
    /// It stops only to start again under a cluster.
    Leaving,
}

impl Stage {
    /// Whether the star still takes in heat and gives off light.
    const fn burns(self) -> bool {
        matches!(self, Self::Burning | Self::Teetering | Self::Ember)
    }
}

#[acton_actor]
struct Star {
    id: u32,
    life: u32,
    laws: Laws,
    // It has heard new laws from the broker, which are newer than any a
    // welcome can bring.
    decreed: bool,
    dice: Dice,
    // Its lifelong pace, from -1 for the quickest to 1 for the slowest.
    pace: f64,
    matter: Matter,
    heat: f64,
    heated_at: Option<Instant>,
    // A free star drifts: where it is, how fast, what pulls on it.
    at: Point,
    speed: Point,
    pulled: Point,
    wells: Vec<Well>,
    moved_at: Option<Instant>,
    wide: f64,
    // Space has told it where it is. A star thrown out of a cluster
    // does not know until then.
    afloat: bool,
    space: Option<ActorHandle>,
    // A star of a cluster stays in its place among its neighbours.
    cluster: Option<ActorHandle>,
    bound: Option<(u32, u32)>,
    peers: BTreeMap<u32, Peer>,
    // It came to its cluster as a free star and brought its matter.
    joined: bool,
    stage: Stage,
    // The mass its cluster last heard of.
    told: f64,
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
    }

    fn warmth(&self) -> f64 {
        temperature(self.heat, self.matter.metal_share())
    }

    fn looks(&self) -> Sighting {
        if self.cluster.is_some() {
            let there = self.peers.values().filter(|peer| peer.handle.is_some());
            Sighting::Shone {
                star: self.id,
                heat: self.heat,
                warmth: self.warmth(),
                mass: self.matter.mass(),
                lean: lean(there.map(|peer| (peer.mass, peer.reach))),
            }
        } else {
            Sighting::Seen {
                star: self.id,
                at: self.at,
                speed: self.speed,
                heat: self.heat,
                warmth: self.warmth(),
                mass: self.matter.mass(),
            }
        }
    }

    /// The neighbours that are there, with how hard each pulls and the
    /// way to it.
    fn pulls(&self) -> Vec<(ActorHandle, f64, Point)> {
        self.peers
            .values()
            .filter_map(|peer| {
                let pull = tug(peer.mass, peer.reach);
                Some((peer.handle.clone()?, pull, peer.reach))
            })
            .collect()
    }

    /// Whether it is between a cluster that threw it out and the open
    /// sky, not yet knowing where it is.
    const fn adrift(&self) -> bool {
        self.cluster.is_none() && !self.afloat
    }

    /// Starts to burn and says so.
    fn light(&mut self, watch: &Watch) {
        self.stage = Stage::Burning;
        self.told = self.matter.mass();
        self.heated_at = Some(Instant::now());
        watch.report(Sighting::Formed {
            star: self.id,
            life: self.life,
        });
        watch.report(self.looks());
    }
}

/// A star's own timer: time to burn, shine and drift.
#[acton_message]
struct Beat;

/// A free star tells space where it is and how fast it drifts.
#[acton_message]
#[derive(Copy)]
struct Where {
    star: u32,
    body: Body,
    speed: Point,
}

/// Space tells a free star what pulls on it: the clusters it falls
/// towards, and everything else together as one steady pull.
#[acton_message]
struct Pull {
    steady: Point,
    wells: Vec<Well>,
}

/// Space tells a free star which cluster takes it in.
#[acton_message]
struct Join {
    cluster: ActorHandle,
}

/// A free star hands itself over to a cluster.
#[acton_message]
struct Enrol {
    star: u32,
    life: u32,
    matter: Matter,
    heat: f64,
    // Where it was and how it drifted, which the cluster takes on.
    at: Point,
    speed: Point,
}

/// The light of a neighbour, which also tells its mass.
#[acton_message]
struct Shine {
    from: u32,
    heat: f64,
    mass: f64,
}

/// Matter that falls onto a star: a neighbour's wind, or gas from the
/// cluster's cloud.
#[acton_message]
struct Wind {
    matter: Matter,
}

/// A supernova nearby: its heat, a share of its matter, and a push
/// away from it. `mass` is what the star that exploded weighed.
#[acton_message]
struct Shock {
    from: u32,
    heat: f64,
    matter: Matter,
    kick: Point,
    mass: f64,
}

/// A star of a cluster went supernova. Space passes the push on to the
/// free stars that are near.
#[acton_message]
#[derive(Copy)]
struct Blast {
    star: u32,
    cluster: u32,
    order: u32,
    heat: f64,
}

/// A star was thrown out of its cluster and is no longer supervised.
#[acton_message]
struct Left {
    star: u32,
    handle: ActorHandle,
    kick: Point,
}

/// A cluster tells a star that the neighbour in this place has left.
#[acton_message]
#[derive(Copy)]
struct Vacated {
    star: u32,
}

/// A cluster tells space that one of its stars is free again, where it
/// is and how fast it goes.
#[acton_message]
struct Freed {
    star: u32,
    cluster: u32,
    handle: ActorHandle,
    at: Point,
    speed: Point,
}

/// A cluster tells a star to leave: a heavier cluster is taking it.
#[acton_message]
#[derive(Copy)]
struct Cast;

/// A cluster's own timer: time to move on.
#[acton_message]
struct Drift;

/// A cluster tells space where it is, how it drifts and how far it has
/// turned.
#[acton_message]
#[derive(Copy)]
struct Roamed {
    cluster: u32,
    at: Point,
    speed: Point,
    angle: f64,
    // It is giving up its last stars and takes nobody in.
    closing: bool,
}

/// Space tells a cluster what the other clusters pull it with.
#[acton_message]
#[derive(Copy)]
struct Tow(Point);

/// Space tells a cluster that it ran into a heavier one and is to give
/// up some of its stars.
#[acton_message]
struct Yield;

/// A cluster has let its stars go and stops. Space takes its gas.
#[acton_message]
struct Dissolved {
    cluster: u32,
    cloud: Matter,
}

/// Space tells a star that was thrown out where it is and how fast it
/// was thrown.
#[acton_message]
#[derive(Copy)]
struct Adrift {
    at: Point,
    speed: Point,
    wide: f64,
}

/// A free star stopped. Space takes what it still held.
#[acton_message]
struct Lost {
    star: u32,
    id: Ern,
    matter: Matter,
}

/// Heat from the onlooker.
#[acton_message]
struct Heat {
    heat: f64,
}

/// A star's own fuse ran out.
#[acton_message]
struct Blow;

/// The supernova of a free star, which has no neighbours of its own.
/// Space passes it on to whoever is near.
#[acton_message]
struct Burst {
    star: u32,
    at: Point,
    heat: f64,
    matter: Matter,
}

#[acton_message]
struct Describe;

impl Request for Describe {
    type Response = Portrait;
}

/// A star started and tells whoever keeps track of it its handle.
#[acton_message]
struct Arrived {
    star: u32,
    handle: ActorHandle,
}

/// A cluster's first words to a star that started under it.
#[acton_message]
struct Welcome {
    laws: Laws,
    neighbours: Vec<(u32, ActorHandle, Point)>,
}

/// A star started next to this one, or started again.
#[acton_message]
struct Neighbour {
    star: u32,
    handle: ActorHandle,
    reach: Point,
}

/// New laws. Space is asked first, then everyone hears them from the
/// broker. Space also tells them to whoever starts later.
#[acton_message]
struct Decree(Laws);

#[acton_message]
struct Decreed;

impl Request for Decree {
    type Response = Decreed;
}

#[acton_message]
struct Pour {
    stars: Vec<u32>,
    heat: f64,
}

/// Heat for a star of a cluster, which only the cluster can find.
#[acton_message]
#[derive(Copy)]
struct Relay {
    star: u32,
    heat: f64,
}

#[acton_message]
struct Find(u32);

/// Where to ask next for a star.
#[acton_message]
enum Found {
    /// The star itself.
    Star(ActorHandle),
    /// The cluster that supervises it.
    Cluster(ActorHandle),
    /// No such star.
    Nobody,
}

impl Request for Find {
    type Response = Found;
}

/// A star that formed again asks its cluster for matter.
#[acton_message]
struct Gather {
    star: u32,
    mass: f64,
    handle: ActorHandle,
}

/// The cluster's answer to [`Gather`].
#[acton_message]
struct Gathered(Matter);

/// Matter nobody holds any more. A star that stopped names itself.
#[acton_message]
struct Fallback {
    star: Option<u32>,
    matter: Matter,
}

/// A star tells its cluster its mass.
#[acton_message]
struct Weigh {
    star: u32,
    mass: f64,
}

/// A cluster started and tells space its handle.
#[acton_message]
struct Opened {
    cluster: u32,
    handle: ActorHandle,
}

/// A cluster tells space how heavy it is.
#[acton_message]
struct Weight {
    cluster: u32,
    mass: f64,
}

/// A cluster's own timer: time for gas to fall onto its stars.
#[acton_message]
struct Rain;

/// Space's own timer: time to see whether the gas between the stars has
/// gathered into a new one.
#[acton_message]
struct Condense;

#[acton_message]
struct Audit;

/// What one cluster counts.
#[acton_message]
#[derive(Copy, Default, PartialEq)]
struct Ledger {
    cloud: Matter,
    stars: f64,
    members: u32,
}

impl Request for Audit {
    type Response = Ledger;
}

#[acton_message]
struct Census;

/// What space counts, and whom to ask for the rest.
#[acton_message]
struct Counted {
    medium: Matter,
    free: u32,
    bound: u32,
    clusters: Vec<ActorHandle>,
}

impl Request for Census {
    type Response = Counted;
}

#[acton_actor]
struct Cluster {
    id: u32,
    laws: Laws,
    seed: u32,
    cloud: Matter,
    // The mass of each star, as it last reported it.
    stars: BTreeMap<u32, f64>,
    // Where each star's mail goes. A handle outlives its star.
    handles: BTreeMap<u32, ActorHandle>,
    // The place of each star, and the star in each place.
    orders: BTreeMap<u32, u32>,
    seats: BTreeMap<u32, u32>,
    // Places a star was thrown out of, and how many places there are.
    vacant: BTreeSet<u32>,
    places: u32,
    // How many stars it has taken in.
    taken: u32,
    // Which places exchange light.
    links: BTreeMap<u32, BTreeSet<u32>>,
    space: Option<ActorHandle>,
    // What the onlooker and space last heard.
    told: Ledger,
    // Where its middle is in a sky this wide, how it moves, how far it
    // has turned, and what the other clusters pull it with.
    at: Point,
    wide: f64,
    motion: Motion,
    angle: f64,
    towed: Point,
    moved_at: Option<Instant>,
    // When it last gave up stars, since when it is giving up its last,
    // and whether it is done.
    yielded: Option<Instant>,
    closing: Option<Instant>,
    gone: bool,
}

impl Cluster {
    fn ledger(&self) -> Ledger {
        Ledger {
            cloud: self.cloud,
            stars: self.stars.values().sum(),
            members: u32::try_from(self.orders.len()).unwrap_or(u32::MAX),
        }
    }

    /// How fast it turns, in radians a second.
    fn spin(&self) -> f64 {
        let parts = self
            .orders
            .iter()
            .filter_map(|(star, order)| Some((*self.stars.get(star)?, *order)));
        self.motion.spin(inertia(parts))
    }

    /// Brings the mass it moves with in step with the mass it counts.
    fn weigh(&mut self) {
        let ledger = self.ledger();
        self.motion.mass = ledger.stars + ledger.cloud.mass();
    }

    /// Where the place of this order is now, measured from the middle,
    /// and how fast a star in it goes.
    fn sweep(&self, order: u32) -> (Point, Point) {
        let place = turned(slot(order), self.angle);
        (place, swept(self.motion.speed, self.spin(), place))
    }

    /// The stars a star exchanges light with that are there, each with
    /// the way to it in grains.
    fn neighbours(&self, star: u32) -> Vec<(u32, ActorHandle, Point)> {
        let Some(order) = self.orders.get(&star) else {
            return Vec::new();
        };
        let here = slot(*order);
        self.links
            .get(order)
            .into_iter()
            .flatten()
            .filter_map(|other| {
                let near = self.seats.get(other)?;
                let there = slot(*other);
                let reach = ((there.0 - here.0) / GRAIN, (there.1 - here.1) / GRAIN);
                Some((*near, self.handles.get(near)?.clone(), reach))
            })
            .collect()
    }
}

/// Where space last heard a star was.
#[derive(Clone, Debug)]
enum Whereabouts {
    /// Drifting on its own.
    Free(ActorHandle),
    /// Under this cluster, or on its way there.
    Bound(u32),
}

/// What space knows of a cluster.
#[derive(Clone, Debug, Default)]
struct Seat {
    body: Body,
    members: u32,
    // Nobody can join until the cluster has started.
    handle: Option<ActorHandle>,
    waiting: Vec<ActorHandle>,
    // How it drifts and how far it has turned, as it last said.
    speed: Point,
    angle: f64,
    // It ran into a heavier cluster and takes nobody in any more.
    closing: bool,
}

#[acton_actor]
struct Space {
    wide: f64,
    seed: u32,
    laws: Laws,
    dice: Dice,
    swarm: Swarm,
    stars: BTreeMap<u32, Whereabouts>,
    clusters: BTreeMap<u32, Seat>,
    // How many clusters there have been.
    founded: u32,
    // The gas no star and no cluster holds.
    medium: Matter,
    // Numbers that free stars have left behind, and how many stars have
    // had each number.
    spare: Vec<u32>,
    lives: BTreeMap<u32, u32>,
    told: f64,
}

/// A cluster forms a new star this long after the old one stopped. The
/// limit is far above what a sky can do, so no cluster gives up.
const PATIENCE: RestartLimiterConfig = RestartLimiterConfig {
    enabled: true,
    max_restarts: 1_000_000,
    window_secs: 1,
    initial_backoff_ms: 700,
    max_backoff_ms: 700,
    backoff_multiplier: 1.0,
};

/// How often a cluster moves on and says where it is.
const TICK: Duration = Duration::from_millis(250);

/// How long a cluster that breaks up waits for its stars to leave before
/// it stops with those that are left.
const LINGER: Duration = Duration::from_secs(6);

/// A cluster that ran into a heavier one gives up one star in this many
/// each time, and all of them once it has this few.
const SHARE: usize = 12;
const FEW: usize = 6;

/// How many of the free stars near a supernova take its heat and its
/// matter. The others near it are only pushed away.
const TOUCHED: usize = 6;

/// How many stars the gas between the stars can gather into at a time.
const LITTER: u32 = 24;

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
        lost.add(matter);
    }
}

/// Gives matter that reached nobody to whoever keeps what nobody holds:
/// a cluster for its cloud, or space for the gas between the stars.
async fn recover(keeper: Option<&ActorHandle>, lost: Matter) {
    if let (Some(keeper), true) = (keeper, lost.mass() > 0.0) {
        let fallback = Fallback {
            star: None,
            matter: lost,
        };
        tell(keeper, fallback).await;
    }
}

/// Lights the fuse of a star: its supernova follows in a moment. A star
/// that does not know where it is waits until it does.
fn ignite(actor: &mut ManagedActor<Started, Star>) {
    let model = &mut actor.model;
    if !matches!(model.stage, Stage::Burning | Stage::Ember) || model.adrift() {
        return;
    }
    model.stage = Stage::Teetering;
    let wait = model.laws.fuse_of(&mut model.dice);
    // The timer keeps running when its handle is dropped.
    drop(actor.handle().send_after(Blow, wait));
}

/// Takes a star out of its cluster: it asks to be released from
/// supervision and goes on as the same actor, unsupervised. Space will
/// say where it is. `kick` is the speed it was thrown with, as seen from
/// its place.
fn depart(actor: &mut ManagedActor<Started, Star>, cluster: ActorHandle, kick: Point) -> Work {
    let me = actor.handle().clone();
    let model = &mut actor.model;
    model.cluster = None;
    model.bound = None;
    model.peers.clear();
    model.afloat = false;
    let left = Left {
        star: model.id,
        handle: me.clone(),
        kick,
    };
    Box::pin(async move {
        if cluster.release(&me.id()).await.is_ok() {
            tell(&cluster, left).await;
        } else {
            // The cluster is restarting it anyway, or is gone.
            tell(&me, SystemSignal::Terminate).await;
        }
    })
}

/// Lights the fuse of a star that has reached the limit.
fn kindle(actor: &mut ManagedActor<Started, Star>) {
    if overloaded(actor.model.heat) {
        ignite(actor);
    }
}

/// The dice of one star: the same for a seed, a number and a life.
fn dice_of(seed: u32, star: u32, life: u32) -> Dice {
    let lineage = u64::from(seed) << 32 | u64::from(star);
    Dice::new(lineage.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ u64::from(life))
}

/// On each beat a star burns hydrogen, as much as its mass demands, and
/// ends when it has none left: in a supernova if it is massive, quietly
/// if it is light. A star of a cluster
/// then shines on its neighbours and, when it is hot, sheds matter to
/// them. A free star drifts and tells space where it has got to.
fn burn(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let watch = watch.clone();
    star.mutate_on::<Beat>(move |actor, _| {
        watch.count();
        let now = Instant::now();
        let model = &mut actor.model;
        if !model.stage.burns() {
            return Reply::ready();
        }
        let usual = model.laws.beat_of(model.pace);
        if model.adrift() {
            // Nothing to do until space says where it is.
            drop(actor.handle().send_after(Beat, usual));
            return Reply::ready();
        }
        let bound = model.cluster.is_some();
        let since = model
            .moved_at
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        model.moved_at = Some(now);
        // A free star beats more often when it is fast, and burns that
        // much less each time.
        let share = if bound {
            1.0
        } else {
            (since.as_secs_f64() / usual.as_secs_f64().max(1e-6)).min(1.5)
        };
        let mass = model.matter.mass();
        let wanted = thirst(mass) * share;
        let burnt = model.matter.burn(wanted);
        // A star short of hydrogen gives that much less heat.
        let fed = if wanted > 0.0 { burnt / wanted } else { 0.0 };
        model.warm(model.laws.burn(mass) * share * fed, now);
        // A star with nothing left to burn ends: a massive one in a
        // supernova, a light one quietly.
        let fate = Some(model.stage)
            .filter(|stage| *stage != Stage::Ember)
            .and_then(|_| ending(mass, model.beats, wanted, burnt));
        model.beats = model.beats.saturating_add(1);
        let (work, next) = if bound {
            (shine(model, mass), usual)
        } else {
            let work = wander(model, since, mass);
            (work, stride(usual, model.speed))
        };
        watch.report(model.looks());
        match fate {
            Some(Ending::Collapse) => ignite(actor),
            Some(Ending::Smoulder) => actor.model.stage = Stage::Ember,
            Some(Ending::Fade) => {
                // Whoever keeps it takes its matter once it has stopped,
                // and a cluster forms a new star in its place.
                actor.model.stage = Stage::Ended;
                let me = actor.handle().clone();
                return Box::pin(async move {
                    work.await;
                    tell(&me, SystemSignal::Terminate).await;
                });
            }
            None => {}
        }
        kindle(actor);
        drop(actor.handle().send_after(Beat, next));
        work
    });
}

/// What a star of a cluster sends on a beat.
fn shine(model: &mut Star, mass: f64) -> Work {
    let shine = Shine {
        from: model.id,
        heat: model.laws.radiance(model.heat),
        mass,
    };
    // The wind blows hardest towards whoever pulls hardest.
    let pulls = model.pulls();
    let shed = model.laws.shed(mass, model.heat);
    let wind = if pulls.is_empty() || shed <= 0.0 {
        Vec::new()
    } else {
        let weights: Vec<f64> = pulls.iter().map(|(_, pull, _)| *pull).collect();
        model.matter.take(shed).split(&weights)
    };
    let mass = model.matter.mass();
    // A cluster need not hear of a change it could not tell.
    let weigh = ((mass - model.told).abs() > 0.004).then(|| {
        model.told = mass;
        Weigh {
            star: model.id,
            mass,
        }
    });
    let cluster = model.cluster.clone();
    Box::pin(async move {
        let mut lost = Matter::default();
        for (index, (peer, _, _)) in pulls.iter().enumerate() {
            tell(peer, shine.clone()).await;
            if let Some(matter) = wind.get(index).filter(|part| part.mass() > 0.0) {
                carry(peer, Wind { matter: *matter }, *matter, &mut lost).await;
            }
        }
        recover(cluster.as_ref(), lost).await;
        if let (Some(cluster), Some(weigh)) = (cluster, weigh) {
            tell(&cluster, weigh).await;
        }
    })
}

/// What a free star does on a beat: it falls for as long as its last
/// beat is past, then says where that has brought it.
fn wander(model: &mut Star, since: Duration, mass: f64) -> Work {
    (model.at, model.speed) = fall(
        (model.at, model.speed),
        model.pulled,
        &model.wells,
        model.laws.gravity,
        since.as_secs_f64(),
        model.wide,
    );
    let report = Where {
        star: model.id,
        body: Body { at: model.at, mass },
        speed: model.speed,
    };
    let space = model.space.clone();
    Box::pin(async move {
        if let Some(space) = space {
            tell(&space, report).await;
        }
    })
}

/// Takes in what the neighbours, space and the onlooker send.
fn receive(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let count = watch.clone();
    star.mutate_on::<Shine>(move |actor, ctx| {
        count.count();
        let shine = ctx.message();
        let model = &mut actor.model;
        if let Some(peer) = model.peers.get_mut(&shine.from) {
            peer.mass = shine.mass;
        }
        if model.stage.burns() {
            model.warm(shine.heat, Instant::now());
            kindle(actor);
        }
        Reply::ready()
    });
    let count = watch.clone();
    star.mutate_on::<Wind>(move |actor, ctx| {
        count.count();
        // Matter is kept even by a star that is about to stop. It hands
        // everything back when it does.
        actor.model.matter.add(ctx.message().matter);
        Reply::ready()
    });
    let report = watch.clone();
    star.mutate_on::<Shock>(move |actor, ctx| {
        report.count();
        let shock = ctx.message();
        let model = &mut actor.model;
        model.matter.add(shock.matter);
        if let Some(peer) = model.peers.get_mut(&shock.from) {
            peer.mass = 0.0;
        }
        if !model.stage.burns() {
            return Reply::ready();
        }
        model.shocks = model.shocks.saturating_add(1);
        model.warm(shock.heat, Instant::now());
        let Some(cluster) = model.cluster.clone() else {
            // Nothing holds a free star in its place.
            model.speed = (model.speed.0 + shock.kick.0, model.speed.1 + shock.kick.1);
            report.report(model.looks());
            kindle(actor);
            return Reply::ready();
        };
        if !thrown(model.matter.mass(), shock.mass) {
            report.report(model.looks());
            kindle(actor);
            return Reply::ready();
        }
        // Too light to hold its place: it leaves the cluster.
        let kick = shock.kick;
        Reply::pending(depart(actor, cluster, kick))
    });
    let count = watch.clone();
    star.mutate_on::<Cast>(move |actor, _| {
        count.count();
        let model = &actor.model;
        // One that is still forming is told again once it burns.
        let cluster = model.cluster.clone().filter(|_| model.stage.burns());
        let work = cluster.map(|cluster| depart(actor, cluster, (0.0, 0.0)));
        Reply::pending(async move {
            if let Some(work) = work {
                work.await;
            }
        })
    });
    let report = watch.clone();
    star.mutate_on::<Heat>(move |actor, ctx| {
        report.count();
        let model = &mut actor.model;
        if model.stage.burns() {
            model.warm(ctx.message().heat, Instant::now());
            report.report(model.looks());
            kindle(actor);
        }
        Reply::ready()
    });
}

/// When its fuse runs out a star goes supernova: it forges heavy elements
/// and throws itself at whoever is near. A star of a cluster knows its
/// neighbours. A free star leaves that to space.
fn explode(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let watch = watch.clone();
    star.mutate_on::<Blow>(move |actor, _| {
        watch.count();
        let me = actor.handle().clone();
        let model = &mut actor.model;
        if model.stage != Stage::Teetering {
            return Reply::ready();
        }
        if model.adrift() {
            // It explodes once it knows where it is.
            model.stage = Stage::Burning;
            return Reply::ready();
        }
        model.stage = Stage::Ended;
        let mass = model.matter.mass();
        model.matter.forge(FORGED);
        let (from, heat) = (model.id, model.laws.blast(mass));
        watch.report(Sighting::Burst(from));
        let Some(cluster) = model.cluster.clone() else {
            // Nobody will form this star again, so all of it goes.
            let burst = Burst {
                star: from,
                at: model.at,
                heat,
                matter: model.matter.take(mass),
            };
            let space = model.space.clone();
            return Reply::pending(async move {
                let mut lost = Matter::default();
                if let Some(space) = &space {
                    let matter = burst.matter;
                    carry(space, burst, matter, &mut lost).await;
                }
                // Only a sky that is shutting down loses this.
                recover(space.as_ref(), lost).await;
                tell(&me, SystemSignal::Terminate).await;
            });
        };
        let pulls = model.pulls();
        let parts = if pulls.is_empty() {
            Vec::new()
        } else {
            // The blast goes every way, and a little more towards
            // whoever pulls hardest.
            let weights: Vec<f64> = pulls.iter().map(|(_, pull, _)| 0.25 + pull).collect();
            model.matter.take(mass * EJECTED).split(&weights)
        };
        let blast = model.bound.map(|(cluster, order)| Blast {
            star: from,
            cluster,
            order,
            heat,
        });
        let space = model.space.clone();
        Reply::pending(async move {
            let mut lost = Matter::default();
            for ((peer, _, reach), matter) in pulls.iter().zip(parts) {
                let shock = Shock {
                    from,
                    heat,
                    matter,
                    kick: shove((0.0, 0.0), *reach, 1.0),
                    mass,
                };
                carry(peer, shock, matter, &mut lost).await;
            }
            recover(Some(&cluster), lost).await;
            if let (Some(space), Some(blast)) = (space, blast) {
                tell(&space, blast).await;
            }
            // The cluster forms a new star once this one has stopped.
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
        actor.model.decreed = true;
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
            matter: model.matter,
            heat: model.heat,
            warmth: model.warmth(),
            blast: model.laws.blast(model.matter.mass()),
            beats: model.beats,
            shocks: model.shocks,
            neighbours: u32::try_from(model.pulls().len()).unwrap_or(u32::MAX),
            name,
        };
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(portrait).await })
    });
}

/// A free star: where it begins and what it begins with.
#[derive(Clone, Debug)]
struct Lone {
    star: u32,
    life: u32,
    at: Point,
    matter: Matter,
    wide: f64,
    seed: u32,
    laws: Laws,
    space: ActorHandle,
    watch: Watch,
}

impl Lone {
    /// Builds a star that nobody supervises.
    fn build(self, star: &mut ManagedActor<Idle, Star>) {
        let mut dice = dice_of(self.seed, self.star, self.life);
        let model = &mut star.model;
        model.id = self.star;
        model.life = self.life;
        model.laws = self.laws;
        model.pace = dice.swing();
        model.at = self.at;
        model.wide = self.wide;
        model.matter = self.matter;
        // A newborn is not yet as hot as it will get.
        model.heat = 0.3 * self.matter.mass();
        model.stage = Stage::Burning;
        model.afloat = true;
        model.space = Some(self.space.clone());
        let first = self.laws.beat_of(model.pace).mul_f64(dice.roll());
        model.dice = dice;

        let (place, space, watch) = (self.star, self.space.clone(), self.watch.clone());
        star.after_start(move |actor| {
            let (me, space) = (actor.handle().clone(), space.clone());
            watch.report(actor.model.looks());
            drop(me.send_after(Beat, first));
            async move {
                // Subscribed before space hears of this star, so any
                // decree space does not pass on itself comes by broker.
                me.subscribe::<Decree>().await;
                let arrived = Arrived {
                    star: place,
                    handle: me.clone(),
                };
                tell(&space, arrived).await;
            }
        });
        equip(star, &self.watch);
    }
}

/// What a star does when it stops, whatever it was. A star of a cluster
/// gives what it still held back to the cluster. A free one leaves it
/// to space, which also learns that its number is free.
fn farewell(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let watch = watch.clone();
    star.after_stop(move |actor| {
        // The mailbox is empty by now, so this is everything.
        let model = &actor.model;
        let (place, matter) = (model.id, model.matter);
        // A star that leaves for a cluster is still to be seen.
        if model.stage != Stage::Leaving {
            watch.report(Sighting::Faded(place));
        }
        let (cluster, space) = (model.cluster.clone(), model.space.clone());
        let id = actor.handle().id();
        async move {
            if let Some(cluster) = cluster {
                let fallback = Fallback {
                    star: Some(place),
                    matter,
                };
                // A cluster that broke up is gone before its last stars.
                let mut lost = Matter::default();
                carry(&cluster, fallback, matter, &mut lost).await;
                recover(space.as_ref(), lost).await;
            } else if let Some(space) = space {
                let lost = Lost {
                    star: place,
                    id,
                    matter,
                };
                tell(&space, lost).await;
            }
        }
    });
}

/// Everything a star can do, free or in a cluster.
fn equip(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    farewell(star, watch);
    roam(star, watch);
    settle(star, watch);
    burn(star, watch);
    receive(star, watch);
    explode(star, watch);
    attend(star, watch);
}

/// Follows the pull space tells it of, leaves for a cluster when space
/// says one takes it in, and learns where it is after a cluster threw
/// it out.
fn roam(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let count = watch.clone();
    star.mutate_on::<Pull>(move |actor, ctx| {
        count.count();
        let pull = ctx.message();
        actor.model.pulled = pull.steady;
        actor.model.wells.clone_from(&pull.wells);
        Reply::ready()
    });
    let count = watch.clone();
    star.mutate_on::<Join>(move |actor, ctx| {
        count.count();
        let me = actor.handle().clone();
        let model = &mut actor.model;
        if !model.stage.burns() || model.cluster.is_some() || !model.afloat {
            return Reply::ready();
        }
        model.stage = Stage::Leaving;
        model.warm(0.0, Instant::now());
        let matter = model.matter.take(model.matter.mass());
        let enrol = Enrol {
            star: model.id,
            life: model.life,
            matter,
            heat: model.heat,
            at: model.at,
            speed: model.speed,
        };
        let (cluster, space) = (ctx.message().cluster.clone(), model.space.clone());
        Reply::pending(async move {
            let mut lost = Matter::default();
            carry(&cluster, enrol, matter, &mut lost).await;
            recover(space.as_ref(), lost).await;
            tell(&me, SystemSignal::Terminate).await;
        })
    });
    let watch = watch.clone();
    star.mutate_on::<Adrift>(move |actor, ctx| {
        watch.count();
        let adrift = *ctx.message();
        let model = &mut actor.model;
        if !model.stage.burns() || model.cluster.is_some() {
            return Reply::ready();
        }
        model.at = adrift.at;
        model.speed = adrift.speed;
        model.wide = adrift.wide;
        model.pulled = (0.0, 0.0);
        model.wells.clear();
        model.moved_at = Some(Instant::now());
        model.afloat = true;
        watch.report(model.looks());
        // It may have reached the limit on its way out.
        kindle(actor);
        Reply::ready()
    });
}

/// A star's place in a cluster.
#[derive(Clone, Debug)]
struct Place {
    star: u32,
    cluster_id: u32,
    order: u32,
    seed: u32,
    // What the star brought with it when it joined.
    first: Enrol,
    cluster: ActorHandle,
    space: Option<ActorHandle>,
    watch: Watch,
}

impl Place {
    /// How to build the star of this place, each time its cluster starts
    /// one: first the star that joined, then stars formed from the cloud.
    fn blueprint(self) -> impl Fn(&mut ManagedActor<Idle, Star>) + Send + Sync + 'static {
        let starts = AtomicU32::new(0);
        move |star| {
            let again = starts.fetch_add(1, Ordering::Relaxed);
            let life = self.first.life.saturating_add(again);
            let mut dice = dice_of(self.seed, self.star, life);
            let model = &mut star.model;
            model.id = self.star;
            model.life = life;
            model.pace = dice.swing();
            model.dice = dice;
            model.cluster = Some(self.cluster.clone());
            model.space.clone_from(&self.space);
            model.bound = Some((self.cluster_id, self.order));
            model.joined = again == 0;
            if model.joined {
                model.matter = self.first.matter;
                model.heat = self.first.heat;
            }

            self.announce(star);
            equip(star, &self.watch);
        }
    }

    /// Tells the cluster the handle of a star that started.
    fn announce(&self, star: &mut ManagedActor<Idle, Star>) {
        let (place, cluster) = (self.star, self.cluster.clone());
        star.after_start(move |actor| {
            let (me, cluster) = (actor.handle().clone(), cluster.clone());
            async move {
                // Subscribing before announcing means the broker knows of
                // this star before its cluster welcomes it with the laws.
                me.subscribe::<Decree>().await;
                let arrived = Arrived {
                    star: place,
                    handle: me.clone(),
                };
                tell(&cluster, arrived).await;
            }
        });
    }
}

/// Learns the laws and the neighbours from the cluster. The star that
/// joined burns on with what it brought. One that formed in its place
/// first gathers matter from the cluster's cloud.
fn settle(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    {
        let seen = watch.clone();
        star.mutate_on::<Welcome>(move |actor, ctx| {
            let watch = &seen;
            watch.count();
            let welcome = ctx.message();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            if !model.decreed {
                model.laws = welcome.laws;
            }
            for (other, handle, reach) in &welcome.neighbours {
                let peer = Peer {
                    handle: Some(handle.clone()),
                    mass: 0.0,
                    reach: *reach,
                };
                model.peers.insert(*other, peer);
            }
            if model.joined {
                let first = model.laws.beat_of(model.pace).mul_f64(model.dice.roll());
                model.light(watch);
                drop(me.send_after(Beat, first));
                kindle(actor);
                return Reply::ready();
            }
            let rank = model.dice.roll();
            let gather = Gather {
                star: model.id,
                mass: model.laws.appetite(rank),
                handle: me,
            };
            let cluster = model.cluster.clone();
            Reply::pending(async move {
                if let Some(cluster) = cluster {
                    tell(&cluster, gather).await;
                }
            })
        });
        let count = watch.clone();
        star.mutate_on::<Neighbour>(move |actor, ctx| {
            count.count();
            let neighbour = ctx.message();
            // Whoever was there before is gone, and its mass with it.
            let peer = Peer {
                handle: Some(neighbour.handle.clone()),
                mass: 0.0,
                reach: neighbour.reach,
            };
            actor.model.peers.insert(neighbour.star, peer);
            Reply::ready()
        });
        let count = watch.clone();
        star.mutate_on::<Vacated>(move |actor, ctx| {
            count.count();
            actor.model.peers.remove(&ctx.message().star);
            Reply::ready()
        });
        let watch = watch.clone();
        star.mutate_on::<Gathered>(move |actor, ctx| {
            watch.count();
            let model = &mut actor.model;
            model.matter.add(ctx.message().0);
            // A newborn is not yet as hot as it will get.
            model.heat = 0.3 * model.matter.mass();
            model.light(&watch);
            let first = model.laws.beat_of(model.pace).mul_f64(model.dice.roll());
            drop(actor.handle().send_after(Beat, first));
            Reply::ready()
        });
    }
}

/// Tells the onlooker and space of a change that is large enough to see.
fn tally(
    actor: &mut ManagedActor<Started, Cluster>,
    watch: &Watch,
) -> Option<(ActorHandle, Weight)> {
    let model = &mut actor.model;
    let ledger = model.ledger();
    let moved = (ledger.stars - model.told.stars).abs()
        + (ledger.cloud.mass() - model.told.cloud.mass()).abs();
    if moved < 0.02 && ledger.members == model.told.members {
        return None;
    }
    model.told = ledger;
    watch.report(Sighting::Weighed {
        cluster: model.id,
        members: ledger.members,
        stars: ledger.stars,
        cloud: ledger.cloud.mass(),
        metals: ledger.cloud.metal_share(),
    });
    let weight = Weight {
        cluster: model.id,
        mass: ledger.stars + ledger.cloud.mass(),
    };
    Some((model.space.clone()?, weight))
}

async fn pass(weight: Option<(ActorHandle, Weight)>) {
    if let Some((space, weight)) = weight {
        tell(&space, weight).await;
    }
}

/// What a cluster is built from.
#[derive(Clone, Debug)]
struct Founding {
    cluster: u32,
    at: Point,
    wide: f64,
    seed: u32,
    laws: Laws,
    space: ActorHandle,
    broker: BrokerRef,
    watch: Watch,
}

impl Founding {
    /// How to build a cluster.
    fn blueprint(self) -> impl Fn(&mut ManagedActor<Idle, Cluster>) + Send + Sync + 'static {
        move |cluster| {
            let model = &mut cluster.model;
            model.id = self.cluster;
            model.seed = self.seed;
            model.laws = self.laws;
            model.space = Some(self.space.clone());
            model.at = self.at;
            model.wide = self.wide;

            let (id, space, rain) = (self.cluster, self.space.clone(), self.laws.rain);
            // Clusters do not all rain at the same moment.
            let first = rain.mul_f64(Dice::new(u64::from(id)).roll());
            cluster.after_start(move |actor| {
                let (me, space) = (actor.handle().clone(), space.clone());
                drop(me.send_after(Rain, first));
                drop(me.send_after(Drift, TICK));
                async move {
                    me.subscribe::<Decree>().await;
                    let opened = Opened {
                        cluster: id,
                        handle: me.clone(),
                    };
                    tell(&space, opened).await;
                }
            });
            self.adopt(cluster);
            self.introduce(cluster);
            self.keep(cluster);
            self.serve(cluster);
            self.wander(cluster);
        }
    }

    /// Takes a free star under supervision. From now on the cluster forms
    /// a new star whenever the one in this place stops.
    fn adopt(&self, cluster: &mut ManagedActor<Idle, Cluster>) {
        let (watch, broker) = (self.watch.clone(), self.broker.clone());
        cluster.mutate_on::<Enrol>(move |actor, ctx| {
            watch.count();
            let enrol = ctx.message().clone();
            let me = actor.handle().clone();
            // The innermost place nobody is in.
            let model = &actor.model;
            let order = model.vacant.first().copied().unwrap_or(model.places);
            let place = Place {
                star: enrol.star,
                cluster_id: model.id,
                order,
                seed: model.seed,
                first: enrol.clone(),
                cluster: me.clone(),
                space: model.space.clone(),
                watch: watch.clone(),
            };
            let name = format!("star-{}", enrol.star);
            let supervised = ActorConfig::for_supervised_child(name, me, Some(broker.clone()))
                .ok()
                .map(|config| config.with_restart_limiter(PATIENCE))
                .and_then(|config| actor.supervise_deferred(config, place.blueprint()).ok());
            let model = &mut actor.model;
            if supervised.is_none() {
                // A star that cannot be placed leaves its matter behind.
                model.cloud.add(enrol.matter);
                return Reply::pending(pass(tally(actor, &watch)));
            }
            // It brings its drift along, and makes the cluster turn if it
            // came in off-centre.
            let from = (enrol.at.0 - model.at.0, enrol.at.1 - model.at.1);
            model.weigh();
            model.motion = model.motion.with(from, enrol.matter.mass(), enrol.speed);
            model.orders.insert(enrol.star, order);
            model.seats.insert(order, enrol.star);
            model.stars.insert(enrol.star, enrol.matter.mass());
            if !model.vacant.remove(&order) {
                // A new place, which exchanges light with the nearest of
                // the places further in.
                model.places = order.saturating_add(1);
                for elder in elders(order) {
                    model.links.entry(order).or_default().insert(elder);
                    model.links.entry(elder).or_default().insert(order);
                }
            }
            watch.report(Sighting::Enrolled {
                star: enrol.star,
                cluster: model.id,
                order,
                turn: model.taken,
            });
            model.taken = model.taken.saturating_add(1);
            Reply::pending(pass(tally(actor, &watch)))
        });
        let watch = self.watch.clone();
        cluster.mutate_on::<Left>(move |actor, ctx| {
            watch.count();
            let Left { star, handle, kick } = ctx.message().clone();
            let model = &mut actor.model;
            let Some(order) = model.orders.remove(&star) else {
                // Nobody here knows it, so nobody can say where it is.
                return Reply::pending(async move {
                    tell(&handle, SystemSignal::Terminate).await;
                });
            };
            // It leaves from where its place is now, as fast as that
            // place goes and with the speed it was thrown with besides.
            let (place, pace) = model.sweep(order);
            let thrown = turned(kick, model.angle);
            model.weigh();
            let mass = model.stars.remove(&star).unwrap_or_default();
            model.motion = model.motion.without(place, mass, pace);
            model.seats.remove(&order);
            model.vacant.insert(order);
            model.handles.remove(&star);
            let neighbours: Vec<ActorHandle> = model
                .links
                .get(&order)
                .into_iter()
                .flatten()
                .filter_map(|other| model.handles.get(model.seats.get(other)?).cloned())
                .collect();
            let freed = Freed {
                star,
                cluster: model.id,
                handle,
                at: (model.at.0 + place.0, model.at.1 + place.1),
                speed: (pace.0 + thrown.0, pace.1 + thrown.1),
            };
            let space = model.space.clone();
            let weight = tally(actor, &watch);
            let last = dissolve(actor, &watch, false);
            Reply::pending(async move {
                for neighbour in &neighbours {
                    tell(neighbour, Vacated { star }).await;
                }
                if let Some(space) = space {
                    tell(&space, freed).await;
                }
                pass(weight).await;
                if let Some(last) = last {
                    last.await;
                }
            })
        });
    }

    /// Introduces a star that started to its neighbours, and them to it.
    fn introduce(&self, cluster: &mut ManagedActor<Idle, Cluster>) {
        let count = self.watch.clone();
        cluster.mutate_on::<Arrived>(move |actor, ctx| {
            count.count();
            let Arrived { star, handle } = ctx.message().clone();
            let model = &mut actor.model;
            model.handles.insert(star, handle.clone());
            let neighbours = model.neighbours(star);
            let (laws, closing) = (model.laws, model.closing.is_some());
            Reply::pending(async move {
                for (_, neighbour, reach) in &neighbours {
                    let back = Neighbour {
                        star,
                        handle: handle.clone(),
                        reach: (-reach.0, -reach.1),
                    };
                    tell(neighbour, back).await;
                }
                tell(&handle, Welcome { laws, neighbours }).await;
                if closing {
                    tell(&handle, Cast).await;
                }
            })
        });
        let count = self.watch.clone();
        cluster.mutate_on::<Decree>(move |actor, ctx| {
            count.count();
            actor.model.laws = ctx.message().0;
            Reply::ready()
        });
    }

    /// Hands gas to stars that form, takes back what falls back, lets
    /// some of it fall on the stars that are there, and keeps count.
    fn keep(&self, cluster: &mut ManagedActor<Idle, Cluster>) {
        let watch = self.watch.clone();
        cluster.mutate_on::<Gather>(move |actor, ctx| {
            watch.count();
            let Gather { star, mass, handle } = ctx.message().clone();
            let matter = actor.model.cloud.take(mass);
            actor.model.stars.insert(star, matter.mass());
            let closing = actor.model.closing.is_some();
            let weight = tally(actor, &watch);
            let me = actor.handle().clone();
            Reply::pending(async move {
                let mut lost = Matter::default();
                carry(&handle, Gathered(matter), matter, &mut lost).await;
                if closing {
                    tell(&handle, Cast).await;
                }
                // The star stopped before its matter got there.
                recover(Some(&me), lost).await;
                pass(weight).await;
            })
        });
        let watch = self.watch.clone();
        cluster.mutate_on::<Fallback>(move |actor, ctx| {
            watch.count();
            let fallback = ctx.message();
            actor.model.cloud.add(fallback.matter);
            if let Some(star) = fallback.star {
                actor.model.stars.insert(star, 0.0);
            }
            Reply::pending(pass(tally(actor, &watch)))
        });
        let watch = self.watch.clone();
        cluster.mutate_on::<Weigh>(move |actor, ctx| {
            watch.count();
            let weigh = ctx.message();
            actor.model.stars.insert(weigh.star, weigh.mass);
            Reply::pending(pass(tally(actor, &watch)))
        });
        let watch = self.watch.clone();
        cluster.mutate_on::<Rain>(move |actor, _| {
            watch.count();
            let model = &mut actor.model;
            // The heavier a star, the more of the gas it sweeps up.
            let (reached, weights): (Vec<ActorHandle>, Vec<f64>) = model
                .stars
                .iter()
                .filter(|(_, mass)| **mass > 0.0)
                .filter_map(|(star, mass)| Some((model.handles.get(star)?.clone(), sweep(*mass))))
                .unzip();
            let parts = if reached.is_empty() {
                Vec::new()
            } else {
                let falling = RAIN * model.cloud.mass();
                model.cloud.take(falling).split(&weights)
            };
            let next = model.laws.rain;
            let weight = tally(actor, &watch);
            let me = actor.handle().clone();
            drop(me.send_after(Rain, next));
            Reply::pending(async move {
                let mut lost = Matter::default();
                for (star, matter) in reached.iter().zip(parts) {
                    carry(star, Wind { matter }, matter, &mut lost).await;
                }
                recover(Some(&me), lost).await;
                pass(weight).await;
            })
        });
    }

    /// Answers the onlooker: passes heat on to a star, says where a star
    /// is, and opens its books.
    fn serve(&self, cluster: &mut ManagedActor<Idle, Cluster>) {
        let count = self.watch.clone();
        cluster.mutate_on::<Relay>(move |actor, ctx| {
            count.count();
            let Relay { star, heat } = *ctx.message();
            let found = actor.model.handles.get(&star).cloned();
            Reply::pending(async move {
                if let Some(star) = found {
                    tell(&star, Heat { heat }).await;
                }
            })
        });
        let count = self.watch.clone();
        cluster.mutate_on::<Find>(move |actor, ctx| {
            count.count();
            let found = actor
                .model
                .handles
                .get(&ctx.message().0)
                .map_or(Found::Nobody, |star| Found::Star(star.clone()));
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(found).await })
        });
        let count = self.watch.clone();
        cluster.mutate_on::<Audit>(move |actor, ctx| {
            count.count();
            let (ledger, reply) = (actor.model.ledger(), ctx.reply_envelope());
            Reply::pending(async move { reply.send(ledger).await })
        });
    }
}

impl Founding {
    /// Moves on with the momentum of its stars, turns, says where it is,
    /// follows the pull of the other clusters, and gives up stars when
    /// space says it ran into a heavier one.
    fn wander(&self, cluster: &mut ManagedActor<Idle, Cluster>) {
        let watch = self.watch.clone();
        cluster.mutate_on::<Drift>(move |actor, _| {
            watch.count();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            if model.gone {
                return Reply::ready();
            }
            let now = Instant::now();
            let seconds = model
                .moved_at
                .map_or(0.0, |before| now.duration_since(before).as_secs_f64());
            model.moved_at = Some(now);
            let spin = model.spin();
            model.angle = spin.mul_add(seconds, model.angle).rem_euclid(TAU);
            let pull = (
                model.towed.0 * model.laws.gravity,
                model.towed.1 * model.laws.gravity,
            );
            (model.at, model.motion.speed) =
                coast(model.at, model.motion.speed, pull, seconds, model.wide);
            watch.report(Sighting::Moved {
                cluster: model.id,
                at: model.at,
                speed: model.motion.speed,
                angle: model.angle,
                spin,
            });
            let roamed = Roamed {
                cluster: model.id,
                at: model.at,
                speed: model.motion.speed,
                angle: model.angle,
                closing: model.closing.is_some(),
            };
            let space = model.space.clone();
            let overdue = model
                .closing
                .is_some_and(|since| now.duration_since(since) > LINGER);
            let last = dissolve(actor, &watch, overdue);
            if last.is_none() {
                drop(me.send_after(Drift, TICK));
            }
            Reply::pending(async move {
                if let Some(space) = space {
                    tell(&space, roamed).await;
                }
                if let Some(last) = last {
                    last.await;
                }
            })
        });
        let count = self.watch.clone();
        cluster.mutate_on::<Tow>(move |actor, ctx| {
            count.count();
            actor.model.towed = ctx.message().0;
            Reply::ready()
        });
        let watch = self.watch.clone();
        cluster.mutate_on::<Yield>(move |actor, _| {
            watch.count();
            let now = Instant::now();
            let model = &mut actor.model;
            let lately = model
                .yielded
                .is_some_and(|before| now.duration_since(before) < TICK);
            if model.gone || lately {
                return Reply::ready();
            }
            model.yielded = Some(now);
            // The outermost go first. What is left of a cluster that has
            // only a few goes all at once, and the cluster with it.
            let members = model.orders.len();
            let share = if members <= FEW {
                model.closing.get_or_insert(now);
                members
            } else {
                (members / SHARE).max(FEW / 2)
            };
            let stars: Vec<ActorHandle> = model
                .seats
                .values()
                .rev()
                .take(share)
                .filter_map(|star| model.handles.get(star).cloned())
                .collect();
            let last = dissolve(actor, &watch, false);
            Reply::pending(async move {
                for star in &stars {
                    tell(star, Cast).await;
                }
                if let Some(last) = last {
                    last.await;
                }
            })
        });
    }
}

/// Ends a cluster that is breaking up once its last star has left, or
/// at once when `anyway`: it gives space its gas and stops.
fn dissolve(
    actor: &mut ManagedActor<Started, Cluster>,
    watch: &Watch,
    anyway: bool,
) -> Option<Work> {
    let me = actor.handle().clone();
    let model = &mut actor.model;
    let empty = model.closing.is_some() && model.orders.is_empty();
    if model.gone || !(empty || anyway) {
        return None;
    }
    model.gone = true;
    watch.report(Sighting::Dissolved(model.id));
    let dissolved = Dissolved {
        cluster: model.id,
        cloud: model.cloud.take(model.cloud.mass()),
    };
    let space = model.space.clone();
    Some(Box::pin(async move {
        if let Some(space) = space {
            tell(&space, dissolved).await;
        }
        tell(&me, SystemSignal::Terminate).await;
    }))
}

/// What space is built with, and what its handlers share.
#[derive(Clone, Debug)]
struct Heavens {
    care: Care,
    runtime: ActorRuntime,
    broker: BrokerRef,
    watch: Watch,
}

impl Heavens {
    /// Takes a free star into a cluster. It is told to join at once if
    /// the cluster has started, and waits for that otherwise.
    fn bind(model: &mut Space, star: u32, cluster: u32) -> Option<(ActorHandle, Join)> {
        let Some(Whereabouts::Free(handle)) = model.stars.get(&star).cloned() else {
            return None;
        };
        let seat = model.clusters.get_mut(&cluster)?;
        seat.members = seat.members.saturating_add(1);
        model.swarm.remove(star);
        model.stars.insert(star, Whereabouts::Bound(cluster));
        if let Some(cluster) = seat.handle.clone() {
            return Some((handle, Join { cluster }));
        }
        seat.waiting.push(handle);
        None
    }

    /// What pulls on a free star: every cluster, by the mass it counts,
    /// and the free stars close by. The clusters that pull hardest are
    /// named, so that the star can swing around them.
    fn pull_on(model: &Space, star: u32, at: Point, near: &[(u32, Body)]) -> Pull {
        let clusters: Vec<Well> = model
            .clusters
            .values()
            .map(|seat| Well {
                body: seat.body,
                soft: reach_of(seat.members) / 2.0,
            })
            .collect();
        let (wells, rest) = strongest(at, &clusters, 3);
        let steady = near
            .iter()
            .filter(|(other, _)| *other != star)
            .map(|(_, body)| pull(at, body.at, body.mass, 2.0 * GRAIN))
            .fold(rest, |(x, y), part| (x + part.0, y + part.1));
        Pull { steady, wells }
    }

    /// Hears where a free star is. Tells it what pulls on it, or hands it
    /// to the cluster it has drifted into, or founds a cluster around it
    /// when enough stars have gathered there.
    fn track(&self, space: &mut ManagedActor<Idle, Space>) {
        let heavens = self.clone();
        space.mutate_on::<Where>(move |actor, ctx| {
            heavens.watch.count();
            let Where { star, body, speed } = *ctx.message();
            let model = &mut actor.model;
            let Some(Whereabouts::Free(handle)) = model.stars.get(&star).cloned() else {
                return Reply::ready();
            };
            model.swarm.place(star, body);
            let mut room = f64::INFINITY;
            let mut inside = None;
            for (cluster, seat) in &model.clusters {
                let far = span(seat.body.at, body.at) - reach_of(seat.members);
                room = room.min(far);
                // A star that is still fast, as the cluster sees it,
                // swings through.
                let slow = (speed.0 - seat.speed.0).hypot(speed.1 - seat.speed.1) < CATCH;
                if far <= 0.0 && slow && !seat.closing && inside.is_none() {
                    inside = Some(*cluster);
                }
            }
            if let Some(cluster) = inside {
                let joining = Self::bind(model, star, cluster);
                return Reply::pending(async move {
                    if let Some((star, join)) = joining {
                        tell(&star, join).await;
                    }
                });
            }
            let near = model.swarm.near(body.at, NEARBY);
            let huddle: Vec<(u32, Body)> = near
                .iter()
                .filter(|(_, other)| span(other.at, body.at) <= HUDDLE)
                .copied()
                .collect();
            if huddle.len() >= QUORUM && room > CLEARANCE {
                heavens.found(actor, &huddle);
                return Reply::ready();
            }
            let pulled = Self::pull_on(model, star, body.at, &near);
            Reply::pending(async move { tell(&handle, pulled).await })
        });
        let count = self.watch.clone();
        space.mutate_on::<Arrived>(move |actor, ctx| {
            count.count();
            let Arrived { star, handle } = ctx.message().clone();
            let laws = actor.model.laws;
            actor
                .model
                .stars
                .insert(star, Whereabouts::Free(handle.clone()));
            // A decree may have gone out while this star was starting.
            Reply::pending(async move { tell(&handle, Decree(laws)).await })
        });
    }

    /// Founds a cluster in the middle of some free stars and binds them
    /// to it.
    fn found(&self, actor: &mut ManagedActor<Started, Space>, huddle: &[(u32, Body)]) {
        let me = actor.handle().clone();
        let cluster = actor.model.founded;
        let bodies: Vec<Body> = huddle.iter().map(|(_, body)| *body).collect();
        let at = middle(&bodies).at;
        let founding = Founding {
            cluster,
            at,
            wide: actor.model.wide,
            seed: actor.model.seed,
            laws: actor.model.laws,
            space: me.clone(),
            broker: self.broker.clone(),
            watch: self.watch.clone(),
        };
        let name = format!("cluster-{cluster}");
        let supervised = ActorConfig::for_supervised_child(name, me, Some(self.broker.clone()))
            .ok()
            .map(|config| {
                // The cluster restarts its stars the way the sky was told.
                // It is not started again itself once it has broken up.
                config
                    .with_supervision_strategy(strategy(self.care))
                    .with_restart_policy(RestartPolicy::Transient)
                    .with_restart_limiter(PATIENCE)
            })
            .and_then(|config| actor.supervise_deferred(config, founding.blueprint()).ok());
        if supervised.is_none() {
            return;
        }
        let model = &mut actor.model;
        model.founded = model.founded.saturating_add(1);
        let seat = Seat {
            body: Body { at, mass: 0.0 },
            ..Seat::default()
        };
        self.watch.report(Sighting::Founded {
            cluster,
            at: seat.body.at,
        });
        model.clusters.insert(cluster, seat);
        for (star, _) in huddle {
            // The cluster has not started, so each of them waits.
            Self::bind(model, *star, cluster);
        }
    }

    /// Hears from the clusters: one has started and can take in the
    /// stars that wait for it, or one has counted its mass again.
    fn hear(&self, space: &mut ManagedActor<Idle, Space>) {
        let count = self.watch.clone();
        space.mutate_on::<Opened>(move |actor, ctx| {
            count.count();
            let Opened { cluster, handle } = ctx.message().clone();
            let laws = actor.model.laws;
            let waiting = actor.model.clusters.get_mut(&cluster).map(|seat| {
                seat.handle = Some(handle.clone());
                std::mem::take(&mut seat.waiting)
            });
            Reply::pending(async move {
                // A decree may have gone out while it was starting.
                tell(&handle, Decree(laws)).await;
                for star in waiting.into_iter().flatten() {
                    let cluster = handle.clone();
                    tell(&star, Join { cluster }).await;
                }
            })
        });
        let watch = self.watch.clone();
        space.mutate_on::<Freed>(move |actor, ctx| {
            watch.count();
            let freed = ctx.message().clone();
            let model = &mut actor.model;
            if let Some(seat) = model.clusters.get_mut(&freed.cluster) {
                seat.members = seat.members.saturating_sub(1);
            }
            let adrift = Adrift {
                at: freed.at,
                speed: freed.speed,
                wide: model.wide,
            };
            model
                .stars
                .insert(freed.star, Whereabouts::Free(freed.handle.clone()));
            watch.report(Sighting::Thrown {
                star: freed.star,
                cluster: freed.cluster,
            });
            Reply::pending(async move { tell(&freed.handle, adrift).await })
        });
        let count = self.watch.clone();
        space.mutate_on::<Weight>(move |actor, ctx| {
            count.count();
            let weight = ctx.message();
            if let Some(seat) = actor.model.clusters.get_mut(&weight.cluster) {
                seat.body.mass = weight.mass;
            }
            Reply::ready()
        });
        self.steer(space);
    }

    /// Hears where a cluster is. Tells it what the other clusters pull
    /// it with, and has the lighter of two that ran into each other give
    /// up stars. Takes the gas of one that has given up its last.
    fn steer(&self, space: &mut ManagedActor<Idle, Space>) {
        let count = self.watch.clone();
        space.mutate_on::<Roamed>(move |actor, ctx| {
            count.count();
            let roamed = *ctx.message();
            let model = &mut actor.model;
            let Some(seat) = model.clusters.get_mut(&roamed.cluster) else {
                return Reply::ready();
            };
            seat.body.at = roamed.at;
            seat.speed = roamed.speed;
            seat.angle = roamed.angle;
            let (me, mine) = (seat.clone(), roamed.cluster);
            let mut tow = (0.0, 0.0);
            let mut yields = roamed.closing;
            let mut lighter = Vec::new();
            for (other, there) in &model.clusters {
                if *other == mine {
                    continue;
                }
                let part = haul((me.body.at, me.members), (there.body, there.members));
                tow = (tow.0 + part.0, tow.1 + part.1);
                let met = collided((me.body.at, me.members), (there.body.at, there.members));
                if !met || there.handle.is_none() {
                    continue;
                }
                // The lighter one gives way, or the younger of two that
                // weigh the same.
                if (me.body.mass, *other) < (there.body.mass, mine) {
                    yields = true;
                } else {
                    lighter.push(*other);
                }
            }
            let mut giving: Vec<ActorHandle> = Vec::new();
            for cluster in lighter {
                if let Some(seat) = model.clusters.get_mut(&cluster) {
                    seat.closing = true;
                    giving.extend(seat.handle.clone());
                }
            }
            if let Some(seat) = model.clusters.get_mut(&mine) {
                // It takes stars in again once it is clear of the other.
                seat.closing = yields;
            }
            if yields && !roamed.closing {
                giving.extend(me.handle.clone());
            }
            Reply::pending(async move {
                if let Some(cluster) = me.handle {
                    tell(&cluster, Tow(tow)).await;
                }
                for cluster in &giving {
                    tell(cluster, Yield).await;
                }
            })
        });
        let count = self.watch.clone();
        space.mutate_on::<Dissolved>(move |actor, ctx| {
            count.count();
            let dissolved = ctx.message();
            let model = &mut actor.model;
            model.medium.add(dissolved.cloud);
            model.clusters.remove(&dissolved.cluster);
            // Whoever was still on its way there is gone with it.
            let gone: Vec<u32> = model
                .stars
                .iter()
                .filter(|(_, star)| matches!(star, Whereabouts::Bound(cluster) if *cluster == dissolved.cluster))
                .map(|(star, _)| *star)
                .collect();
            for star in gone {
                model.stars.remove(&star);
                model.spare.push(star);
            }
            Reply::ready()
        });
    }

    /// The free stars a supernova at this place reaches, each with the
    /// share of its force that gets there and the push it gives.
    fn struck(model: &Space, at: Point) -> Vec<(ActorHandle, f64, Point)> {
        model
            .swarm
            .near(at, BLAST)
            .iter()
            .filter_map(|(star, body)| match model.stars.get(star) {
                Some(Whereabouts::Free(handle)) => Some((handle.clone(), body.at)),
                _ => None,
            })
            .enumerate()
            .map(|(nth, (handle, there))| {
                let force = force(span(at, there));
                // Nearest first: the first few take the heat as well.
                let heat = if nth < TOUCHED { force } else { 0.0 };
                (handle, heat, shove(at, there, force))
            })
            .collect()
    }

    /// Passes a supernova on to the free stars that are near, keeps what
    /// a free star leaves behind as gas between the stars, and frees the
    /// number of a free star that stopped.
    fn scatter(&self, space: &mut ManagedActor<Idle, Space>) {
        let watch = self.watch.clone();
        space.mutate_on::<Burst>(move |actor, ctx| {
            watch.count();
            let burst = ctx.message().clone();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            model.swarm.remove(burst.star);
            // It may have been on its way to a cluster that it now never
            // joins.
            if let Some(Whereabouts::Bound(cluster)) = model.stars.remove(&burst.star) {
                if let Some(seat) = model.clusters.get_mut(&cluster) {
                    seat.members = seat.members.saturating_sub(1);
                }
            }
            model.spare.push(burst.star);
            let hit = Self::struck(model, burst.at);
            let mut matter = burst.matter;
            let mass = matter.mass();
            let parts = if hit.is_empty() {
                Vec::new()
            } else {
                let weights: Vec<f64> = hit.iter().map(|(_, force, _)| *force).collect();
                matter.take(mass * EJECTED).split(&weights)
            };
            model.medium.add(matter);
            Reply::pending(async move {
                let mut lost = Matter::default();
                for ((star, force, kick), matter) in hit.iter().zip(parts) {
                    let shock = Shock {
                        from: burst.star,
                        heat: burst.heat * force,
                        matter,
                        kick: *kick,
                        mass,
                    };
                    carry(star, shock, matter, &mut lost).await;
                }
                recover(Some(&me), lost).await;
            })
        });
        let watch = self.watch.clone();
        space.mutate_on::<Blast>(move |actor, ctx| {
            watch.count();
            let blast = *ctx.message();
            let model = &actor.model;
            let Some(seat) = model.clusters.get(&blast.cluster) else {
                return Reply::ready();
            };
            let place = turned(slot(blast.order), seat.angle);
            let at = (seat.body.at.0 + place.0, seat.body.at.1 + place.1);
            let hit = Self::struck(model, at);
            Reply::pending(async move {
                for (star, force, kick) in &hit {
                    // Its matter stays in the cluster. Out here it is
                    // only felt.
                    let shock = Shock {
                        from: blast.star,
                        heat: blast.heat * force,
                        matter: Matter::default(),
                        kick: *kick,
                        mass: 0.0,
                    };
                    tell(star, shock).await;
                }
            })
        });
        let watch = self.watch.clone();
        space.mutate_on::<Lost>(move |actor, ctx| {
            watch.count();
            let lost = ctx.message();
            let model = &mut actor.model;
            model.medium.add(lost.matter);
            // Its number is free, unless another star has it by now.
            let known = matches!(
                model.stars.get(&lost.star),
                Some(Whereabouts::Free(handle)) if handle.id() == lost.id
            );
            if known {
                model.stars.remove(&lost.star);
                model.swarm.remove(lost.star);
                model.spare.push(lost.star);
            }
            Reply::ready()
        });
        let watch = self.watch.clone();
        space.mutate_on::<Fallback>(move |actor, ctx| {
            watch.count();
            actor.model.medium.add(ctx.message().matter);
            Reply::ready()
        });
    }

    /// Looks now and then whether the gas between the stars has gathered
    /// into a new free star, somewhere in the sky.
    fn condense(&self, space: &mut ManagedActor<Idle, Space>) {
        let heavens = self.clone();
        space.mutate_on::<Condense>(move |actor, _| {
            heavens.watch.count();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            drop(me.send_after(Condense, model.laws.rain));
            let mass = model.medium.mass();
            if (mass - model.told).abs() > 0.05 {
                model.told = mass;
                heavens.watch.report(Sighting::Medium(mass));
            }
            // The more gas there is, the more stars form of it at once.
            let litter = steps(mass / SEED / 8.0, 8).clamp(1, LITTER);
            let mut born = Vec::new();
            for _ in 0..litter {
                if model.medium.mass() < SEED {
                    break;
                }
                let Some(star) = model.spare.pop() else {
                    break;
                };
                let life = model.lives.entry(star).or_default();
                *life = life.saturating_add(1);
                let life = *life;
                let rank = model.dice.roll();
                let lone = Lone {
                    star,
                    life,
                    at: (model.dice.roll() * model.wide, model.dice.roll()),
                    matter: model.medium.take(model.laws.appetite(rank)),
                    wide: model.wide,
                    seed: model.seed,
                    laws: model.laws,
                    space: me.clone(),
                    watch: heavens.watch.clone(),
                };
                let mut runtime = heavens.runtime.clone();
                let mut builder = runtime.new_actor_with_name::<Star>(format!("star-{star}"));
                lone.build(&mut builder);
                born.push(builder);
            }
            Reply::pending(async move {
                for star in born {
                    star.start().await;
                }
            })
        });
    }

    /// Answers the onlooker: passes heat on, says where a star is, takes
    /// new laws and opens its books.
    fn serve(&self, space: &mut ManagedActor<Idle, Space>) {
        let count = self.watch.clone();
        space.mutate_on::<Pour>(move |actor, ctx| {
            count.count();
            let Pour { stars, heat } = ctx.message();
            let heat = *heat;
            let model = &actor.model;
            let mail: Vec<(ActorHandle, Option<u32>)> = stars
                .iter()
                .filter_map(|star| match model.stars.get(star)? {
                    Whereabouts::Free(handle) => Some((handle.clone(), None)),
                    Whereabouts::Bound(cluster) => {
                        let handle = model.clusters.get(cluster)?.handle.clone()?;
                        Some((handle, Some(*star)))
                    }
                })
                .collect();
            Reply::pending(async move {
                for (to, relayed) in &mail {
                    match relayed {
                        Some(star) => tell(to, Relay { star: *star, heat }).await,
                        None => tell(to, Heat { heat }).await,
                    }
                }
            })
        });
        let count = self.watch.clone();
        space.mutate_on::<Find>(move |actor, ctx| {
            count.count();
            let model = &actor.model;
            let found = match model.stars.get(&ctx.message().0) {
                Some(Whereabouts::Free(handle)) => Found::Star(handle.clone()),
                Some(Whereabouts::Bound(cluster)) => model
                    .clusters
                    .get(cluster)
                    .and_then(|seat| seat.handle.clone())
                    .map_or(Found::Nobody, Found::Cluster),
                None => Found::Nobody,
            };
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(found).await })
        });
        let count = self.watch.clone();
        space.mutate_on::<Decree>(move |actor, ctx| {
            count.count();
            actor.model.laws = ctx.message().0;
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(Decreed).await })
        });
        let count = self.watch.clone();
        space.mutate_on::<Census>(move |actor, ctx| {
            count.count();
            let model = &actor.model;
            let free = model
                .stars
                .values()
                .filter(|star| matches!(star, Whereabouts::Free(_)))
                .count();
            let counted = Counted {
                medium: model.medium,
                free: u32::try_from(free).unwrap_or(u32::MAX),
                bound: u32::try_from(model.stars.len() - free).unwrap_or(u32::MAX),
                clusters: model
                    .clusters
                    .values()
                    .filter_map(|seat| seat.handle.clone())
                    .collect(),
            };
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(counted).await })
        });
    }
}

/// Starts space, then every star the sky begins with.
async fn begin(
    app: &mut ActorRuntime,
    dawn: &Dawn,
    laws: Laws,
    watch: &Watch,
) -> Result<ActorHandle, Trouble> {
    let heavens = Heavens {
        care: dawn.care,
        runtime: app.clone(),
        broker: app.broker(),
        watch: watch.clone(),
    };
    let mut space = app.new_actor_with_name::<Space>("space".to_owned());
    space.model.wide = dawn.wide;
    space.model.seed = dawn.seed;
    space.model.laws = laws;
    space.model.dice = Dice::new(u64::from(dawn.seed) ^ 0x5350_4143_4500_0000);
    heavens.track(&mut space);
    heavens.hear(&mut space);
    heavens.scatter(&mut space);
    heavens.condense(&mut space);
    heavens.serve(&mut space);
    space.after_start(move |actor| {
        drop(actor.handle().send_after(Condense, laws.rain));
        async {}
    });
    let space = space.start().await;

    let mut ranks = Dice::new(u64::from(dawn.seed) ^ 0x4441_574e_0000_0000);
    for (index, at) in dawn.stars.iter().enumerate() {
        let star = u32::try_from(index)?;
        let lone = Lone {
            star,
            life: 0,
            at: *at,
            matter: Matter::pristine(laws.appetite(ranks.roll())),
            wide: dawn.wide,
            seed: dawn.seed,
            laws,
            space: space.clone(),
            watch: watch.clone(),
        };
        let mut builder = app.new_actor_with_name::<Star>(format!("star-{star}"));
        lone.build(&mut builder);
        builder.start().await;
    }
    watch.report(Sighting::Ready(u32::try_from(dawn.stars.len())?));
    Ok(space)
}

/// Asks space and every cluster for their books and adds them up.
async fn audit(space: &ActorHandle) -> Result<Books, Trouble> {
    let counted = space.ask(Census).await?;
    let mut books = Books {
        medium: counted.medium,
        free: counted.free,
        bound: counted.bound,
        clusters: u32::try_from(counted.clusters.len())?,
        ..Books::default()
    };
    for cluster in &counted.clusters {
        // One that broke up since space counted has given its gas away.
        let Ok(ledger) = cluster.ask(Audit).await else {
            continue;
        };
        books.clouds.add(ledger.cloud);
        books.counted += ledger.stars;
    }
    Ok(books)
}

/// Finds a star, wherever it is now, and asks it to describe itself.
async fn inspect(space: &ActorHandle, star: u32) -> Result<Report, Trouble> {
    let found = match space.ask(Find(star)).await? {
        Found::Cluster(cluster) => cluster.ask(Find(star)).await?,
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
    let space = begin(&mut app, &dawn, laws, &watch).await?;
    let broker = app.broker();
    while let Some(order) = orders.recv().await {
        match order {
            Order::Heat(stars, heat) => tell(&space, Pour { stars, heat }).await,
            Order::Decree(laws) => {
                // Space hears first, because it tells the laws to every
                // star and cluster that starts from now on.
                space.ask(Decree(laws)).await?;
                broker.broadcast(Decree(laws)).await;
                // The next order finds the new laws in force everywhere.
                broker.ask(FlushBroadcasts).await?;
            }
            Order::Inspect(star) => {
                reports.send(inspect(&space, star).await?).ok();
            }
            Order::Audit => {
                reports.send(Report::Books(audit(&space).await?)).ok();
            }
        }
    }
    app.shutdown_all().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Sighting;

    #[test]
    fn a_packed_sighting_keeps_its_kind_apart_from_what_it_is_about() {
        assert_eq!(Sighting::Burst(4262).packed(1.0), [0x3000_10a6, 0, 0, 0]);
        assert_eq!(Sighting::Faded(1).packed(1.0), [0x4000_0001, 0, 0, 0]);
        assert_eq!(
            Sighting::Formed { star: 7, life: 3 }.packed(1.0),
            [0x7000_0007, 3, 0, 0]
        );
        let enrolled = Sighting::Enrolled {
            star: 7,
            cluster: 2,
            order: 5,
            turn: 9,
        };
        assert_eq!(enrolled.packed(1.0), [0x6000_0007, 2, 5, 9]);
        let thrown = Sighting::Thrown {
            star: 7,
            cluster: 2,
        };
        assert_eq!(thrown.packed(1.0), [0xb000_0007, 2, 0, 0]);
        assert_eq!(Sighting::Ready(4263).packed(1.0), [0xa000_10a7, 0, 0, 0]);
        // A number too large for its field cannot change the kind.
        assert_eq!(Sighting::Burst(u32::MAX).packed(1.0)[0] >> 28, 3);
    }

    #[test]
    fn a_packed_star_tells_its_place_its_drift_and_its_looks() {
        let seen = Sighting::Seen {
            star: 9,
            at: (1.6, 0.0),
            speed: (-0.25, 0.25),
            heat: 1.0,
            warmth: 0.4,
            mass: 1.0,
        };
        // The right edge of a sky 1.6 wide, drifting up and left as fast
        // as the field holds. A mass of one is half of what its field
        // holds.
        assert_eq!(
            seen.packed(1.6),
            [0x1000_0009, 0x0000_ffff, 0xffff_0000, 0x0080_66ff]
        );
        // A star that leans all the way left and not at all up or down.
        let shone = Sighting::Shone {
            star: 9,
            heat: 0.0,
            warmth: 0.0,
            mass: 9.0,
            lean: (-1.0, 0.0),
        };
        assert_eq!(
            shone.packed(1.6),
            [0x2000_0009, 0, 0x8000_0000, 0x00ff_0000]
        );
        let founded = Sighting::Founded {
            cluster: 3,
            at: (0.8, 1.0),
        };
        assert_eq!(founded.packed(1.6), [0x5000_0003, 0xffff_8000, 0, 0]);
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
            weighed.packed(1.0),
            [0x8000_0005, 0x0100_0280, 0x00ff_0028, 0]
        );
        assert_eq!(
            Sighting::Medium(1.5).packed(1.0),
            [0x9000_0000, 0x180, 0, 0]
        );
    }

    #[test]
    fn a_packed_cluster_tells_its_place_its_drift_and_its_turn() {
        let moved = Sighting::Moved {
            cluster: 9,
            at: (1.0, 1.0),
            speed: (0.25, -0.25),
            // A quarter turn past a whole one, turning backwards as fast
            // as a page can be told.
            angle: core::f64::consts::TAU * 1.25,
            spin: -2.0,
        };
        let [who, place, speed, turn] = moved.packed(2.0);
        assert_eq!((who, place, speed), (0xc000_0009, 0xffff_8000, 0x0000_ffff));
        assert_eq!(turn >> 16, 0);
        assert!((turn & 0xffff).abs_diff(0x3fff) <= 1);
        let still = Sighting::Moved {
            cluster: 9,
            at: (0.0, 0.0),
            speed: (0.0, 0.0),
            angle: 0.0,
            spin: 0.0,
        };
        assert_eq!(still.packed(2.0)[2], 0x8000_8000);
        assert_eq!(still.packed(2.0)[3], 0x8000_0000);
        assert_eq!(Sighting::Dissolved(9).packed(2.0), [0xd000_0009, 0, 0, 0]);
    }
}

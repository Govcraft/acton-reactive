//! What the actors tell whoever is looking, and what they are asked.

use super::abroad::Letter;
use crate::flight::Feeler;
use crate::matter::Matter;
use crate::patch::{Borders, Patch};
use crate::space::{Care, Extent, Point};
use crate::stellar::{level, steps, Kind, Laws, Light};
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Something that happened in the sky, for whoever is looking.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sighting {
    /// So many stars have started. None of them shines before all have.
    Waiting(u32),
    /// A star says which way it takes and how it looks.
    Seen {
        /// The star.
        star: u32,
        /// The way it takes from here until it says so again.
        path: Feeler,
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
    /// A star took in another, and the energy of that lit it up.
    Flared {
        /// The star the two are now.
        star: u32,
        /// How hard they hit each other, from 0 to 1.
        impact: f64,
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
    /// Seven words for a page that draws this sky. The kind is in the top
    /// four bits of the first, above what it is about.
    pub fn packed(self, sky: Extent) -> [u32; 7] {
        const WHO: u32 = 0x00ff_ffff;
        // The root of a mass is sent, up to that of this many suns, so
        // that both a light star and a heavy singularity can be told.
        const MOST: f64 = 100.0;
        let place = |at: Point| {
            let share = |part: f64, whole: f64| steps(part / whole.max(1e-9) * 65535.0, 16);
            share(at.0, sky.wide) | share(at.1, sky.tall) << 16
        };
        // From minus to plus one height of the sky a second.
        let moves = |speed: Point| {
            let share = |part: f64| steps(f64::midpoint(part, 1.0) * 65535.0, 16);
            share(speed.0) | share(speed.1) << 16
        };
        // What it is made of, and the root of how much there is.
        let gas = |matter: Matter| {
            let mass = matter.mass();
            let share = |part: f64| level(part / mass.max(1e-9));
            share(matter.hydrogen) | share(matter.helium) << 8 | level((mass / MOST).sqrt()) << 16
        };
        let [first, second, third, fourth] = match self {
            Self::Seen {
                star,
                path,
                light,
                mass,
                kind,
                swell,
            } => [
                1 << 28 | star & WHO,
                place(path.at),
                moves(path.speed),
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
            Self::Flared { star, impact } => [star & WHO, level(impact), 0, 0],
            Self::Merged { star, into } => [14 << 28 | star & WHO, into, 0, 0],
        };
        // Where its way ends, how fast it is there, and after how many of
        // the 8,192 parts of a second.
        let [to, then, lasts] = if let Self::Seen { path, .. } = self {
            [
                place(path.to),
                moves(path.then),
                steps(path.lasts * 8192.0, 16),
            ]
        } else {
            [0; 3]
        };
        [first, second, third, fourth, to, then, lasts]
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
/// less than that, because a star goes on straight until it beats.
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

    pub fn report(&self, sighting: Sighting) {
        // An onlooker that has left is no reason to stop shining.
        self.sightings.send(sighting).ok();
    }

    pub fn count(&self) {
        self.counts.handled.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts a beat that came so long after it was due.
    pub fn beaten(&self, behind: Duration) {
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
    /// The part of it that is looked after here.
    pub patch: Patch,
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
    /// Hand over what another host wrote.
    Deliver(Letter),
    /// Move the borders of the patches.
    Divide(Borders),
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
    /// How often it has looked where to go.
    pub beats: u32,
    /// How many supernovae have hit it.
    pub shocks: u32,
    /// How many of the bodies around it it follows each by itself.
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

#[cfg(test)]
mod tests {
    use super::{
        Duration, Extent, Feeler, Kind, Light, Matter, Punctuality, Sighting, Watch, LATE,
    };

    /// A sky one unit high.
    const fn wide(wide: f64) -> Extent {
        Extent { wide, tall: 1.0 }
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
            [0x3000_10a6, 0x011a_3366, 1, 0, 0, 0, 0]
        );
        assert_eq!(
            Sighting::Faded(1).packed(Extent::default()),
            [0x4000_0001, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            Sighting::Formed { star: 7, life: 3 }.packed(Extent::default()),
            [0x7000_0007, 3, 0, 0, 0, 0, 0]
        );
        let enrolled = Sighting::Enrolled {
            star: 7,
            cluster: 2,
            turn: 9,
        };
        assert_eq!(
            enrolled.packed(Extent::default()),
            [0x6000_0007, 2, 9, 0, 0, 0, 0]
        );
        let thrown = Sighting::Thrown {
            star: 7,
            cluster: 2,
        };
        assert_eq!(
            thrown.packed(Extent::default()),
            [0xb000_0007, 2, 0, 0, 0, 0, 0]
        );
        let flared = Sighting::Flared {
            star: 7,
            impact: 1.0,
        };
        assert_eq!(flared.packed(Extent::default()), [7, 255, 0, 0, 0, 0, 0]);
        let merged = Sighting::Merged { star: 7, into: 4 };
        assert_eq!(
            merged.packed(Extent::default()),
            [0xe000_0007, 4, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            Sighting::Ready(4263).packed(Extent::default()),
            [0xa000_10a7, 0, 0, 0, 0, 0, 0]
        );
        // A number too large for its field cannot change the kind.
        assert_eq!(burst(u32::MAX).packed(Extent::default())[0] >> 28, 3);
    }

    #[test]
    fn a_packed_star_tells_its_place_its_speed_and_its_looks() {
        let seen = Sighting::Seen {
            star: 9,
            path: Feeler {
                at: (1.6, 0.0),
                speed: (-1.0, 1.0),
                to: (0.0, 1.0),
                then: (1.0, -1.0),
                lasts: 0.5,
            },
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
        // the field holds. The root of 25 is half that of the most. In half
        // a second it is in the corner across, and goes back as fast.
        assert_eq!(
            seen.packed(wide(1.6)),
            [
                0x1000_0009,
                0x0000_ffff,
                0xffff_0000,
                0x0180_66ff,
                0xffff_0000,
                0x0000_ffff,
                0x1000
            ]
        );
        // A singularity tells its mass to a sixteenth of a sun.
        let hole = Sighting::Seen {
            star: 9,
            path: Feeler::default(),
            light: Light::default(),
            mass: 412.5,
            kind: Kind::Hole,
            swell: 0.0,
        };
        assert_eq!(hole.packed(wide(1.6))[3], 0x03ff_19c8);
        // A red giant tells how far it has swollen, above what it is.
        let giant = Sighting::Seen {
            star: 9,
            path: Feeler::default(),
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
            [0x5000_0003, 0xffff_8000, 0, 0, 0, 0, 0]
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
            [0x8000_0005, 0x0040_00a0, 0x00ff_0028, 0, 0, 0, 0]
        );
        assert_eq!(
            Sighting::Medium(1.5).packed(Extent::default()),
            [0x9000_0000, 0x180, 0, 0, 0, 0, 0]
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
            [0xc000_0009, 0xffff_8000, 0x8000, 0, 0, 0, 0]
        );
        assert_eq!(
            Sighting::Dissolved(9).packed(wide(2.0)),
            [0xd000_0009, 0, 0, 0, 0, 0, 0]
        );
    }
}

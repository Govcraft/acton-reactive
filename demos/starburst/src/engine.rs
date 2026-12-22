//! The actors behind the sky.
//!
//! Every star is a [`Star`] actor. A [`Cluster`] supervises its stars,
//! holds the gas they form from and keeps count of their mass. A [`Core`]
//! supervises the clusters of its galaxy, totals their counts and listens
//! for supernovae. A restarted star is a new actor with a new handle, so
//! one [`Atlas`] tracks which handle is which star and introduces
//! neighbours to each other.
//!
//! Matter only ever moves. A star hands it to a neighbour in a message,
//! and whatever a message could not deliver, or a star still held when it
//! stopped, falls back into the cluster's cloud.

use crate::dice::Dice;
use crate::matter::Matter;
use crate::sky::{Care, Sky, GALAXIES};
use crate::stellar::{
    critical, faded, lean, level, overloaded, steps, sweep, temperature, tug, Laws, CALM, CROSSING,
    EJECTED, FLARE, FORGED, FUSED, GAS, MEMORY, RAIN,
};
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use acton_reactive::runtime::time::Instant;
use std::collections::BTreeMap;
use std::error::Error;
use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Why the sky stopped.
pub type Trouble = Box<dyn Error + Send + Sync>;

/// Something an onlooker can see happen in the sky.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sighting {
    /// A star formed here, for the first time or again, and has gathered
    /// its matter. `life` counts the stars that were here before it.
    Formed {
        /// The star.
        star: u32,
        /// How many stars were in this place before it.
        life: u32,
    },
    /// How a star looks now.
    Shone {
        /// The star.
        star: u32,
        /// Its heat, as a share of the limit.
        heat: f64,
        /// Its surface temperature, which gives it its colour.
        warmth: f64,
        /// Its mass.
        mass: f64,
        /// How far it leans towards its heavier neighbours, and which way.
        lean: (f64, f64),
    },
    /// This star went supernova.
    Burst(u32),
    /// The star in this place stopped, with or without a supernova.
    Faded(u32),
    /// What a cluster counts: the mass of its stars, and the mass of its
    /// cloud with the share of heavy elements in it.
    Weighed {
        /// The cluster.
        cluster: u32,
        /// The mass of its stars, as they last reported it.
        stars: f64,
        /// The mass of its cloud.
        cloud: f64,
        /// The share of the cloud that is heavier than helium.
        metals: f64,
    },
    /// What a galaxy core totals from its clusters.
    Massed {
        /// The galaxy.
        galaxy: u32,
        /// The mass of all its stars.
        stars: f64,
        /// The mass of all its clouds.
        cloud: f64,
    },
    /// The core of this galaxy flared.
    Flared(u32),
    /// Every place has had its first star. Carries their number.
    Ready(u32),
}

impl Sighting {
    /// Two words for a page. The kind is in the top four bits of the
    /// first, above what it is about.
    pub fn packed(self) -> [u32; 2] {
        const WHO: u32 = 0x000f_ffff;
        let signed = |part: f64| level(f64::midpoint(part, 1.0));
        match self {
            Self::Formed { star, life } => [1 << 28 | star & WHO, life],
            Self::Shone {
                star,
                heat,
                warmth,
                mass,
                lean,
            } => [
                2 << 28 | level(mass / 2.0) << 20 | star & WHO,
                level(heat) | level(warmth) << 8 | signed(lean.0) << 16 | signed(lean.1) << 24,
            ],
            Self::Burst(star) => [3 << 28 | star & WHO, 0],
            Self::Faded(star) => [4 << 28 | star & WHO, 0],
            Self::Weighed {
                cluster,
                stars,
                cloud,
                metals,
            } => [
                5 << 28 | level(metals) << 20 | cluster & WHO,
                steps(stars * 512.0, 16) | steps(cloud * 512.0, 16) << 16,
            ],
            Self::Massed {
                galaxy,
                stars,
                cloud,
            } => [
                6 << 28 | galaxy & WHO,
                steps(stars * 16.0, 16) | steps(cloud * 16.0, 16) << 16,
            ],
            Self::Flared(galaxy) => [7 << 28 | galaxy & WHO, 0],
            Self::Ready(count) => [8 << 28 | count & WHO, 0],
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

/// Something the onlooker asks of the sky.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// Pour this much heat into each of these stars.
    Heat(Vec<u32>, f64),
    /// Make the core of this galaxy flare now.
    Flare(u32),
    /// Change the laws for every star.
    Decree(Laws),
    /// Ask this star to describe itself.
    Inspect(u32),
    /// Ask every cluster for its books and add them up.
    Audit,
}

/// An answer to an [`Order`].
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    /// A star's answer to [`Order::Inspect`].
    Portrait(Portrait),
    /// The sum of every cluster's answer to [`Order::Audit`].
    Books(Books),
}

/// A star's description of itself.
#[acton_message]
#[derive(PartialEq)]
pub struct Portrait {
    /// The star.
    pub star: u32,
    /// How many stars were in this place before it.
    pub life: u32,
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
    /// How many neighbours it has been introduced to.
    pub neighbours: u32,
    /// Its full actor name.
    pub name: String,
}

/// What a cluster counts.
#[acton_message]
#[derive(Copy, Default, PartialEq)]
pub struct Books {
    /// The gas no star holds.
    pub cloud: Matter,
    /// The mass of the stars, as they last reported it.
    pub stars: f64,
}

/// What a star knows of a neighbour.
#[derive(Clone, Debug, Default)]
struct Peer {
    // Nobody is there until the atlas says so.
    handle: Option<ActorHandle>,
    // Its mass, as its last light told.
    mass: f64,
    // The way to it, in grains.
    reach: (f64, f64),
}

#[acton_actor]
struct Star {
    id: u32,
    life: u32,
    galaxy: u32,
    // Its distance from the core of its galaxy.
    radius: f64,
    laws: Laws,
    dice: Dice,
    // Its lifelong pace, from -1 for the quickest to 1 for the slowest.
    pace: f64,
    // Its rank among newborns, which sets the mass it tries to gather.
    rank: f64,
    matter: Matter,
    heat: f64,
    heated_at: Option<Instant>,
    peers: BTreeMap<u32, Peer>,
    cluster: Option<ActorHandle>,
    // It has gathered its matter and burns.
    lit: bool,
    // It has reached the limit and its supernova is on its way.
    fuse: bool,
    // It has exploded and is about to stop.
    doomed: bool,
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
        Sighting::Shone {
            star: self.id,
            heat: self.heat,
            warmth: self.warmth(),
            mass: self.matter.mass(),
            lean: lean(self.peers.values().map(|peer| (peer.mass, peer.reach))),
        }
    }

    /// The neighbours that are there, with how hard each pulls.
    fn pulls(&self) -> Vec<(ActorHandle, f64)> {
        self.peers
            .values()
            .filter_map(|peer| Some((peer.handle.clone()?, tug(peer.mass, peer.reach))))
            .collect()
    }
}

/// A star's own timer: time to burn and shine.
#[acton_message]
struct Beat;

/// The light of a neighbour, which also tells its mass.
#[acton_message]
struct Shine {
    from: u32,
    heat: f64,
    mass: f64,
}

/// Matter a neighbour shed.
#[acton_message]
struct Wind {
    matter: Matter,
}

/// The supernova of a neighbour: its heat and a share of its matter.
#[acton_message]
struct Shock {
    from: u32,
    heat: f64,
    matter: Matter,
}

/// Heat from outside: the onlooker's, or a flare that has arrived.
#[acton_message]
struct Heat {
    heat: f64,
}

/// A star's own fuse ran out.
#[acton_message]
struct Blow;

/// A star went supernova. Every core hears it from the broker.
#[acton_message]
struct Supernova {
    galaxy: u32,
}

/// A core flared. Every star hears it from the broker.
#[acton_message]
struct Flare {
    galaxy: u32,
}

/// The onlooker wants this core to flare now.
#[acton_message]
struct Ignite;

#[acton_message]
struct Describe;

impl Request for Describe {
    type Response = Portrait;
}

/// The atlas's first words to a star.
#[acton_message]
struct Welcome {
    laws: Laws,
    neighbours: Vec<(u32, ActorHandle)>,
}

/// A star formed next door.
#[acton_message]
struct Neighbour {
    star: u32,
    handle: ActorHandle,
}

/// A star started and tells the atlas its handle.
#[acton_message]
struct Arrived {
    star: u32,
    handle: ActorHandle,
}

/// New laws. The atlas is asked first, then every star hears them from
/// the broker.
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

#[acton_message]
struct Find(u32);

#[acton_message]
struct Found(Option<ActorHandle>);

impl Request for Find {
    type Response = Found;
}

/// A newborn star asks its cluster for matter.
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

/// A cluster tells its core its counts.
#[acton_message]
struct Weight {
    cluster: u32,
    books: Books,
}

#[acton_message]
struct Audit;

impl Request for Audit {
    type Response = Books;
}

/// A cluster's own timer: time for gas to fall onto its stars.
#[acton_message]
struct Rain;

#[acton_actor]
struct Cluster {
    id: u32,
    cloud: Matter,
    // The mass of each star, as it last reported it.
    stars: BTreeMap<u32, f64>,
    // Where each star's matter goes. A handle outlives its star.
    handles: BTreeMap<u32, ActorHandle>,
    core: Option<ActorHandle>,
    // What the onlooker and the core last heard.
    told: Books,
}

impl Cluster {
    fn books(&self) -> Books {
        Books {
            cloud: self.cloud,
            stars: self.stars.values().sum(),
        }
    }
}

#[acton_actor]
struct Core {
    galaxy: u32,
    stars: u32,
    clusters: BTreeMap<u32, Books>,
    // Supernovae heard of lately, fading with time.
    recent: f64,
    heard_at: Option<Instant>,
    flared_at: Option<Instant>,
    told: f64,
}

#[acton_actor]
struct Atlas {
    sky: Arc<Sky>,
    laws: Laws,
    stars: BTreeMap<u32, ActorHandle>,
    ready: bool,
}

/// A new star forms this long after the old one stopped. The limit is far
/// above what a sky can do, so no cluster gives up.
const PATIENCE: RestartLimiterConfig = RestartLimiterConfig {
    enabled: true,
    max_restarts: 1_000_000,
    window_secs: 1,
    initial_backoff_ms: 700,
    max_backoff_ms: 700,
    backoff_multiplier: 1.0,
};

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

/// Gives matter that reached nobody to the cluster's cloud.
async fn recover(cluster: Option<&ActorHandle>, lost: Matter) {
    if let (Some(cluster), true) = (cluster, lost.mass() > 0.0) {
        let fallback = Fallback {
            star: None,
            matter: lost,
        };
        tell(cluster, fallback).await;
    }
}

/// Lights the fuse of a star that has reached the limit.
fn kindle(actor: &mut ManagedActor<Started, Star>) {
    let model = &mut actor.model;
    if !model.lit || model.fuse || !overloaded(model.heat) {
        return;
    }
    model.fuse = true;
    let wait = model.laws.fuse_of(&mut model.dice);
    // The timer keeps running when its handle is dropped.
    drop(actor.handle().send_after(Blow, wait));
}

/// Where a star is and whom it talks to. One for each place in the sky.
#[derive(Clone, Debug)]
struct Site {
    star: u32,
    seed: u32,
    sky: Arc<Sky>,
    atlas: ActorHandle,
    cluster: ActorHandle,
    broker: BrokerRef,
    watch: Watch,
}

impl Site {
    /// How to build the star of this place, each time its cluster forms
    /// one.
    fn blueprint(self) -> impl Fn(&mut ManagedActor<Idle, Star>) + Send + Sync + 'static {
        let lives = AtomicU32::new(0);
        move |star| {
            let life = lives.fetch_add(1, Ordering::Relaxed);
            let (place, sky) = (self.star, &self.sky);
            let lineage = u64::from(self.seed) << 32 | u64::from(place);
            let mut dice = Dice::new(lineage.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ u64::from(life));
            let model = &mut star.model;
            model.id = place;
            model.life = life;
            model.galaxy = sky.galaxy_of(sky.cluster_of(place));
            model.radius = sky.radius(place);
            model.pace = dice.swing();
            model.rank = dice.roll();
            model.dice = dice;
            model.cluster = Some(self.cluster.clone());
            model.peers = sky
                .neighbours(place)
                .iter()
                .map(|other| {
                    let reach = sky.reach(place, *other);
                    (
                        *other,
                        Peer {
                            reach,
                            ..Peer::default()
                        },
                    )
                })
                .collect();

            self.announce(star);
            self.settle(star);
            self.burn(star);
            self.receive(star);
            self.explode(star);
            self.attend(star);
        }
    }

    /// Tells the atlas the handle of a star that started. A star that
    /// stopped gives what it still held back to its cluster.
    fn announce(&self, star: &mut ManagedActor<Idle, Star>) {
        let (place, atlas) = (self.star, self.atlas.clone());
        star.after_start(move |actor| {
            let (me, atlas) = (actor.handle().clone(), atlas.clone());
            async move {
                // Subscribing before announcing means the broker hears of
                // this star before any decree that follows its welcome.
                me.subscribe::<Decree>().await;
                me.subscribe::<Flare>().await;
                let arrived = Arrived {
                    star: place,
                    handle: me.clone(),
                };
                tell(&atlas, arrived).await;
            }
        });
        let (watch, cluster) = (self.watch.clone(), self.cluster.clone());
        star.after_stop(move |actor| {
            // The mailbox is empty by now, so this is everything.
            let fallback = Fallback {
                star: Some(place),
                matter: actor.model.matter,
            };
            watch.report(Sighting::Faded(place));
            let cluster = cluster.clone();
            async move { tell(&cluster, fallback).await }
        });
    }

    /// Learns the laws and the neighbours from the atlas, then gathers
    /// matter from the cluster and starts to burn.
    fn settle(&self, star: &mut ManagedActor<Idle, Star>) {
        let watch = self.watch.clone();
        star.mutate_on::<Welcome>(move |actor, ctx| {
            watch.count();
            let welcome = ctx.message();
            let model = &mut actor.model;
            model.laws = welcome.laws;
            for (other, handle) in &welcome.neighbours {
                if let Some(peer) = model.peers.get_mut(other) {
                    peer.handle = Some(handle.clone());
                }
            }
            let gather = Gather {
                star: model.id,
                mass: model.laws.appetite(model.rank),
                handle: actor.handle().clone(),
            };
            let cluster = actor.model.cluster.clone();
            Reply::pending(async move {
                if let Some(cluster) = cluster {
                    tell(&cluster, gather).await;
                }
            })
        });
        let watch = self.watch.clone();
        star.mutate_on::<Neighbour>(move |actor, ctx| {
            watch.count();
            let neighbour = ctx.message();
            if let Some(peer) = actor.model.peers.get_mut(&neighbour.star) {
                // The star that was there is gone, and its mass with it.
                peer.handle = Some(neighbour.handle.clone());
                peer.mass = 0.0;
            }
            Reply::ready()
        });
        let watch = self.watch.clone();
        star.mutate_on::<Gathered>(move |actor, ctx| {
            watch.count();
            let model = &mut actor.model;
            model.matter.add(ctx.message().0);
            model.told = model.matter.mass();
            // A newborn is not yet as hot as it will get.
            model.heat = 0.3 * model.matter.mass();
            model.heated_at = Some(Instant::now());
            model.lit = true;
            watch.report(Sighting::Formed {
                star: model.id,
                life: model.life,
            });
            watch.report(model.looks());
            let first = model.laws.beat_of(model.pace).mul_f64(model.dice.roll());
            drop(actor.handle().send_after(Beat, first));
            Reply::ready()
        });
    }

    /// On each beat a star burns, shines on its neighbours and, when it
    /// is hot, sheds matter to them.
    fn burn(&self, star: &mut ManagedActor<Idle, Star>) {
        let watch = self.watch.clone();
        star.mutate_on::<Beat>(move |actor, _| {
            watch.count();
            let model = &mut actor.model;
            if model.doomed {
                return Reply::ready();
            }
            let mass = model.matter.mass();
            model.warm(model.laws.burn(mass), Instant::now());
            model.matter.fuse(FUSED);
            model.beats = model.beats.saturating_add(1);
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
                let weights: Vec<f64> = pulls.iter().map(|(_, pull)| *pull).collect();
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
            watch.report(model.looks());
            let (cluster, next) = (model.cluster.clone(), model.laws.beat_of(model.pace));
            kindle(actor);
            drop(actor.handle().send_after(Beat, next));
            Reply::pending(async move {
                let mut lost = Matter::default();
                for (index, (peer, _)) in pulls.iter().enumerate() {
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
        });
    }

    /// Takes in what the neighbours and the onlooker send.
    fn receive(&self, star: &mut ManagedActor<Idle, Star>) {
        let watch = self.watch.clone();
        star.mutate_on::<Shine>(move |actor, ctx| {
            watch.count();
            let shine = ctx.message();
            let model = &mut actor.model;
            if let Some(peer) = model.peers.get_mut(&shine.from) {
                peer.mass = shine.mass;
            }
            if model.lit && !model.doomed {
                model.warm(shine.heat, Instant::now());
                kindle(actor);
            }
            Reply::ready()
        });
        let watch = self.watch.clone();
        star.mutate_on::<Wind>(move |actor, ctx| {
            watch.count();
            // Matter is kept even by a star that is about to stop. It
            // hands everything back when it does.
            actor.model.matter.add(ctx.message().matter);
            Reply::ready()
        });
        let watch = self.watch.clone();
        star.mutate_on::<Shock>(move |actor, ctx| {
            watch.count();
            let shock = ctx.message();
            let model = &mut actor.model;
            model.matter.add(shock.matter);
            if let Some(peer) = model.peers.get_mut(&shock.from) {
                peer.mass = 0.0;
            }
            if model.lit && !model.doomed {
                model.shocks = model.shocks.saturating_add(1);
                model.warm(shock.heat, Instant::now());
                watch.report(model.looks());
                kindle(actor);
            }
            Reply::ready()
        });
        let watch = self.watch.clone();
        star.mutate_on::<Heat>(move |actor, ctx| {
            watch.count();
            let model = &mut actor.model;
            if model.lit && !model.doomed {
                model.warm(ctx.message().heat, Instant::now());
                watch.report(model.looks());
                kindle(actor);
            }
            Reply::ready()
        });
    }

    /// When its fuse runs out a star goes supernova: it forges heavy
    /// elements, throws most of itself at its neighbours and stops.
    fn explode(&self, star: &mut ManagedActor<Idle, Star>) {
        let (watch, broker) = (self.watch.clone(), self.broker.clone());
        star.mutate_on::<Blow>(move |actor, _| {
            watch.count();
            let model = &mut actor.model;
            if model.doomed {
                return Reply::ready();
            }
            model.doomed = true;
            let mass = model.matter.mass();
            let pulls = model.pulls();
            model.matter.forge(FORGED);
            let parts = if pulls.is_empty() {
                Vec::new()
            } else {
                // The blast goes every way, and a little more towards
                // whoever pulls hardest.
                let weights: Vec<f64> = pulls.iter().map(|(_, pull)| 0.25 + pull).collect();
                model.matter.take(mass * EJECTED).split(&weights)
            };
            let (from, galaxy, heat) = (model.id, model.galaxy, model.laws.blast(mass));
            watch.report(Sighting::Burst(from));
            let (cluster, broker) = (model.cluster.clone(), broker.clone());
            let me = actor.handle().clone();
            Reply::pending(async move {
                let mut lost = Matter::default();
                for ((peer, _), matter) in pulls.iter().zip(parts) {
                    let shock = Shock { from, heat, matter };
                    carry(peer, shock, matter, &mut lost).await;
                }
                recover(cluster.as_ref(), lost).await;
                broker.broadcast(Supernova { galaxy }).await;
                // The cluster forms a new star once this one has stopped.
                tell(&me, SystemSignal::Terminate).await;
            })
        });
    }

    /// Follows new laws, feels a flare of its galaxy's core once it has
    /// crossed the distance, and describes itself when asked.
    fn attend(&self, star: &mut ManagedActor<Idle, Star>) {
        let watch = self.watch.clone();
        star.mutate_on::<Decree>(move |actor, ctx| {
            watch.count();
            actor.model.laws = ctx.message().0;
            Reply::ready()
        });
        let watch = self.watch.clone();
        star.mutate_on::<Flare>(move |actor, ctx| {
            watch.count();
            let model = &actor.model;
            if ctx.message().galaxy == model.galaxy && model.lit && !model.doomed {
                let wait = CROSSING.mul_f64(model.radius.min(1.5));
                drop(actor.handle().send_after(Heat { heat: FLARE }, wait));
            }
            Reply::ready()
        });
        let watch = self.watch.clone();
        star.mutate_on::<Describe>(move |actor, ctx| {
            watch.count();
            let model = &mut actor.model;
            if model.lit {
                model.warm(0.0, Instant::now());
            }
            let portrait = Portrait {
                star: model.id,
                life: model.life,
                matter: model.matter,
                heat: model.heat,
                warmth: model.warmth(),
                blast: model.laws.blast(model.matter.mass()),
                beats: model.beats,
                shocks: model.shocks,
                neighbours: u32::try_from(model.pulls().len()).unwrap_or(u32::MAX),
                name: actor.handle().id().to_string(),
            };
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(portrait).await })
        });
    }
}

/// Tells the onlooker and the core of a change that is large enough to
/// see.
fn tally(
    actor: &mut ManagedActor<Started, Cluster>,
    watch: &Watch,
) -> Option<(ActorHandle, Weight)> {
    let model = &mut actor.model;
    let books = model.books();
    let moved = (books.stars - model.told.stars).abs()
        + (books.cloud.mass() - model.told.cloud.mass()).abs();
    if moved < 0.02 {
        return None;
    }
    model.told = books;
    watch.report(Sighting::Weighed {
        cluster: model.id,
        stars: books.stars,
        cloud: books.cloud.mass(),
        metals: books.cloud.metal_share(),
    });
    let weight = Weight {
        cluster: model.id,
        books,
    };
    Some((model.core.clone()?, weight))
}

async fn pass(weight: Option<(ActorHandle, Weight)>) {
    if let Some((core, weight)) = weight {
        tell(&core, weight).await;
    }
}

/// How to build a cluster: it hands gas to newborn stars, takes back
/// what falls back and keeps count of both.
fn cluster(
    cluster: u32,
    crowd: u32,
    rain: Duration,
    core: ActorHandle,
    watch: Watch,
) -> impl Fn(&mut ManagedActor<Idle, Cluster>) + Send + Sync + 'static {
    move |actor| {
        actor.model.id = cluster;
        actor.model.cloud = Matter::pristine(f64::from(crowd) * GAS);
        actor.model.core = Some(core.clone());

        let report = watch.clone();
        actor.mutate_on::<Gather>(move |actor, ctx| {
            report.count();
            let Gather { star, mass, handle } = ctx.message().clone();
            let matter = actor.model.cloud.take(mass);
            actor.model.stars.insert(star, matter.mass());
            actor.model.handles.insert(star, handle.clone());
            let weight = tally(actor, &report);
            let me = actor.handle().clone();
            Reply::pending(async move {
                let mut lost = Matter::default();
                carry(&handle, Gathered(matter), matter, &mut lost).await;
                // The star stopped before its matter got there.
                recover(Some(&me), lost).await;
                pass(weight).await;
            })
        });
        let report = watch.clone();
        actor.mutate_on::<Fallback>(move |actor, ctx| {
            report.count();
            let fallback = ctx.message();
            actor.model.cloud.add(fallback.matter);
            if let Some(star) = fallback.star {
                actor.model.stars.insert(star, 0.0);
            }
            Reply::pending(pass(tally(actor, &report)))
        });
        let report = watch.clone();
        actor.mutate_on::<Weigh>(move |actor, ctx| {
            report.count();
            let weigh = ctx.message();
            actor.model.stars.insert(weigh.star, weigh.mass);
            Reply::pending(pass(tally(actor, &report)))
        });
        let report = watch.clone();
        actor.mutate_on::<Rain>(move |actor, _| {
            report.count();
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
            let weight = tally(actor, &report);
            let me = actor.handle().clone();
            drop(me.send_after(Rain, rain));
            Reply::pending(async move {
                let mut lost = Matter::default();
                for (star, matter) in reached.iter().zip(parts) {
                    carry(star, Wind { matter }, matter, &mut lost).await;
                }
                recover(Some(&me), lost).await;
                pass(weight).await;
            })
        });
        // Clusters do not all rain at the same moment.
        let first = rain.mul_f64(Dice::new(u64::from(cluster)).roll());
        actor.after_start(move |actor| {
            drop(actor.handle().send_after(Rain, first));
            async {}
        });
        let report = watch.clone();
        actor.mutate_on::<Audit>(move |actor, ctx| {
            report.count();
            let (books, reply) = (actor.model.books(), ctx.reply_envelope());
            Reply::pending(async move { reply.send(books).await })
        });
    }
}

/// Makes a core flare: every star of its galaxy hears of it.
fn flare(
    actor: &mut ManagedActor<Started, Core>,
    watch: &Watch,
    broker: &BrokerRef,
) -> impl Future<Output = ()> + Send + 'static {
    let model = &mut actor.model;
    model.flared_at = Some(Instant::now());
    model.recent = 0.0;
    let galaxy = model.galaxy;
    watch.report(Sighting::Flared(galaxy));
    let broker = broker.clone();
    async move { broker.broadcast(Flare { galaxy }).await }
}

/// Starts the core of a galaxy. It totals what its clusters count and
/// flares when supernovae come too close together.
async fn core(app: &mut ActorRuntime, galaxy: u32, stars: u32, watch: &Watch) -> ActorHandle {
    let name = ["spiral", "ring", "swarm"]
        .get(usize::try_from(galaxy).unwrap_or(usize::MAX))
        .map_or_else(|| "galaxy".to_owned(), |name| (*name).to_owned());
    let mut core = app.new_actor_with_name::<Core>(name);
    core.model.galaxy = galaxy;
    core.model.stars = stars;
    let broker = app.broker();

    let report = watch.clone();
    core.mutate_on::<Weight>(move |actor, ctx| {
        report.count();
        let weight = ctx.message();
        let model = &mut actor.model;
        model.clusters.insert(weight.cluster, weight.books);
        let (stars, cloud) = model
            .clusters
            .values()
            .fold((0.0, 0.0), |(stars, cloud), books| {
                (stars + books.stars, cloud + books.cloud.mass())
            });
        if (stars - model.told).abs() > 0.25 {
            model.told = stars;
            report.report(Sighting::Massed {
                galaxy: model.galaxy,
                stars,
                cloud,
            });
        }
        Reply::ready()
    });
    let (report, shout) = (watch.clone(), broker.clone());
    core.mutate_on::<Supernova>(move |actor, ctx| {
        report.count();
        let model = &mut actor.model;
        if ctx.message().galaxy != model.galaxy {
            return Reply::ready();
        }
        let now = Instant::now();
        let since = model
            .heard_at
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        model.recent = faded(model.recent, since, MEMORY) + 1.0;
        model.heard_at = Some(now);
        let calm = model
            .flared_at
            .is_none_or(|at| now.saturating_duration_since(at) >= CALM);
        if calm && model.recent >= critical(model.stars) {
            return Reply::pending(flare(actor, &report, &shout));
        }
        Reply::ready()
    });
    let (report, shout) = (watch.clone(), broker);
    core.mutate_on::<Ignite>(move |actor, _| {
        report.count();
        Reply::pending(flare(actor, &report, &shout))
    });
    core.after_start(|actor| {
        let me = actor.handle().clone();
        async move { me.subscribe::<Supernova>().await }
    });
    core.start().await
}

/// Starts the atlas, which knows the handle of every star.
async fn atlas(app: &mut ActorRuntime, sky: &Arc<Sky>, laws: Laws, watch: &Watch) -> ActorHandle {
    let mut atlas = app.new_actor_with_name::<Atlas>("atlas".to_owned());
    atlas.model.sky = sky.clone();
    atlas.model.laws = laws;

    let report = watch.clone();
    atlas.mutate_on::<Arrived>(move |actor, ctx| {
        report.count();
        let Arrived { star, handle } = ctx.message().clone();
        let model = &mut actor.model;
        let neighbours: Vec<(u32, ActorHandle)> = model
            .sky
            .neighbours(star)
            .iter()
            .filter_map(|near| Some((*near, model.stars.get(near)?.clone())))
            .collect();
        model.stars.insert(star, handle.clone());
        let count = u32::try_from(model.stars.len()).unwrap_or(u32::MAX);
        let complete = !model.ready && count == model.sky.stars();
        model.ready |= complete;
        let (laws, report) = (model.laws, report.clone());
        Reply::pending(async move {
            for (_, neighbour) in &neighbours {
                let handle = handle.clone();
                tell(neighbour, Neighbour { star, handle }).await;
            }
            tell(&handle, Welcome { laws, neighbours }).await;
            if complete {
                report.report(Sighting::Ready(count));
            }
        })
    });
    let count = watch.clone();
    atlas.mutate_on::<Pour>(move |actor, ctx| {
        count.count();
        let Pour { stars, heat } = ctx.message();
        let heat = *heat;
        let found: Vec<ActorHandle> = stars
            .iter()
            .filter_map(|star| actor.model.stars.get(star).cloned())
            .collect();
        Reply::pending(async move {
            for star in &found {
                tell(star, Heat { heat }).await;
            }
        })
    });
    let count = watch.clone();
    atlas.mutate_on::<Decree>(move |actor, ctx| {
        count.count();
        actor.model.laws = ctx.message().0;
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(Decreed).await })
    });
    let count = watch.clone();
    atlas.mutate_on::<Find>(move |actor, ctx| {
        count.count();
        let found = Found(actor.model.stars.get(&ctx.message().0).cloned());
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(found).await })
    });
    atlas.start().await
}

/// The actors an onlooker's orders go to.
struct Cosmos {
    atlas: ActorHandle,
    cores: Vec<ActorHandle>,
    clusters: Vec<ActorHandle>,
}

/// Starts the atlas, then every core with its clusters and their stars.
async fn form(
    app: &mut ActorRuntime,
    sky: &Arc<Sky>,
    laws: Laws,
    seed: u32,
    watch: &Watch,
) -> Result<Cosmos, Trouble> {
    let atlas = atlas(app, sky, laws, watch).await;
    let (mut cores, mut clusters) = (Vec::new(), Vec::new());
    for galaxy in 0..GALAXIES {
        let core = core(app, galaxy, sky.stars_each(), watch).await;
        for cluster_index in sky.clusters_in(galaxy) {
            // The cluster restarts its stars the way its galaxy says.
            let config = ActorConfig::for_supervised_child(
                format!("cluster-{cluster_index}"),
                core.clone(),
                Some(app.broker()),
            )?
            .with_supervision_strategy(strategy(Sky::care_of(galaxy)))
            .with_restart_limiter(PATIENCE);
            let build = cluster(
                cluster_index,
                sky.crowd(),
                laws.rain,
                core.clone(),
                watch.clone(),
            );
            let mut child = core.supervise_with(app, config, build).await?;
            let supervisor = child.wait_running().await?;
            // A cluster forms its stars in the order of their numbers,
            // which is the order that "rest for one" goes by.
            for star in sky.members(cluster_index) {
                let config = ActorConfig::for_supervised_child(
                    format!("star-{star}"),
                    supervisor.clone(),
                    Some(app.broker()),
                )?
                .with_restart_limiter(PATIENCE);
                let site = Site {
                    star,
                    seed,
                    sky: sky.clone(),
                    atlas: atlas.clone(),
                    cluster: supervisor.clone(),
                    broker: app.broker(),
                    watch: watch.clone(),
                };
                supervisor
                    .supervise_with(app, config, site.blueprint())
                    .await?;
            }
            clusters.push(supervisor);
        }
        cores.push(core);
    }
    Ok(Cosmos {
        atlas,
        cores,
        clusters,
    })
}

/// Asks every cluster for its books and adds them up.
async fn audit(clusters: &[ActorHandle]) -> Result<Books, Trouble> {
    let mut total = Books::default();
    for cluster in clusters {
        let books = cluster.ask(Audit).await?;
        total.cloud.add(books.cloud);
        total.stars += books.stars;
    }
    Ok(total)
}

/// Runs a sky until the sender of `orders` is dropped, then shuts every
/// actor down.
///
/// # Errors
///
/// Fails when an actor cannot be started or stops answering.
pub async fn tend(
    sky: Arc<Sky>,
    laws: Laws,
    seed: u32,
    watch: Watch,
    mut orders: UnboundedReceiver<Order>,
    reports: UnboundedSender<Report>,
) -> Result<(), Trouble> {
    let mut app = ActonApp::launch_async().await;
    let cosmos = form(&mut app, &sky, laws, seed, &watch).await?;
    let broker = app.broker();
    while let Some(order) = orders.recv().await {
        match order {
            Order::Heat(stars, heat) => tell(&cosmos.atlas, Pour { stars, heat }).await,
            Order::Flare(galaxy) => {
                let core = usize::try_from(galaxy)
                    .ok()
                    .and_then(|at| cosmos.cores.get(at));
                if let Some(core) = core {
                    tell(core, Ignite).await;
                }
            }
            Order::Decree(laws) => {
                // The atlas answers before the broadcast leaves, so a
                // star welcomed with the old laws was subscribed in time
                // to hear the new ones.
                cosmos.atlas.ask(Decree(laws)).await?;
                broker.broadcast(Decree(laws)).await;
                // The next order finds the new laws in force everywhere.
                broker.ask(FlushBroadcasts).await?;
            }
            Order::Inspect(star) => {
                let Found(found) = cosmos.atlas.ask(Find(star)).await?;
                let Some(star) = found else { continue };
                // A star that went supernova a moment ago cannot answer.
                if let Ok(portrait) = star
                    .ask_with_timeout(Describe, Duration::from_secs(1))
                    .await
                {
                    reports.send(Report::Portrait(portrait)).ok();
                }
            }
            Order::Audit => {
                reports
                    .send(Report::Books(audit(&cosmos.clusters).await?))
                    .ok();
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
        assert_eq!(
            Sighting::Formed { star: 7, life: 3 }.packed(),
            [0x1000_0007, 3]
        );
        assert_eq!(Sighting::Burst(4262).packed(), [0x3000_10a6, 0]);
        assert_eq!(Sighting::Faded(1).packed(), [0x4000_0001, 0]);
        assert_eq!(Sighting::Flared(2).packed(), [0x7000_0002, 0]);
        assert_eq!(Sighting::Ready(4263).packed(), [0x8000_10a7, 0]);
        // A number too large for its field cannot change the kind.
        assert_eq!(Sighting::Burst(u32::MAX).packed()[0] >> 28, 3);
    }

    #[test]
    fn a_packed_star_tells_its_heat_colour_mass_and_lean() {
        let shone = Sighting::Shone {
            star: 9,
            heat: 1.0,
            warmth: 0.4,
            mass: 1.0,
            lean: (-1.0, 1.0),
        };
        // A mass of one is half of what the field holds.
        assert_eq!(shone.packed(), [0x2000_0009 | 128 << 20, 0xff00_66ff]);
        let still = Sighting::Shone {
            star: 9,
            heat: 0.0,
            warmth: 0.0,
            mass: 9.0,
            lean: (0.0, 0.0),
        };
        assert_eq!(still.packed(), [0x2000_0009 | 255 << 20, 0x8080_0000]);
    }

    #[test]
    fn packed_counts_keep_fractions_of_a_sun() {
        let weighed = Sighting::Weighed {
            cluster: 5,
            stars: 2.5,
            cloud: 1.0,
            metals: 1.0,
        };
        assert_eq!(
            weighed.packed(),
            [0x5000_0005 | 0xff << 20, 0x0500 | 0x0200 << 16]
        );
        let massed = Sighting::Massed {
            galaxy: 1,
            stars: 100.0,
            cloud: 0.5,
        };
        assert_eq!(massed.packed(), [0x6000_0001, 0x0640 | 0x0008 << 16]);
    }
}

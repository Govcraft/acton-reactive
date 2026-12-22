//! A region: the sky, or a cluster, which is a smaller version of it.
//!
//! It supervises its stars and keeps the gas between them. Each star leaves
//! its mark there: where it is and which way it takes. The region holds
//! those feelers against each other, tells the few stars whose ways cross,
//! and adds all of them up to the field that every star feels.

use super::abroad::{crowd, News, CROWD};
use super::agenda::Agenda;
use super::fabric::{between, seconds, Fabric, Site, View};
use super::messages::{
    Absorb, Aftershock, Arrived, Audit, Beat, Blast, Burst, Chime, Decree, Decreed, Dissolved,
    Divide, Enrol, Fallback, Find, FirstLight, Found, Fuse, Gather, Gathered, Gone, Grant, Heat,
    Heed, Ledger, Left, Lights, Looms, Move, Opened, Pour, Rain, Remains, Roamed, Settled, Shock,
    Stopped, Survey, Want, Welcome, Where, Wind,
};
use super::star::{newborn, Home, Place, Star};
use super::watch::{Sighting, Watch};
use super::{carry, recover, tell, Work};
use crate::dice::Dice;
use crate::flight::Feeler;
use crate::marks::{crossings, meets, reach, swerves, Crossing, Mark, Masses, Meeting};
use crate::matter::Matter;
use crate::patch::{off, Patch};
use crate::space::{
    force, gathered, huddle, length, plus, scaled, shove, span, Body, Bulk, Care, Currents, Extent,
    Gathering, Numbered, Point, Well, BLAST, CLEARANCE, COMMON, HUDDLE, QUORUM,
};
use crate::stellar::{steps, sweep, Kind, Laws, EJECTED, NURSERY, RAIN, SEED};
use acton_reactive::prelude::*;
use acton_reactive::runtime::sync::watch::{Receiver, Sender};
use acton_reactive::runtime::time::Instant;
use core::f64::consts::TAU;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

/// A region forms a new star this long after the old one stopped. The
/// limit is far above what a sky can do, so no region gives up. Everybody
/// shares the one.
static PATIENCE: LazyLock<Arc<RestartLimiterConfig>> = LazyLock::new(|| {
    Arc::new(RestartLimiterConfig {
        enabled: true,
        max_restarts: 1_000_000,
        window_secs: 1,
        initial_backoff_ms: 700,
        max_backoff_ms: 700,
        backoff_multiplier: 1.0,
    })
});

/// How many messages can wait for a region: as many as there are.
///
/// A region waits for others to take what it sends them. Were they to wait
/// for it as well, because it has no room, both would wait forever.
const ROOM: usize = usize::MAX;

/// How many messages a region handles before it lets others go on. Each of
/// its stars leaves a mark with it now and then, and all of them together
/// that is a great many.
const SITTING: usize = 1024;

/// How a region is set up, whether it is the sky or a cluster.
pub const fn regional(config: ActorConfig) -> ActorConfig {
    let config = config.with_inbox_capacity(ROOM);
    match TurnBudget::new(SITTING) {
        Some(sitting) => config.with_turn_budget(sitting),
        None => config,
    }
}

/// How often a region holds the feelers of its stars against each other and
/// adds up its marks anew.
pub const TICK: Duration = Duration::from_millis(400);

/// How long a region waits for a star it told to move before it listens
/// to it again.
const PATIENT: Duration = Duration::from_secs(3);

/// When to ring again for a star that has not arrived yet.
const SOONEST: Duration = Duration::from_millis(30);

/// Two stars that meet within this many seconds are together already.
const SOON: f64 = 0.03;

/// How long after two stars were to become one they may meet others, in
/// case that has come to nothing.
const BEAT_LATE: Duration = Duration::from_millis(200);

/// After this many looks a cluster with fewer stars than this is none.
const SETTLED: u32 = 20;
const FEW: usize = 4;

/// How many times its size a cluster takes stars in, and how far out it
/// lets go of one that is too fast to come back. A disc filled evenly
/// ends at 1.4 times its size. Were the first much more, a cluster would
/// grow by its own reach and not by its gravity.
const REACH: f64 = 1.6;
const FAR: f64 = 3.0;

/// How much harder than its own cluster another has to pull on a star
/// for that star to be let go.
const TIDAL: f64 = 1.5;

/// How many singularities of a cluster count each by itself for the way in
/// which a star that forms there goes round.
const GIANTS: usize = 4;

/// How many of the stars near a supernova take its heat and its matter.
/// The others near it are only pushed away.
const TOUCHED: usize = 6;

/// How many stars the gas between the stars can gather into at a time.
const LITTER: u32 = 5;

/// How many clusters around one may tear stars out of it: those that pull
/// on it the hardest.
const RIVALS: usize = 6;

/// How far a star near an explosion may have come since its region last
/// added up its marks.
const STRAYED: f64 = 0.04;

/// The share of the stars of a cluster that its gas falls on each time, and
/// how many that are at least.
const SHOWER: usize = 8;

/// How many first stars start before the onlooker hears of it again.
const HERALD: u32 = 250;

const fn strategy(care: Care) -> SupervisionStrategy {
    match care {
        Care::OneForOne => SupervisionStrategy::OneForOne,
        Care::OneForAll => SupervisionStrategy::OneForAll,
        Care::RestForOne => SupervisionStrategy::RestForOne,
    }
}

/// The last mark a star left.
#[derive(Clone, Copy, Debug)]
struct Trail {
    kind: Kind,
    // How hard it pulls and how it shines on others.
    weight: f64,
    glow: f64,
    path: Feeler,
    laid_at: Instant,
    // How often the star had laid out a feeler by then.
    laid: u32,
}

impl Trail {
    /// The mark of a star that has not said yet where it goes.
    fn straight(enrol: &Enrol, now: Instant) -> Self {
        let bulk = &enrol.bulk;
        Self {
            kind: enrol.kind,
            weight: bulk.weight(),
            glow: 0.0,
            path: Feeler::straight(bulk.at, bulk.speed, TICK.as_secs_f64()),
            laid_at: now,
            laid: 0,
        }
    }

    /// Where its star is now, how heavy and how fast.
    fn body(&self, now: Instant) -> (Body, Point) {
        let (at, speed) = self.path.by(between(self.laid_at, now));
        let mass = self.weight;
        (Body { at, mass }, speed)
    }

    fn mark(&self, star: u32, now: Instant) -> Mark {
        let (body, speed) = self.body(now);
        Mark {
            who: star,
            kind: self.kind,
            well: Well::of(body, speed),
            glow: self.glow,
            path: self.path,
            gone: between(self.laid_at, now),
        }
    }
}

/// A star of a region.
#[derive(Clone, Debug, Default)]
struct Member {
    // Nobody is there while it starts, or starts again.
    handle: Option<ActorHandle>,
    // Its mark, for as long as it is there.
    trail: Option<Trail>,
    // Where it was last and how fast, for the one started in its place.
    at: Point,
    speed: Point,
    // The matter it holds.
    mass: f64,
    // What the one before it left.
    remains: Option<Box<Remains>>,
    // When it was told to move.
    sent: Option<Instant>,
    // Until when it is to meet another star.
    fated: Option<Instant>,
}

impl Member {
    /// Takes its mark away: it is no more, or not there yet.
    fn vanish(&mut self) {
        if let Some(trail) = self.trail.take() {
            let (body, speed) = trail.body(Instant::now());
            (self.at, self.speed) = (body.at, speed);
        }
        (self.handle, self.mass) = (None, 0.0);
    }

    /// Whether it is still free to go elsewhere, and neither on its way
    /// already nor about to meet another star.
    fn stays(&self, now: Instant) -> bool {
        let leaving = |since: Instant| now.saturating_duration_since(since) < PATIENT;
        let fated = self.fated.is_some_and(|until| until > now);
        self.handle.is_some() && !fated && !self.sent.is_some_and(leaving)
    }
}

/// Something a region has found out and tells one of its stars.
#[derive(Clone, Debug)]
enum Errand {
    Go(Move),
    /// In how long it meets another.
    Meet(Fuse, Duration),
    Look,
}

type Errands = Vec<(ActorHandle, Errand)>;

/// Tells the stars what their region has found out.
async fn run(errands: Errands) {
    for (star, errand) in errands {
        match errand {
            Errand::Go(to) => tell(&star, to).await,
            Errand::Meet(fuse, Duration::ZERO) => tell(&star, fuse).await,
            // The timer keeps running when its handle is dropped.
            Errand::Meet(fuse, wait) => drop(star.send_after(fuse, wait)),
            Errand::Look => tell(&star, Heed).await,
        }
    }
}

/// Whether a star laid out its feeler without knowing that of another.
fn surprised(mark: &Mark, other: &Mark) -> bool {
    let tick = TICK.as_secs_f64();
    other.gone < mark.gone + tick && mark.gone > tick
}

/// Has stars feel an explosion outside their region. Its matter stays where
/// it was.
async fn rumble(hit: Vec<(ActorHandle, f64, Point)>, blast: Blast) {
    for (star, force, kick) in &hit {
        let shock = Shock {
            heat: blast.heat * force,
            matter: Matter::default(),
            kick: *kick,
        };
        tell(star, shock).await;
    }
}

/// A cluster, as the region around it knows it.
#[derive(Clone, Debug, Default)]
struct Inner {
    hub: Gathering,
    // When it last said what it adds up to.
    heard: Option<Instant>,
    handle: Option<ActorHandle>,
    // Stars that are to move in once it has started.
    waiting: Vec<u32>,
    // It takes in no more stars.
    closing: bool,
    // Its singularities, and since when their marks are known.
    dark: BTreeMap<u32, (Instant, Mark, ActorHandle)>,
}

/// The first stars of a sky, which begin to shine together.
///
/// Did each begin as it starts, the first would meet and burn while the
/// last still wait for their turn, and so many burning stars would leave
/// little time to start the others.
#[derive(Clone, Debug, Default)]
pub struct First {
    arrived: u32,
    // How many there will be, and who wants to know when they shine.
    awaited: Option<(u32, OutboundEnvelope)>,
}

/// A part of space with stars in it: the whole sky, or a cluster.
#[acton_actor]
pub struct Region {
    pub id: u32,
    pub seed: u32,
    pub extent: Extent,
    pub laws: Laws,
    pub dice: Dice,
    // How the gas between the stars flows. A cluster has none of its own.
    pub currents: Currents,
    // The region around it. The sky has none.
    around: Option<ActorHandle>,
    // What its stars have in common, once it has any.
    home: Option<Arc<Home>>,
    // Which part of the sky is looked after here, who stands for each of
    // the others, and what those last looked like.
    pub patch: Patch,
    pub ferries: BTreeMap<u32, ActorHandle>,
    abroad: BTreeMap<u32, (Instant, News)>,
    gas: Matter,
    // The table of them is half empty, so it only says where each is.
    stars: Numbered<Box<Member>>,
    // When their feelers end.
    agenda: Agenda,
    // Which of them are singularities.
    holes: BTreeSet<u32>,
    // The marks of its stars, added up. The stars feel this, and nobody but
    // the region writes it. A cluster feels that of the sky.
    pub fabric: Option<Sender<Fabric>>,
    outside: Option<Receiver<Fabric>>,
    // The clusters in it, and which star is in which. A star it lists
    // here is supervised by that cluster and not by this region.
    clusters: BTreeMap<u32, Inner>,
    homes: Numbered<u32>,
    pub founded: u32,
    // The numbers no star has, and how often each has been given out.
    spare: BTreeSet<u32>,
    lives: Numbered<u32>,
    // What the stars and the gas of a cluster add up to.
    hub: Gathering,
    // Its first stars, for as long as they wait for each other.
    pub first: Option<First>,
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
    /// The marks of all its stars, as they are now.
    fn marks(&self, now: Instant) -> Vec<Mark> {
        let mut marks = Vec::with_capacity(self.stars.len());
        self.note(&mut marks, now);
        marks
    }

    /// Notes down the marks of all its stars, as they are now.
    fn note(&self, marks: &mut Vec<Mark>, now: Instant) {
        let trails = self.stars.iter();
        marks.extend(trails.filter_map(|(star, member)| Some(member.trail?.mark(*star, now))));
    }

    /// Lets the stars feel something else from now on.
    fn publish(&self, fabric: Fabric) {
        if let Some(sender) = &self.fabric {
            sender.send_replace(fabric);
        }
    }

    /// What its stars have in common: the one record of it for them all.
    fn home(&mut self, me: &ActorHandle, habits: &Behavior<Star>) -> Option<Arc<Home>> {
        if self.home.is_none() {
            let view = View {
                around: self.fabric.as_ref()?.subscribe(),
                outside: self.outside.clone().map(|sky| (self.id, sky)),
            };
            self.home = Some(Arc::new(Home {
                seed: self.seed,
                extent: self.extent,
                laws: self.laws,
                cluster: self.around.is_some().then_some(self.id),
                view,
                region: me.clone(),
                sky: self.around.as_ref().unwrap_or(me).clone(),
                habits: habits.clone(),
            }));
        }
        self.home.clone()
    }

    /// What pulls inside this cluster: its heaviest singularities, and
    /// all the rest as one mass.
    fn within(&self, now: Instant) -> Vec<Well> {
        let trails = self.stars.values().filter_map(|member| member.trail);
        let holes = trails.filter(|trail| trail.kind == Kind::Hole);
        let mut holes: Vec<Well> = holes
            .map(|trail| {
                let (body, speed) = trail.body(now);
                Well::of(body, speed)
            })
            .collect();
        holes.sort_by(|a, b| b.body.mass.total_cmp(&a.body.mass));
        holes.truncate(GIANTS);
        let hub = self.hub.well();
        let body = holes
            .iter()
            .fold(hub.body, |rest, hole| rest.without(hole.body));
        holes.push(Well { body, ..hub });
        holes
    }

    /// Sends the free stars that a cluster holds into it.
    ///
    /// A star inside a cluster is one of its own. The pull there says
    /// little, because in the very middle it is nothing at all. Outside
    /// it counts which one pulls the hardest. The next best will not do,
    /// because it would lose the star to the best at once.
    fn capture(&mut self, fabric: &Fabric, now: Instant) -> Errands {
        let open = || fabric.sites.iter().filter(|site| !site.closing);
        let mut held: BTreeMap<u32, (Mark, Option<Site>)> = BTreeMap::new();
        for site in open() {
            let hub = &site.hub;
            fabric
                .masses
                .near(hub.body.at, REACH * hub.radius, |mark, square| {
                    if !hub.captures(mark.well.body, mark.well.speed) {
                        return;
                    }
                    let (_, inside) = held.entry(mark.who).or_insert((*mark, None));
                    let heavier = inside.is_none_or(|best| hub.body.mass > best.hub.body.mass);
                    if heavier && square <= hub.radius * hub.radius {
                        *inside = Some(*site);
                    }
                });
        }
        let mut moving = Vec::new();
        for (star, (mark, inside)) in held {
            let (body, speed) = (mark.well.body, mark.well.speed);
            let hardest = || {
                open()
                    .map(|site| (length(site.hub.well().field(body.at)), site))
                    .max_by(|(a, _), (b, _)| a.total_cmp(b))
                    .map(|(_, site)| *site)
                    .filter(|Site { hub, .. }| {
                        span(hub.body.at, body.at) <= REACH * hub.radius
                            && hub.captures(body, speed)
                    })
            };
            let free = self.stars.get(&star).is_some_and(|it| it.stays(now));
            if let Some(site) = inside.or_else(hardest).filter(|_| free) {
                moving.extend(self.send(star, site.cluster));
            }
        }
        moving
    }

    /// The clusters that could tear stars out of this one, or take it in.
    fn rivals(&self, now: Instant) -> Vec<Well> {
        let Some(outside) = self.outside.as_ref().map(Receiver::borrow) else {
            return Vec::new();
        };
        let age = outside.age(now);
        let others = outside.sites.iter().filter(|it| it.cluster != self.id);
        let mut others: Vec<(f64, Well)> = others
            .map(|site| site.hub.later(age).well())
            .map(|well| (length(well.field(self.hub.body.at)), well))
            .collect();
        others.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        others.truncate(RIVALS);
        others.into_iter().map(|(_, well)| well).collect()
    }

    /// Lets go of the stars this cluster has no hold on any more: they got
    /// away, or something outside pulls harder.
    fn release(&mut self, marks: &[Mark], rivals: &[Well], now: Instant) -> Errands {
        let Some(to) = self.around.clone() else {
            return Vec::new();
        };
        let well = self.hub.well();
        let mut leaving = Vec::new();
        for mark in marks {
            let (at, speed) = (mark.well.body.at, mark.well.speed);
            let far = span(self.hub.body.at, at) / self.hub.radius.max(1e-9);
            let own = length(well.field(at));
            let torn = || {
                let mut pulls = rivals.iter().map(|other| length(other.field(at)));
                pulls.any(|pull| pull > TIDAL * own)
            };
            if !(self.closing || far > FAR && !well.holds(at, speed) || far > 1.0 && torn()) {
                continue;
            }
            let member = self.stars.get_mut(&mark.who).filter(|it| it.stays(now));
            if let Some(member) = member {
                member.sent = Some(now);
                let out = Errand::Go(Move {
                    to: to.clone(),
                    cluster: None,
                });
                leaving.extend(member.handle.clone().map(|star| (star, out)));
            }
        }
        leaving
    }

    /// Holds the feelers of all its stars against each other, and tells
    /// those that meet to become one when they do. One that will be drawn
    /// off its way by another it knew nothing of looks where it goes again.
    ///
    /// No star looks for others and none tells another where it is. Only
    /// the two that cross ever hear of each other.
    fn cross(&mut self, marks: &[Mark], now: Instant) -> Errands {
        let ahead = 1.2 * TICK.as_secs_f64();
        self.settle(marks, &crossings(marks, ahead, reach), now)
    }

    /// Tells those whose feelers cross what comes of it.
    fn settle(&mut self, marks: &[Mark], found: &[Crossing], now: Instant) -> Errands {
        let mut errands = Vec::new();
        let mut busy = BTreeSet::new();
        for crossing in found {
            let (one, other) = (&marks[crossing.one], &marks[crossing.other]);
            let home = |mark: &Mark| self.homes.get(&mark.who);
            if home(one).is_some() && home(one) == home(other) {
                // Their own cluster sees to these two.
                continue;
            }
            if let Some(meeting) = meets(one, other, crossing) {
                errands.extend(self.join(meeting, &mut busy, now));
                continue;
            }
            for (mark, other) in [(one, other), (other, one)] {
                if swerves(mark, other, crossing) && surprised(mark, other) {
                    let handle = self.stars.get(&mark.who).and_then(|it| it.handle.clone());
                    errands.extend(handle.map(|star| (star, Errand::Look)));
                }
            }
        }
        errands
    }

    /// The singularities in the clusters here, as they are now.
    ///
    /// Each cluster holds the feelers of its own stars against each other.
    /// These few can meet those of other clusters and of other patches, so
    /// it is the sky that compares them.
    fn dark(&self, now: Instant) -> Vec<Mark> {
        let mut dark = Vec::new();
        for (cluster, inner) in &self.clusters {
            let there = |(star, _): &(&u32, _)| self.homes.get(star) == Some(cluster);
            let marks = inner.dark.iter().filter(there);
            dark.extend(marks.map(|(_, (heard, mark, _))| mark.later(between(*heard, now))));
        }
        dark
    }

    /// Holds the new feeler of a singularity against those of the others at
    /// once.
    ///
    /// Close to each other they turn so sharply that they would be past each
    /// other before the region looks at all of its stars again.
    fn dive(&mut self, star: u32, ahead: f64, now: Instant) -> Errands {
        if self.stars.contains_key(&star) {
            self.holes.insert(star);
        }
        let stars = &self.stars;
        let mark = |star: &u32| {
            let trail = stars.get(star)?.trail?;
            (trail.kind == Kind::Hole).then(|| trail.mark(*star, now))
        };
        let own: Vec<Mark> = self.holes.iter().filter_map(mark).collect();
        self.holes = own.iter().map(|mark| mark.who).collect();
        let marks = [own, self.dark(now), self.darker(now)].concat();
        let mut found = crossings(&marks, ahead, reach);
        found.retain(|it| marks[it.one].who == star || marks[it.other].who == star);
        self.settle(&marks, &found, now)
    }

    /// Who to tell of a meeting with this star, if it is free for one, and
    /// whether it can swallow several at once.
    fn partner(&self, star: u32, now: Instant) -> Option<(ActorHandle, bool)> {
        if let Some(member) = self.stars.get(&star) {
            let hole = member.trail?.kind == Kind::Hole;
            return member
                .handle
                .clone()
                .filter(|_| member.stays(now))
                .zip(Some(hole));
        }
        Some((self.deep(star)?, true))
    }

    /// The singularity of this number, if a cluster here has it.
    fn deep(&self, star: u32) -> Option<ActorHandle> {
        let mut clusters = self.clusters.values();
        let (_, _, handle) = clusters.find_map(|inner| inner.dark.get(&star))?;
        Some(handle.clone())
    }

    /// Who takes a star to one in another patch that it becomes part of.
    fn yonder(&self, star: u32) -> Option<(ActorHandle, bool)> {
        self.abroad.values().find_map(|(_, news)| {
            let mark = news
                .marks
                .iter()
                .chain(&news.dark)
                .find(|it| it.who == star)?;
            let ferry = self.ferries.get(&news.from)?;
            Some((ferry.clone(), mark.kind == Kind::Hole))
        })
    }

    /// Hands a star over to another patch, unless it is on its way
    /// somewhere already.
    fn hand(&mut self, star: u32, to: u32, now: Instant) -> Option<(ActorHandle, Errand)> {
        let to = self.ferries.get(&to)?.clone();
        let member = self.stars.get_mut(&star).filter(|it| it.stays(now))?;
        member.sent = Some(now);
        let out = Errand::Go(Move { to, cluster: None });
        Some((member.handle.clone()?, out))
    }

    /// Hands over the stars that have left this patch.
    fn part_with(&mut self, marks: &[Mark], now: Instant) -> Errands {
        let (patch, sky) = (self.patch, self.extent);
        let strays = marks.iter().filter_map(|mark| {
            let to = patch.strays(mark.well.body.at, sky)?;
            Some((mark.who, to))
        });
        strays
            .filter_map(|(star, to)| self.hand(star, to, now))
            .collect()
    }

    /// What there is in the other patches, as it is now: the stars that are
    /// close to here, everything else as crowds, and the clusters.
    fn beyond(&self, now: Instant) -> (Vec<Mark>, Vec<Mark>, Vec<Site>) {
        let (mut near, mut far, mut sites) = (Vec::new(), Vec::new(), Vec::new());
        for (heard, news) in self.abroad.values() {
            let ago = between(*heard, now);
            for mark in &news.marks {
                let mark = mark.later(ago);
                if mark.who == CROWD {
                    far.push(mark);
                } else if !self.stars.contains_key(&mark.who) && !self.homes.contains_key(&mark.who)
                {
                    near.push(mark);
                }
            }
            sites.extend(news.sites.iter().map(|site| Site {
                hub: site.hub.later(ago),
                ..*site
            }));
        }
        (near, far, sites)
    }

    /// The singularities in the other patches, as they are now.
    fn darker(&self, now: Instant) -> Vec<Mark> {
        let mut dark = Vec::new();
        for (heard, news) in self.abroad.values() {
            let ago = between(*heard, now);
            let theirs = |mark: &&Mark| {
                !self.stars.contains_key(&mark.who) && !self.homes.contains_key(&mark.who)
            };
            let marks = news.dark.iter().filter(theirs);
            dark.extend(marks.map(|mark| mark.later(ago)));
        }
        dark
    }

    /// Tells the other patches what this one looks like from there.
    fn news(&self, own: &Masses, sites: &[Site], dark: &[Mark]) -> Vec<(ActorHandle, News)> {
        let steady = 2.0 * TICK.as_secs_f64();
        let ferries = self.ferries.iter().map(|(to, ferry)| {
            let corners = self.patch.corners(*to, self.extent);
            let news = News {
                from: self.patch.nth,
                marks: own.seen(corners, |well| crowd(well, steady)),
                sites: sites.to_vec(),
                dark: dark.to_vec(),
            };
            (ferry.clone(), news)
        });
        ferries.collect()
    }

    /// The patches in which an explosion here is felt.
    fn shaken(&self, blast: &Blast) -> Vec<ActorHandle> {
        let far = BLAST * blast.might;
        let ferries = self
            .ferries
            .iter()
            .filter(|(to, _)| off(self.patch.corners(**to, self.extent), blast.at) < far);
        ferries.map(|(_, ferry)| ferry.clone()).collect()
    }

    /// Has one star become part of another, unless either is to meet
    /// someone else before. A singularity can swallow any number.
    fn join(
        &mut self,
        meeting: Meeting,
        busy: &mut BTreeSet<u32>,
        now: Instant,
    ) -> Option<(ActorHandle, Errand)> {
        let Meeting { goes, stays, when } = meeting;
        let (going, _) = self.partner(goes, now)?;
        let here = self.stars.contains_key(&stays);
        let (into, swallows) = self
            .partner(stays, now)
            .or_else(|| self.yonder(stays).filter(|_| !here))?;
        // One that has just swallowed something can still fall into another.
        if busy.contains(&goes) || busy.contains(&stays) {
            return None;
        }
        busy.insert(goes);
        if !swallows {
            busy.insert(stays);
        }
        let wait = if when > SOON {
            seconds(when)
        } else {
            Duration::ZERO
        };
        for (star, meets) in [(goes, true), (stays, !swallows)] {
            if let Some(member) = self.stars.get_mut(&star).filter(|_| meets) {
                member.fated = Some(now + wait + BEAT_LATE);
            }
        }
        Some((going, Errand::Meet(Fuse { star: stays, into }, wait)))
    }

    /// The stars an explosion of this might at this place reaches, each
    /// with the share of its force that gets there and the push it gives.
    fn struck(&self, at: Point, might: f64) -> Vec<(ActorHandle, f64, Point)> {
        let Some(fabric) = self.fabric.as_ref().map(Sender::borrow) else {
            return Vec::new();
        };
        let (now, far) = (Instant::now(), BLAST * might);
        let mut close = Vec::new();
        fabric.masses.near(at, far + STRAYED, |mark, _| {
            let member = self.stars.get(&mark.who);
            let Some((handle, trail)) = member.and_then(|it| it.handle.clone().zip(it.trail))
            else {
                return;
            };
            let (body, _) = trail.body(now);
            let away = span(at, body.at);
            if away <= far {
                close.push((away, body, trail.kind, handle));
            }
        });
        close.sort_by(|(a, ..), (b, ..)| a.total_cmp(b));
        let each = close.into_iter().enumerate();
        each.map(|(nth, (away, body, kind, handle))| {
            let force = force(away / might);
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
    fn send(&mut self, star: u32, cluster: u32) -> Option<(ActorHandle, Errand)> {
        if !self.clusters.contains_key(&cluster) {
            // It is in another patch, and so is to be the star.
            return self.hand(star, Patch::home(cluster), Instant::now());
        }
        let inner = self.clusters.get_mut(&cluster)?;
        let member = self.stars.get_mut(&star)?;
        member.sent = Some(Instant::now());
        let Some(to) = inner.handle.clone() else {
            inner.waiting.push(star);
            return None;
        };
        let cluster = Some(cluster);
        Some((member.handle.clone()?, Errand::Go(Move { to, cluster })))
    }

    /// Forgets a star for good. Its number is free, which the sky keeps
    /// and a cluster passes outwards.
    fn strike(&mut self, star: u32) -> Option<(ActorHandle, Gone)> {
        let known = self.stars.remove(&star).is_some() | self.homes.remove(&star).is_some();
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
    fn free(&self, star: u32) -> Option<(ActorHandle, Gone)> {
        let cluster = Some(self.id);
        Some((self.around.clone()?, Gone { star, cluster }))
    }

    /// The matter its stars hold.
    fn held(&self) -> f64 {
        self.stars
            .values()
            .map(|member| {
                let left = member.remains.as_ref();
                member.mass + left.map_or(0.0, |left| left.matter.mass())
            })
            .sum()
    }
}

/// What every region is built with, and what its handlers share.
#[derive(Clone, Debug)]
pub struct Making {
    pub care: Care,
    pub broker: BrokerRef,
    pub watch: Watch,
    pub habits: Behavior<Star>,
}

/// What a cluster begins with.
#[derive(Clone, Debug)]
struct Founding {
    cluster: u32,
    hub: Gathering,
    extent: Extent,
    seed: u32,
    laws: Laws,
    around: ActorHandle,
    outside: Option<Receiver<Fabric>>,
}

impl Making {
    /// How to build a cluster.
    fn blueprint(
        self,
        founding: Founding,
    ) -> impl Fn(&mut ManagedActor<Idle, Region, Supervising>) + Send + Sync + 'static {
        move |region| {
            let cluster = founding.cluster;
            let model = &mut region.model;
            model.id = cluster;
            model.seed = founding.seed;
            model.extent = founding.extent;
            model.laws = founding.laws;
            model.hub = founding.hub;
            model.around = Some(founding.around.clone());
            model.outside.clone_from(&founding.outside);
            model.fabric = Some(Sender::new(Fabric::default()));
            model.dice = Dice::new(u64::from(founding.seed) << 32 ^ u64::from(cluster) ^ 0x4355);
            // Clusters do not all rain at the same moment.
            let first = founding.laws.rain.mul_f64(model.dice.roll());
            let around = founding.around.clone();
            region.after_start(move |actor| {
                let (me, around) = (actor.handle().clone(), around.clone());
                drop(me.send_after(Rain, first));
                drop(me.send_after(Survey, TICK));
                async move {
                    let opened = Opened {
                        cluster,
                        handle: me,
                    };
                    tell(&around, opened).await;
                }
            });
            region.after_stop(|actor| {
                // Whatever still reached it at its very end goes outwards.
                let model = &actor.model;
                let left = model
                    .stars
                    .values()
                    .filter_map(|member| member.remains.as_ref());
                let gas = left.fold(model.gas, |gas, left| gas + left.matter);
                let around = model.around.clone();
                async move { recover(around.as_ref(), gas).await }
            });
            self.equip(region);
        }
    }

    /// Everything a region can do.
    pub fn equip(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
        self.track(region);
        self.chime(region);
        self.part(region);
        self.scatter(region);
        self.keep(region);
        self.adopt(region);
        self.surround(region);
        self.swallow(region);
        self.survey(region);
        self.serve(region);
    }

    /// Rings for the stars whose feelers have ended.
    fn chime(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
        let count = self.watch.clone();
        region.mutate_on::<Chime>(move |actor, ctx| {
            count.count();
            let now = Instant::now();
            let model = &mut actor.model;
            let due = model.agenda.ring(ctx.message().0, now);
            let mut ends = Vec::with_capacity(due.len());
            for (star, laid) in due {
                // One that has turned off its way since has said so.
                let on_its_way = |member: &Member| member.trail.is_some_and(|it| it.laid == laid);
                let member = model.stars.get(&star).filter(|it| on_its_way(it));
                let Some(member) = member else {
                    continue;
                };
                match &member.handle {
                    Some(handle) => ends.push((handle.clone(), Beat(laid))),
                    // It has begun to move before it has arrived.
                    None => model.agenda.enter(now, now + SOONEST, (star, laid)),
                }
            }
            if let Some((moment, wait)) = model.agenda.wind(now) {
                drop(actor.handle().send_after(Chime(moment), wait));
            }
            Reply::pending(async move {
                for (star, beat) in ends {
                    tell(&star, beat).await;
                }
            })
        });
    }

    /// Takes the mark a star leaves, and the gas it gave off on its way.
    fn track(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
        let count = self.watch.clone();
        region.mutate_on::<Where>(move |actor, ctx| {
            count.count();
            let here = ctx.message();
            let now = Instant::now();
            let model = &mut actor.model;
            model.gas += here.gas;
            if let Some(member) = model.stars.get_mut(&here.star) {
                member.mass = here.mass;
                member.trail = Some(Trail {
                    kind: here.kind,
                    weight: here.weight,
                    glow: here.glow,
                    path: here.path,
                    laid_at: here.laid_at,
                    laid: here.laid,
                });
                let ends = here.laid_at + seconds(here.path.lasts);
                model.agenda.enter(now, ends, (here.star, here.laid));
            }
            if let Some((moment, wait)) = model.agenda.wind(now) {
                drop(actor.handle().send_after(Chime(moment), wait));
            }
            if here.kind != Kind::Hole {
                return Reply::ready();
            }
            let model = &mut actor.model;
            let met = model.dive(here.star, here.path.lasts, now);
            let member = model.stars.get(&here.star);
            let looms = member.and_then(|member| {
                let mark = member.trail?.mark(here.star, now);
                let (handle, cluster) = (member.handle.clone()?, model.id);
                let looms = Looms {
                    cluster,
                    mark,
                    handle,
                };
                Some((model.around.clone()?, looms))
            });
            Reply::pending(async move {
                run(met).await;
                if let Some((around, looms)) = looms {
                    tell(&around, looms).await;
                }
            })
        });
    }

    /// Founds a cluster wherever enough free stars are close to each other.
    fn gather(
        &self,
        actor: &mut ManagedActor<Started, Region, Supervising>,
        fabric: &Fabric,
        now: Instant,
    ) {
        // A singularity gathers stars from further away the heavier it
        // is, and next to another cluster too as long as that would not
        // swallow the new one at once.
        let holes = fabric.masses.each().iter();
        let holes = holes.filter(|mark| mark.kind == Kind::Hole);
        let holes = holes.map(|hole| {
            let body = hole.well.body;
            (body.at, huddle(body.mass), 1.0, 0.0)
        });
        let crowds = fabric.masses.crowded(HUDDLE, QUORUM);
        let crowds = crowds.map(|at| (at, HUDDLE, REACH, CLEARANCE));
        for (at, within, reach, room) in holes.chain(crowds) {
            let mut crowd = Vec::new();
            let stars = &actor.model.stars;
            fabric.masses.near(at, within, |mark, _| {
                if stars.get(&mark.who).is_some_and(|it| it.stays(now)) {
                    crowd.push(*mark);
                }
            });
            if crowd.len() >= QUORUM {
                self.found(actor, crowd, reach, room);
            }
        }
    }

    /// Founds a cluster of these stars, or of as many of them as hold each
    /// other by their gravity. That has to be enough of them, and clear of
    /// every other cluster.
    fn found(
        &self,
        actor: &mut ManagedActor<Started, Region, Supervising>,
        mut crowd: Vec<Mark>,
        reach: f64,
        room: f64,
    ) {
        let model = &actor.model;
        let sum = |crowd: &[Mark]| {
            let parts = crowd.iter().map(|it| (it.well.body, it.well.speed));
            gathered(&parts.collect::<Vec<(Body, Point)>>())
        };
        let well = sum(&crowd).well();
        crowd.retain(|star| well.holds(star.well.body.at, star.well.speed));
        let abroad = model.abroad.values().flat_map(|(_, news)| &news.sites);
        let hubs = model.clusters.values().map(|inner| &inner.hub);
        let clear = hubs.chain(abroad.map(|site| &site.hub)).all(|hub| {
            let far = span(hub.body.at, well.body.at);
            far - room > hub.radius * reach
        });
        if crowd.len() < QUORUM || !clear {
            return;
        }
        let me = actor.handle().clone();
        let (cluster, hub) = (model.founded, sum(&crowd));
        let founding = Founding {
            cluster,
            hub,
            extent: model.extent,
            seed: model.seed,
            laws: model.laws,
            around: me.clone(),
            outside: model.fabric.as_ref().map(Sender::subscribe),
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
                    .with_restart_limiter(Arc::clone(&PATIENCE))
            })
            .and_then(|config| {
                let blueprint = self.clone().blueprint(founding);
                actor.supervise_deferred(config, blueprint).ok()
            });
        if supervised.is_none() {
            return;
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
        for star in crowd {
            // The cluster has not started, so each of them waits.
            model.send(star.who, cluster);
        }
    }

    /// Hears of stars that leave: for another region, for good, or to be
    /// started again.
    fn part(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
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
            let member = model.stars.get_mut(&star);
            match member {
                Some(member) if remains.kind != Kind::Star => {
                    member.vanish();
                    member.remains = Some(Box::new(remains));
                }
                Some(member) => {
                    member.vanish();
                    model.gas += remains.matter;
                }
                None => model.gas += remains.matter,
            }
            Reply::ready()
        });
    }

    /// Passes a supernova on to the stars that are near, and keeps the
    /// rest of what it threw off as gas.
    fn scatter(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
        let count = self.watch.clone();
        region.mutate_on::<Burst>(move |actor, ctx| {
            count.count();
            let burst = *ctx.message();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            let around = model.around.clone();
            if let Some(member) = model.stars.get_mut(&burst.star) {
                member.trail = None;
                member.at = burst.at;
            }
            let hit = model.struck(burst.at, burst.might);
            let blast = Blast {
                at: burst.at,
                heat: burst.heat,
                might: burst.might,
            };
            let shaken = model.shaken(&blast);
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
                for other in around.iter().chain(&shaken) {
                    tell(other, blast).await;
                }
            })
        });
        let count = self.watch.clone();
        region.mutate_on::<Blast>(move |actor, ctx| {
            count.count();
            let blast = *ctx.message();
            let hit = actor.model.struck(blast.at, blast.might);
            let shaken = actor.model.shaken(&blast);
            Reply::pending(async move {
                rumble(hit, blast).await;
                for other in &shaken {
                    tell(other, blast).await;
                }
            })
        });
        let count = self.watch.clone();
        region.mutate_on::<Aftershock>(move |actor, ctx| {
            count.count();
            let Aftershock(blast) = *ctx.message();
            let hit = actor.model.struck(blast.at, blast.might);
            Reply::pending(async move { rumble(hit, blast).await })
        });
        let count = self.watch.clone();
        region.mutate_on::<Divide>(move |actor, ctx| {
            count.count();
            // Whoever is outside now is handed over at the next survey.
            actor.model.patch.borders = ctx.message().0;
            Reply::ready()
        });
    }

    /// Keeps the gas: takes back what falls back, hands it to stars that
    /// form, and lets some of a cluster's fall on the stars that are
    /// there.
    fn keep(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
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
            // It never falls on all of them at once. The heavier a star, the
            // more of the gas it sweeps up.
            let stars = model.stars.len();
            let first = steps(
                model.dice.roll() * f64::from(u32::try_from(stars).unwrap_or(0)),
                24,
            );
            let first = usize::try_from(first).unwrap_or(0);
            let (reached, weights): (Vec<ActorHandle>, Vec<f64>) = model
                .stars
                .values()
                .cycle()
                .skip(first)
                .take(stars.min(SHOWER + stars / SHOWER))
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
    fn adopt(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
        let making = self.clone();
        region.mutate_on::<Enrol>(move |actor, ctx| {
            making.watch.count();
            let enrol = *ctx.message();
            actor.model.spare.remove(&enrol.star);
            if actor.model.around.is_none() {
                // It may come from another patch, where it has lived.
                let lives = actor.model.lives.entry(enrol.star).or_default();
                *lives = enrol.life.max(*lives);
            }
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
            let Some(home) = model.home(&me, &making.habits) else {
                return Reply::ready();
            };
            let member = model.stars.entry(star).or_default();
            member.handle = Some(handle.clone());
            member.fated = None;
            if let Some(first) = &mut model.first {
                first.arrived += 1;
                if first.arrived % HERALD == 0 {
                    making.watch.report(Sighting::Waiting(first.arrived));
                }
                let lit = model.lights();
                return Reply::pending(async move { shone(lit).await });
            }
            let remains = member.remains.take().map(|left| *left);
            let matter = remains.map_or_else(Matter::default, |left| left.matter);
            member.mass += matter.mass();
            if model.around.is_none() && remains.is_none() {
                // The gas between the stars gathers anywhere.
                member.at = model.patch.anywhere(model.extent, &mut model.dice);
                member.speed = model.currents.at(member.at);
            }
            let welcome = Welcome {
                home,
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
        actor: &mut ManagedActor<Started, Region, Supervising>,
        grant: Grant,
    ) -> Option<(ActorHandle, Gone)> {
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
            let at = model.patch.anywhere(model.extent, &mut model.dice);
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
        actor: &mut ManagedActor<Started, Region, Supervising>,
        enrol: Enrol,
    ) -> Option<(ActorHandle, Gone)> {
        let me = actor.handle().clone();
        let model = &mut actor.model;
        let (star, bulk) = (enrol.star, enrol.bulk);
        let home = model.home(&me, &self.habits).filter(|_| !model.gone);
        let Some(home) = home else {
            model.gas += bulk.matter;
            self.watch.report(Sighting::Faded(star));
            return model.strike(star).or_else(|| model.free(star));
        };
        let place = Place::new(home, model.taken, enrol);
        // A star that comes back is another actor, and needs a name that no
        // actor here ever had. The end of the one it was before may still
        // be on its way, and would be taken for its own.
        let name = format!("star-{star}-{}", model.taken);
        let supervised = ActorConfig::for_supervised_child(name, me, Some(self.broker.clone()))
            .ok()
            .map(|config| config.with_restart_limiter(Arc::clone(&PATIENCE)))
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
            trail: Some(Trail::straight(&enrol, Instant::now())),
            ..Member::default()
        };
        model.stars.insert(star, Box::new(member));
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
    /// for a new star, and one has dissolved.
    fn surround(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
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
            let moving: Errands = waiting
                .into_iter()
                .flatten()
                .filter_map(|star| model.send(star, cluster))
                .collect();
            Reply::pending(async move {
                // A decree may have gone out while it was starting.
                tell(&handle, Decree(laws)).await;
                run(moving).await;
            })
        });
        let count = self.watch.clone();
        region.mutate_on::<News>(move |actor, ctx| {
            count.count();
            let news = ctx.message().clone();
            actor.model.abroad.insert(news.from, (Instant::now(), news));
            Reply::ready()
        });
        let count = self.watch.clone();
        region.mutate_on::<Roamed>(move |actor, ctx| {
            count.count();
            let roamed = ctx.message().clone();
            let model = &mut actor.model;
            let Some(inner) = model.clusters.get_mut(&roamed.cluster) else {
                return Reply::ready();
            };
            inner.hub = roamed.hub;
            inner.closing = roamed.closing;
            let now = Instant::now();
            inner.heard = Some(now);
            let dark = roamed.dark.into_iter();
            inner.dark = dark
                .map(|(mark, star)| (mark.who, (now, mark, star)))
                .collect();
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

    /// Hears of the singularities of its clusters as soon as they turn, and
    /// of the stars of other patches that become part of one here.
    fn swallow(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
        let count = self.watch.clone();
        region.mutate_on::<Looms>(move |actor, ctx| {
            count.count();
            let Looms {
                cluster,
                mark,
                handle,
            } = ctx.message().clone();
            let (model, now) = (&mut actor.model, Instant::now());
            let Some(inner) = model.clusters.get_mut(&cluster) else {
                return Reply::ready();
            };
            inner.dark.insert(mark.who, (now, mark, handle));
            Reply::pending(run(model.dive(mark.who, mark.path.lasts, now)))
        });
        let count = self.watch.clone();
        region.mutate_on::<Absorb>(move |actor, ctx| {
            count.count();
            // A star of another patch has become part of one here.
            let fall = *ctx.message();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            let own = model.stars.get(&fall.into);
            let own = own.and_then(|member| member.handle.clone());
            let Some(into) = own.or_else(|| model.deep(fall.into)) else {
                model.gas += fall.bulk.matter;
                return Reply::ready();
            };
            Reply::pending(async move {
                let mut lost = Matter::default();
                carry(&into, fall, fall.bulk.matter, &mut lost).await;
                recover(Some(&me), lost).await;
            })
        });
    }

    /// Looks now and then at the marks of its stars: who meets whom, what
    /// they add up to, and what its gas has gathered into.
    fn survey(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
        let making = self.clone();
        region.mutate_on::<Survey>(move |actor, _| {
            making.watch.count();
            if actor.model.gone {
                return Reply::ready();
            }
            drop(actor.handle().send_after(Survey, TICK));
            actor.model.looks = actor.model.looks.saturating_add(1);
            if let Some(around) = actor.model.around.clone() {
                making.add_up(actor, around)
            } else {
                making.condense(actor)
            }
        });
    }

    /// Adds up what the stars of a cluster make of it, and tells the
    /// region around it. A cluster that has too few left, or whose middle
    /// is inside a heavier one, lets go of its stars, and stops when the
    /// last of them has left.
    fn add_up(
        &self,
        actor: &mut ManagedActor<Started, Region, Supervising>,
        around: ActorHandle,
    ) -> Work {
        let me = actor.handle().clone();
        let model = &mut actor.model;
        let now = Instant::now();
        let marks = model.marks(now);
        let living = marks.len();
        let gas = model.gas.mass();
        if living > 0 {
            let parts = marks.iter().map(|it| (it.well.body, it.well.speed));
            let parts: Vec<(Body, Point)> = parts.collect();
            model.hub = gathered(&parts).after(model.hub);
            // The gas lies among the stars and pulls as they do.
            model.hub.body.mass += gas;
        }
        let rivals = model.rivals(now);
        let swallowed = rivals
            .iter()
            .any(|it| it.body.mass > model.hub.body.mass && model.hub.joins(it));
        model.closing |= swallowed || model.looks > SETTLED && model.stars.len() < FEW;
        let mut errands = model.cross(&marks, now);
        errands.extend(model.release(&marks, &rivals, now));
        let dark = marks.iter().filter(|mark| mark.kind == Kind::Hole);
        let dark = dark.filter_map(|mark| {
            let member = model.stars.get(&mark.who)?;
            Some((*mark, member.handle.clone()?))
        });
        let dark = dark.collect();
        model.publish(Fabric::cluster(marks, model.hub, gas, now));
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
            dark,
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
            run(errands).await;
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
    /// of them at once. Then sees which stars meet, which are inside a cluster
    /// and which are close enough to found one.
    fn condense(&self, actor: &mut ManagedActor<Started, Region, Supervising>) -> Work {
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
        let (errands, news) = self.sort(actor);
        Box::pin(async move {
            run(errands).await;
            endowed(served, &me).await;
            for (ferry, news) in news {
                tell(&ferry, news).await;
            }
        })
    }

    /// Adds up the marks of the sky, and finds out what comes of them.
    fn sort(
        &self,
        actor: &mut ManagedActor<Started, Region, Supervising>,
    ) -> (Errands, Vec<(ActorHandle, News)>) {
        let model = &mut actor.model;
        if model.first.is_some() {
            return (Vec::new(), Vec::new());
        }
        let Some(sender) = model.fabric.clone() else {
            return (Vec::new(), Vec::new());
        };
        let now = Instant::now();
        let mut sites = model.sites(now);
        let (near, far, others) = model.beyond(now);
        let (inner, darker) = (model.dark(now), model.darker(now));
        let (mut errands, mut news) = (Vec::new(), Vec::new());
        // The marks take more room than all else here. So there is only one
        // list of them, and it is written where the last one was.
        sender.send_modify(|fabric| {
            let mut marks = fabric.masses.clear();
            let more = near.len() + (inner.len() + darker.len()).max(far.len() + sites.len());
            let room = model.stars.len() + more + others.len();
            if marks.capacity() < room {
                // A little more, so that this is not needed each time.
                marks.reserve_exact(room + room / 16);
            }
            model.note(&mut marks, now);
            let hole = |mark: &&Mark| mark.kind == Kind::Hole;
            if !model.ferries.is_empty() {
                let dark = marks.iter().filter(hole).chain(&inner).copied();
                let dark: Vec<Mark> = dark.collect();
                let own = Masses::new(marks);
                news = model.news(&own, &sites, &dark);
                marks = own.into();
            }
            let own = marks.len();
            // Whoever can meet a star here: what is close, and what is dark.
            marks.extend(near.iter().filter(|mark| !hole(mark)));
            marks.extend(inner);
            marks.extend(darker);
            errands = model.cross(&marks, now);
            marks.truncate(own);
            marks.extend(near);
            marks.extend(far);
            // They are looked up by their number.
            sites.extend(others);
            sites.sort_unstable_by_key(|site| site.cluster);
            fabric.weave(marks, sites, now);
        });
        let fabric = sender.borrow();
        errands.extend(model.capture(&fabric, now));
        errands.extend(model.part_with(fabric.masses.each(), now));
        self.gather(actor, &fabric, now);
        (errands, news)
    }

    /// Answers the onlooker: passes heat on, says where a star is, takes
    /// new laws and opens its books.
    fn serve(&self, region: &mut ManagedActor<Idle, Region, Supervising>) {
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
            let within: Vec<(ActorHandle, Pour)> = within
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
        let (count, habits) = (self.watch.clone(), self.habits.clone());
        region.mutate_on::<Decree>(move |actor, ctx| {
            count.count();
            let decree = *ctx.message();
            let me = actor.handle().clone();
            let model = &mut actor.model;
            model.laws = decree.0;
            model.home = None;
            let home = model.home(&me, &habits);
            // One that has yet to say that it started is told then.
            let stars = model.stars.values();
            let stars: Vec<ActorHandle> = stars.filter_map(|it| it.handle.clone()).collect();
            let clusters = model.clusters.values();
            let clusters: Vec<ActorHandle> = clusters.filter_map(|it| it.handle.clone()).collect();
            // Only the onlooker waits for an answer.
            let reply = model.around.is_none().then(|| ctx.reply_envelope());
            Reply::pending(async move {
                for cluster in &clusters {
                    tell(cluster, decree).await;
                }
                if let Some(home) = home {
                    for star in &stars {
                        tell(star, Settled(Arc::clone(&home))).await;
                    }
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

/// What the first stars have in common, where each of them is and how fast,
/// and who waits for them to shine.
type Lit = Option<(
    Arc<Home>,
    Vec<(ActorHandle, Point, Point)>,
    OutboundEnvelope,
)>;

/// Lights the first stars, and says so.
async fn shone(lit: Lit) {
    if let Some((home, stars, reply)) = lit {
        for (star, at, speed) in stars {
            let welcome = Welcome {
                home: Arc::clone(&home),
                at,
                speed,
                remains: None,
            };
            tell(&star, welcome).await;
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
        let home = self.home.clone()?;
        let (_, reply) = self.first.take()?.awaited?;
        let now = Instant::now();
        // They have been where they are until now, and feel each other as
        // soon as they shine.
        for member in self.stars.values_mut() {
            if let Some(trail) = &mut member.trail {
                trail.laid_at = now;
            }
        }
        self.publish(Fabric::sky(self.marks(now), Vec::new(), now));
        let lit = self.stars.values();
        let lit = lit.filter_map(|it| Some((it.handle.clone()?, it.at, it.speed)));
        Some((home, lit.collect(), reply))
    }

    /// The clusters in it, as they are now.
    fn sites(&self, now: Instant) -> Vec<Site> {
        let clusters = self.clusters.iter();
        clusters
            .map(|(cluster, inner)| Site {
                cluster: *cluster,
                hub: inner
                    .hub
                    .later(inner.heard.map_or(0.0, |at| between(at, now))),
                closing: inner.closing,
            })
            .collect()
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
async fn outward(gone: Option<(ActorHandle, Gone)>) {
    if let Some((around, gone)) = gone {
        tell(&around, gone).await;
    }
}

/// Gives gas to the stars that wait for it, the first to ask first, as
/// long as there is enough for a star.
fn endow(model: &mut Region) -> Vec<(ActorHandle, Matter)> {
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
async fn endowed(served: Vec<(ActorHandle, Matter)>, me: &ActorHandle) {
    let mut lost = Matter::default();
    for (star, matter) in served {
        carry(&star, Gathered(matter), matter, &mut lost).await;
    }
    recover(Some(me), lost).await;
}

#[cfg(test)]
mod tests {
    use super::{
        Body, Duration, Errand, Feeler, Inner, Instant, Kind, Member, News, Region, Trail, TICK,
    };
    use crate::space::Point;
    use acton_reactive::prelude::*;
    use acton_test::prelude::*;

    /// A star that has just said where it goes.
    fn member(handle: &ActorHandle, at: Point, speed: Point, mass: f64) -> Member {
        let trail = Trail {
            kind: Kind::Star,
            weight: mass,
            glow: 0.0,
            path: Feeler::straight(at, speed, 2.0),
            laid_at: Instant::now(),
            laid: 1,
        };
        Member {
            handle: Some(handle.clone()),
            trail: Some(trail),
            mass,
            ..Member::default()
        }
    }

    #[acton_test]
    async fn a_region_tells_the_lighter_of_two_that_run_into_each_other() {
        let mut app = ActonApp::launch_async().await;
        let handle = app.new_actor::<Region>().start().await;
        let mut region = Region::default();
        // The second comes straight for the first, and so does the third,
        // which is there a little later.
        for (star, x, speed, mass) in [
            (1, 0.5, 0.0, 1.0),
            (2, 0.488, 0.05, 0.4),
            (3, 0.514, -0.05, 0.4),
        ] {
            let one = member(&handle, (x, 0.5), (speed, 0.0), mass);
            region.stars.insert(star, Box::new(one));
        }
        let now = Instant::now();
        let errands = region.cross(&region.marks(now), now);
        let meets = errands.iter().filter_map(|(_, errand)| match errand {
            Errand::Meet(fuse, wait) => Some((fuse.star, *wait)),
            _ => None,
        });
        let meets: Vec<(u32, Duration)> = meets.collect();
        assert_eq!(meets.len(), 1, "{meets:?}");
        assert_eq!(meets[0].0, 1);
        assert!(meets[0].1 < Duration::from_millis(260), "{meets:?}");
        // Until then both are spoken for, and nobody is told twice.
        let fated = |star: u32| region.stars[&star].fated.is_some();
        assert!(fated(1) && fated(2) && !fated(3));
        assert!(region
            .cross(&region.marks(now), now)
            .iter()
            .all(|(_, errand)| !matches!(errand, Errand::Meet(..))));
        app.shutdown_all().await.expect("the runtime stops");
    }

    #[acton_test]
    async fn singularities_meet_whoever_looks_after_them() {
        let mut app = ActonApp::launch_async().await;
        let mut handles = Vec::new();
        for _ in 0..4 {
            handles.push(app.new_actor::<Region>().start().await);
        }
        let now = Instant::now();
        // Four that come straight for each other two by two: the first is
        // loose, two are in a cluster each, the last is in another patch.
        let hole = |nth: usize, x: f64, y: f64, speed: f64, mass: f64| {
            let mut one = member(&handles[nth], (x, y), (speed, 0.0), mass);
            one.trail.as_mut().expect("it has a mark").kind = Kind::Hole;
            one
        };
        let loose = hole(0, 0.5, 0.2, 0.04, 20.0);
        let inner = [
            hole(1, 0.51, 0.2, -0.04, 30.0),
            hole(2, 0.5, 0.8, 0.04, 5.0),
        ];
        let foreign = hole(3, 0.51, 0.8, -0.04, 9.0);
        let mark = |star: u32, one: &Member| one.trail.expect("a mark").mark(star, now);

        let mut sky = Region::default();
        sky.stars.insert(1, Box::new(loose.clone()));
        for (star, cluster, one) in [(2, 7, &inner[0]), (3, 8, &inner[1])] {
            sky.homes.insert(star, cluster);
            let handle = one.handle.clone().expect("it runs");
            let inner = Inner {
                heard: Some(now),
                dark: std::collections::BTreeMap::from([(star, (now, mark(star, one), handle))]),
                ..Inner::default()
            };
            sky.clusters.insert(cluster, inner);
        }
        sky.ferries.insert(1, handles[3].clone());
        let news = News {
            from: 1,
            dark: vec![mark(4, &foreign)],
            ..News::default()
        };
        sky.abroad.insert(1, (now, news));

        let mut met = sky.marks(now);
        met.extend(sky.dark(now));
        met.extend(sky.darker(now));
        assert_eq!(met.len(), 4);
        let errands = sky.cross(&met, now);
        let met = errands.iter().filter_map(|(told, errand)| match errand {
            Errand::Meet(fuse, _) => Some((told.id(), fuse.star, fuse.into.id())),
            _ => None,
        });
        let mut met: Vec<_> = met.collect();
        met.sort_by_key(|(_, stays, _)| *stays);
        let id = |nth: usize| handles[nth].id();
        assert_eq!(met, [(id(0), 2, id(1)), (id(2), 4, id(3))]);
        app.shutdown_all().await.expect("the runtime stops");
    }

    #[acton_test]
    async fn only_a_star_that_did_not_know_of_another_looks_again() {
        let mut app = ActonApp::launch_async().await;
        let handle = app.new_actor::<Region>().start().await;
        let mut region = Region::default();
        // A heavy one passes the first by, a good way off.
        let first = member(&handle, (0.5, 0.5), (0.0, 0.0), 0.4);
        region.stars.insert(1, Box::new(first));
        let heavy = member(&handle, (0.49, 0.508), (0.03, 0.0), 90.0);
        region.stars.insert(2, Box::new(heavy));
        let told = |region: &mut Region, now: Instant| {
            let errands = region.cross(&region.marks(now), now);
            let look = |(_, errand): &(_, Errand)| matches!(errand, Errand::Look);
            errands.iter().filter(|errand| look(errand)).count()
        };
        // Both have only just laid out their feelers.
        let now = Instant::now();
        assert_eq!(told(&mut region, now), 0);
        // The first did so long before the heavy one was there.
        for (star, later) in [(1, Duration::ZERO), (2, 3 * TICK)] {
            let trail = region.stars.get_mut(&star).and_then(|it| it.trail.as_mut());
            trail.expect("it is there").laid_at = now + later;
        }
        assert_eq!(told(&mut region, now + 3 * TICK), 1);
        app.shutdown_all().await.expect("the runtime stops");
    }

    #[test]
    fn a_star_that_is_no_more_is_kept_where_it_was() {
        let trail = Trail {
            kind: Kind::Star,
            weight: 1.0,
            glow: 0.0,
            path: Feeler::straight((0.2, 0.3), (0.0, 0.0), 1.0),
            laid_at: Instant::now(),
            laid: 1,
        };
        let (body, _) = trail.body(Instant::now());
        assert_eq!(
            body,
            Body {
                at: (0.2, 0.3),
                mass: 1.0
            }
        );
        let mut member = Member {
            trail: Some(trail),
            mass: 1.0,
            ..Member::default()
        };
        member.vanish();
        assert!(member.trail.is_none() && member.at == (0.2, 0.3));
    }
}

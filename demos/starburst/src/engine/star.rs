//! A star: an actor that owns its place, its velocity, its matter and its
//! heat, and lives by them.

use super::fabric::{between, seconds, Sense, View};
use super::messages::{
    Absorb, Arrived, Beat, Blow, Burst, Describe, Enrol, Fuse, Gather, Gathered, Gone, Heat, Heed,
    Left, Move, Remains, Settled, Shock, Stopped, Welcome, Where, Wind,
};
use super::watch::{Portrait, Sighting, Watch};
use super::{carry, recover, tell, Work};
use crate::dice::Dice;
use crate::flight::Feeler;
use crate::matter::Matter;
use crate::space::{length, plus, scaled, Body, Bulk, Extent, Point, SHORTEST};
use crate::stellar::{
    buried, burned, collapses, core, ending, forged, fuel, impact, might, overgrown, overloaded,
    remnant, rest, revived, spilt, stirred, thirst, Ending, Kind, Laws, Light, HAWKING, SWELLING,
};
use acton_reactive::prelude::*;
use acton_reactive::runtime::time::Instant;
use core::ops::AddAssign;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

/// How far along its life a star is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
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

/// What all the stars of a region have in common. They share the one, so
/// that each of them keeps to itself only what it is.
#[derive(Clone, Debug)]
pub struct Home {
    pub seed: u32,
    pub extent: Extent,
    pub laws: Laws,
    /// The number of the cluster, unless it is the sky.
    pub cluster: Option<u32>,
    /// The marks of all of them, as the region last added them up.
    pub view: View,
    /// The region that supervises them, and the sky, which is the last to
    /// take what nobody else is there to take.
    pub region: ActorHandle,
    pub sky: ActorHandle,
    pub habits: Behavior<Star>,
}

#[acton_actor]
pub struct Star {
    id: u32,
    life: u32,
    dice: Dice,
    // Its lifelong pace, from -1 for the quickest to 1 for the slowest.
    pace: f64,
    kind: Kind,
    matter: Matter,
    heat: f64,
    heated_at: Option<Instant>,
    // The heat it comes to if nothing happens to it, by what burns in it
    // and by the light of the stars around it.
    calm: f64,
    // How it shines: how wide it is, how bright and how hot outside. That
    // follows from all the above, so it changes whenever they do.
    light: Light,
    // The mass it has radiated away as a singularity, which still pulls.
    ghost: f64,
    // How far it is on its way to its end as a red giant, from 0 to 1.
    swell: f64,
    // The hydrogen it has burned since it formed.
    ash: f64,
    // Its two vectors: where it is and how fast it moves.
    at: Point,
    speed: Point,
    // Its feeler: the way it takes, and since when. It has reckoned with
    // everything that pulls on it, so it goes along there by itself until
    // it is at the end, or until something happens to it.
    path: Feeler,
    laid_at: Option<Instant>,
    // How many feelers it has laid out, and how many bodies it followed one
    // by one for the last.
    laid: u32,
    followed: u32,
    // What it shares with all the stars of its region.
    home: Option<Arc<Home>>,
    // How many stars its region had taken in before it.
    turn: u32,
    // It came to its region as it is, and does not form of gas there.
    joined: bool,
    stage: Stage,
    shocks: u32,
}

/// How many of its usual beats a star may look ahead, and how many seconds
/// at most.
const FORESIGHT: f64 = 4.0;
const FURTHEST: f64 = 3.6;

/// How many seconds a star looks ahead that cannot feel anything yet.
const BLIND: f64 = 0.3;

impl Star {
    /// The laws where it is.
    fn laws(&self) -> &Laws {
        static USUAL: LazyLock<Laws> = LazyLock::new(Laws::default);
        self.home.as_ref().map_or(&USUAL, |home| &home.laws)
    }

    /// The region that supervises it, until it leaves.
    fn region(&self) -> Option<ActorHandle> {
        let home = self.home.as_ref()?;
        (self.stage != Stage::Leaving).then(|| home.region.clone())
    }

    fn sky(&self) -> Option<ActorHandle> {
        Some(self.home.as_ref()?.sky.clone())
    }

    /// The number of its cluster, unless it is out in the sky.
    fn cluster(&self) -> Option<u32> {
        self.home.as_ref()?.cluster
    }

    /// Cools down to `now`, then takes in this much heat.
    fn warm(&mut self, heat: f64, now: Instant) {
        let since = self
            .heated_at
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        self.heat = self.laws().settled(self.heat, self.calm, since) + heat;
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
            path: self.path,
            light: self.light,
            mass: self.weight(),
            kind: self.kind,
            swell: self.swell,
        }
    }

    /// Where its feeler had it at some time.
    fn place(&self, when: Instant) -> Point {
        let Some(laid_at) = self.laid_at else {
            return self.at;
        };
        let early = between(when, laid_at);
        if early > 0.0 {
            plus(self.path.at, scaled(self.path.speed, -early))
        } else {
            self.path.by(between(laid_at, when)).0
        }
    }

    /// Goes to where its feeler has it by `now`.
    fn coast(&mut self, now: Instant) {
        if let Some(laid_at) = self.laid_at {
            (self.at, self.speed) = self.path.by(between(laid_at, now));
        }
    }

    /// Feels what is around it and lays out a feeler from where it is: the
    /// way it is going to take. A star that nothing much happens to looks
    /// far ahead, and one that something heavy pulls round only a little.
    fn plan(&mut self, now: Instant, most: f64) {
        let usual = self.laws().beat_of(self.pace).as_secs_f64();
        // What swells up or is about to explode is seen to change.
        let beats = if self.kind == Kind::Giant {
            1.0
        } else {
            FORESIGHT
        };
        let most = (usual * beats).min(FURTHEST).min(most);
        let home = self.home.clone();
        let extent = home
            .as_ref()
            .map_or_else(Extent::default, |home| home.extent);
        let sense = Sense {
            star: self.id,
            body: Body {
                at: self.at,
                mass: self.weight(),
            },
            speed: self.speed,
            ahead: most,
            sky: extent,
        };
        let felt = home
            .as_ref()
            .map(|home| home.view.feel(&sense, now, |when| self.place(when)));
        self.path = match &felt {
            Some(felt) if felt.drawn => {
                let least = SHORTEST.min(usual).min(most);
                felt.pulls.venture(self.speed, least, most, extent)
            }
            _ => Feeler::straight(self.at, self.speed, most.min(BLIND)),
        };
        self.laid_at = Some(now);
        self.laid = self.laid.wrapping_add(1);
        let felt = felt.map_or((0, 0.0), |felt| (felt.pulls.close().count(), felt.light));
        self.followed = u32::try_from(felt.0).unwrap_or(u32::MAX);
        let burning = if self.kind.burns() {
            rest(self.matter.mass())
        } else {
            0.0
        };
        let lit = if self.kind.heats() { felt.1 } else { 0.0 };
        self.calm = burning + lit;
    }

    /// The mark it leaves with its region, and the gas it gives off there.
    fn mark(&self, gas: Matter) -> Where {
        // Only in a cluster are others close enough to be lit.
        let shines = self.cluster().is_some() && self.kind.burns();
        Where {
            star: self.id,
            kind: self.kind,
            mass: self.matter.mass(),
            weight: self.weight(),
            glow: if shines {
                self.laws().radiance(self.heat)
            } else {
                0.0
            },
            path: self.path,
            laid_at: self.laid_at.unwrap_or_else(Instant::now),
            laid: self.laid,
            gas,
        }
    }

    /// Begins its life and says so.
    fn appear(&mut self, now: Instant, watch: &Watch) {
        self.stage = Stage::Alive;
        self.heated_at = Some(now);
        watch.report(Sighting::Formed {
            star: self.id,
            life: self.life,
        });
    }

    /// The mass of what is burned out in it.
    fn core(&self) -> f64 {
        core(self.kind, self.matter.mass(), self.ash)
    }

    /// The wind it blows in `share` of a beat. A star out in the sky has
    /// nobody to blow it at.
    fn blow(&mut self, share: f64) -> Matter {
        if self.kind.burns() && self.cluster().is_some() {
            let shed = self.laws().shed(self.matter.mass(), self.heat);
            self.matter.take(shed * share)
        } else {
            Matter::default()
        }
    }

    /// Lives through `share` of a beat by what it is, which may be several.
    /// A star burns the hydrogen of its core and swells up as a red giant
    /// when that is gone. At the end a massive one collapses, and a light
    /// one sheds its outer layers and settles as a white dwarf. What does
    /// not burn cools. A singularity radiates matter away and keeps its
    /// pull. Says whether it collapses now and hands back the gas it gave
    /// off.
    fn age(&mut self, share: f64, now: Instant) -> (bool, Matter) {
        self.warm(0.0, now);
        let mass = self.matter.mass();
        let mut gas = Matter::default();
        let collapses = match self.kind {
            Kind::Star => {
                let wanted = thirst(mass) * share;
                let fuel = fuel(self.matter.hydrogen, self.ash);
                let burnt = self.matter.burn(wanted.min(fuel));
                self.ash += burnt;
                self.swell = 0.0;
                if burnt < wanted {
                    // The rest of that time it swells.
                    self.kind = Kind::Giant;
                    self.swell = ((1.0 - burnt / wanted) * share / SWELLING).min(1.0);
                }
                false
            }
            Kind::Giant => {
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
                let buried = buried(mass, self.matter.hydrogen);
                if buried {
                    self.ash = self.bulk().ash;
                    self.kind = Kind::Giant;
                }
                // One that has gathered too much explodes after all.
                !buried && overgrown(Kind::Dwarf, mass)
            }
            Kind::Neutron => {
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

/// Lights the fuse of a star: its supernova follows in a moment.
fn ignite(actor: &mut ManagedActor<Started, Star>) {
    let model = &mut actor.model;
    if model.stage != Stage::Alive {
        return;
    }
    model.stage = Stage::Teetering;
    let laws = *model.laws();
    let wait = laws.fuse_of(&mut model.dice);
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
pub fn dice_of(seed: u32, star: u32, life: u32) -> Dice {
    Dice::new(u64::from(seed) << 40 ^ u64::from(life) << 24 ^ u64::from(star) ^ 0x5354_4152)
}

/// A star looks where it goes from here: it grows as old as it is by `now`,
/// lays out a new feeler, and shows that to whoever is looking and to its
/// region. That is all it ever does by itself, and it does so again when it
/// is at the end of the feeler. It looks ahead `most` seconds or less.
fn turn(actor: &mut ManagedActor<Started, Star>, watch: &Watch, now: Instant, most: f64) -> Work {
    let model = &mut actor.model;
    let usual = model.laws().beat_of(model.pace).as_secs_f64();
    // It last grew older when it laid out the feeler it comes along.
    let since = model.laid_at.map_or(0.0, |at| between(at, now));
    let share = since / usual.max(1e-6);
    let was = model.kind;
    let (collapses, mut gas) = model.age(share, now);
    if (was, model.kind) == (Kind::Giant, Kind::Dwarf) && gas.mass() > 0.0 {
        watch.report(Sighting::Shed {
            star: model.id,
            matter: gas,
        });
    }
    gas += model.blow(share);
    model.plan(now, most);
    watch.report(model.looks());
    let mark = model.mark(gas);
    // Its region rings when it is at the end of that.
    let (region, sky) = (model.region(), model.sky());
    if collapses {
        ignite(actor);
    }
    kindle(actor);
    Box::pin(async move {
        let mut lost = Matter::default();
        match &region {
            Some(region) => carry(region, mark, gas, &mut lost).await,
            None => lost = gas,
        }
        recover(sky.as_ref(), lost).await;
    })
}

/// A star is at the end of its feeler and lays out the next.
fn beat(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let count = watch.clone();
    star.mutate_on::<Beat>(move |actor, ctx| {
        count.count();
        let model = &mut actor.model;
        if !model.stage.lives() || ctx.message().0 != model.laid {
            return Reply::ready();
        }
        let now = Instant::now();
        let due = model.laid_at.unwrap_or(now) + seconds(model.path.lasts);
        count.beaten(now.saturating_duration_since(due));
        model.coast(now);
        turn(actor, &count, now, FURTHEST)
    });
    let count = watch.clone();
    star.mutate_on::<Heed>(move |actor, _| {
        count.count();
        let model = &mut actor.model;
        if !model.stage.lives() {
            return Reply::ready();
        }
        let now = Instant::now();
        model.coast(now);
        turn(actor, &count, now, FURTHEST)
    });
}

/// What happens to a star on its way. It cuts its feeler there and lays out
/// another, because it goes elsewhere from then on.
fn receive(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let count = watch.clone();
    star.mutate_on::<Wind>(move |actor, ctx| {
        count.count();
        actor.model.matter += ctx.message().matter;
        Reply::ready()
    });
    let count = watch.clone();
    star.mutate_on::<Shock>(move |actor, ctx| {
        count.count();
        let shock = *ctx.message();
        let model = &mut actor.model;
        model.matter += shock.matter;
        if !model.stage.lives() {
            return Reply::ready();
        }
        let now = Instant::now();
        model.shocks = model.shocks.saturating_add(1);
        model.coast(now);
        model.speed = plus(model.speed, shock.kick);
        if model.kind.heats() {
            model.warm(shock.heat, now);
        }
        turn(actor, &count, now, FURTHEST)
    });
    let count = watch.clone();
    star.mutate_on::<Heat>(move |actor, ctx| {
        count.count();
        let model = &mut actor.model;
        if !model.stage.lives() {
            return Reply::ready();
        }
        let now = Instant::now();
        model.warm(ctx.message().heat, now);
        model.coast(now);
        turn(actor, &count, now, FURTHEST)
    });
    let count = watch.clone();
    star.mutate_on::<Absorb>(move |actor, ctx| {
        count.count();
        let Absorb { mut bulk, kind, .. } = *ctx.message();
        let model = &mut actor.model;
        if !model.stage.lives() {
            // Whoever keeps what it leaves gets this as well.
            model.matter += bulk.matter;
            return Reply::ready();
        }
        let gas = bulk
            .matter
            .take(spilt(model.kind, kind) * bulk.matter.mass());
        let now = Instant::now();
        model.warm(0.0, now);
        model.coast(now);
        let impact = impact(
            (model.kind, model.matter.mass()),
            (kind, bulk.matter.mass()),
        );
        *model += bulk;
        if impact > 0.0 {
            model.heat = stirred(model.heat, impact);
            model.relight();
            count.report(Sighting::Flared {
                star: model.id,
                impact,
            });
        }
        let keeper = model.region().or_else(|| model.sky());
        let turned = turn(actor, &count, now, FURTHEST);
        Box::pin(async move {
            recover(keeper.as_ref(), gas).await;
            turned.await;
        })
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
        model.coast(Instant::now());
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
            heat: model.laws().blast(mass),
            might: might(core),
            matter,
        };
        let (region, sky) = (model.region(), model.sky());
        Reply::pending(async move {
            let mut lost = Matter::default();
            if let Some(region) = &region {
                carry(region, burst, matter, &mut lost).await;
            }
            recover(sky.as_ref(), lost).await;
            // Its region starts another in its place once this one has
            // stopped.
            tell(&me, SystemSignal::Terminate).await;
        })
    });
}

/// Follows new laws and describes itself when asked.
fn attend(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let count = watch.clone();
    star.mutate_on::<Settled>(move |actor, ctx| {
        count.count();
        actor.model.home = Some(Arc::clone(&ctx.message().0));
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
            bound: model.cluster().map(|cluster| (cluster, model.turn)),
            kind: model.kind,
            matter: model.matter,
            core: model.core(),
            ghost: model.ghost,
            speed: length(model.speed),
            heat: model.heat,
            light: model.light,
            blast: model.laws().blast(model.matter.mass()),
            beats: model.laid,
            shocks: model.shocks,
            neighbours: model.followed,
            name,
        };
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(portrait).await })
    });
}

/// How hot a star is that has just gathered this much matter: not yet
/// as hot as it will get.
pub fn newborn(matter: Matter) -> f64 {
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
        let (region, sky) = (model.region(), model.sky());
        async move {
            let mut lost = matter;
            if let Some(region) = region {
                lost = Matter::default();
                // A cluster that dissolved is gone before its last stars.
                carry(&region, stopped, matter, &mut lost).await;
            }
            recover(sky.as_ref(), lost).await;
        }
    });
}

/// Everything a star can do, free or in a cluster. All the stars of a sky
/// share this, and keep to themselves only what they are.
pub fn habits(watch: &Watch) -> Behavior<Star> {
    Behavior::new(|star| {
        announce(star);
        farewell(star, watch);
        roam(star, watch);
        fuse(star, watch);
        settle(star, watch);
        beat(star, watch);
        receive(star, watch);
        explode(star, watch);
        attend(star, watch);
    })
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
        let Some(region) = model.region() else {
            return Reply::ready();
        };
        model.stage = Stage::Leaving;
        let now = Instant::now();
        model.warm(0.0, now);
        model.coast(now);
        let star = model.id;
        let enrol = Enrol {
            star,
            life: model.life,
            kind: model.kind,
            bulk: model.bulk(),
        };
        model.matter = Matter::default();
        let (watch, sky) = (watch.clone(), model.sky());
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
                recover(sky.as_ref(), lost).await;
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
        let (region, sky) = (model.region(), model.sky());
        model.stage = Stage::Leaving;
        let now = Instant::now();
        model.warm(0.0, now);
        model.coast(now);
        let (star, bulk, kind) = (model.id, model.bulk(), model.kind);
        model.matter = Matter::default();
        watch.report(Sighting::Merged { star, into: other });
        Reply::pending(async move {
            let mut lost = Matter::default();
            carry(
                &into,
                Absorb {
                    into: other,
                    bulk,
                    kind,
                },
                bulk.matter,
                &mut lost,
            )
            .await;
            recover(sky.as_ref(), lost).await;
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
#[derive(Debug)]
pub struct Place {
    home: Arc<Home>,
    star: u32,
    turn: u32,
    // How often a star here has begun a life.
    life: AtomicU32,
    // The star as it joined, or as the region formed it, until it starts.
    first: Mutex<Option<Box<(Kind, Bulk)>>>,
}

impl Place {
    pub fn new(home: Arc<Home>, turn: u32, first: Enrol) -> Self {
        Self {
            home,
            star: first.star,
            turn,
            life: AtomicU32::new(first.life),
            first: Mutex::new(Some(Box::new((first.kind, first.bulk)))),
        }
    }

    /// How to build the star of this place, each time its region starts
    /// one: first the star that joined, then whatever comes after it.
    pub fn blueprint(self) -> impl Fn(&mut ManagedActor<Idle, Star>) + Send + Sync + 'static {
        move |star| {
            let life = self.life.fetch_add(1, Ordering::Relaxed);
            let first = self
                .first
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            let mut dice = dice_of(self.home.seed, self.star, life);
            let model = &mut star.model;
            model.id = self.star;
            model.life = life;
            model.pace = dice.swing();
            model.dice = dice;
            model.home = Some(Arc::clone(&self.home));
            model.turn = self.turn;
            model.joined = first.is_some();
            if let Some((kind, bulk)) = first.map(|first| *first) {
                model.kind = kind;
                model.matter = bulk.matter;
                model.heat = bulk.heat;
                model.ghost = bulk.ghost;
                model.swell = bulk.swell;
                model.ash = bulk.ash;
                model.at = bulk.at;
                model.speed = bulk.speed;
            }
            star.follow(&self.home.habits);
        }
    }
}

/// Tells its region the handle of a star that started.
fn announce(star: &mut ManagedActor<Idle, Star>) {
    star.after_start(|actor| {
        let arrived = Arrived {
            star: actor.model.id,
            handle: actor.handle().clone(),
        };
        let region = actor.model.region();
        async move {
            if let Some(region) = region {
                tell(&region, arrived).await;
            }
        }
    });
}

/// Begins to live. A star that joined goes on as it was. One that is
/// started where another stopped goes on from there: as what that one
/// left, or as a new star once it has gathered gas.
fn settle(star: &mut ManagedActor<Idle, Star>, watch: &Watch) {
    let seen = watch.clone();
    star.mutate_on::<Welcome>(move |actor, ctx| {
        seen.count();
        let Welcome {
            home,
            at,
            speed,
            remains,
        } = ctx.message().clone();
        let me = actor.handle().clone();
        let model = &mut actor.model;
        model.home = Some(home);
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
            return awake(actor, &seen);
        }
        let rank = model.dice.roll();
        let gather = Gather {
            star: model.id,
            mass: model.laws().appetite(rank),
            handle: me,
        };
        let region = model.region();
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
        awake(actor, &seen)
    });
}

/// Lights a star. It looks ahead for a part of its beat only, so that those
/// that begin together do not go on in step.
fn awake(actor: &mut ManagedActor<Started, Star>, watch: &Watch) -> Work {
    let model = &mut actor.model;
    let now = Instant::now();
    model.appear(now, watch);
    let share = model.dice.roll();
    let first = model.laws().beat_of(model.pace).mul_f64(share);
    turn(actor, watch, now, first.as_secs_f64().max(0.02))
}

#[cfg(test)]
mod tests {
    use super::{Bulk, Duration, Instant, Kind, Matter, Star};

    #[test]
    fn a_star_without_hydrogen_swells_up_before_it_ends() {
        let burnt_out = |mass: f64| Star {
            matter: Matter {
                hydrogen: 0.45 * mass,
                helium: 0.55 * mass,
                metals: 0.0,
            },
            ash: 0.3 * mass,
            heat: 0.82,
            calm: 0.85,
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
        assert!(collapses && was == [Kind::Giant; 6], "{was:?}");
        assert!((heavy.swell - 1.0).abs() < 1e-9);
        // It gives off no less light, but its surface has cooled.
        assert!(heavy.heat > 0.8 && heavy.light.temperature < 3500.0);
        assert!(heavy.light.luminosity > 100.0 && heavy.light.radius > 50.0);
        let mut light = burnt_out(0.6);
        let (was, collapses) = life(&mut light);
        assert!(!collapses && was.len() == 6, "{was:?}");
        assert_eq!((light.kind, was[4]), (Kind::Dwarf, Kind::Giant));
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
    fn one_long_beat_does_to_a_star_what_four_short_ones_do() {
        let begins = Instant::now();
        let after = |matter: Matter, ash: f64, beats: u32, share: f64| {
            let mut star = Star {
                matter,
                ash,
                heat: 0.1,
                heated_at: Some(begins),
                calm: 0.7,
                ..Star::default()
            };
            for beat in 1..=beats {
                let now = begins + Duration::from_secs_f64(0.9 * share * f64::from(beat));
                star.age(share, now);
            }
            star
        };
        // One that burns on, and one whose fuel runs out on the way.
        let short = Matter {
            hydrogen: 0.61,
            helium: 0.4,
            metals: 0.0,
        };
        for (matter, ash) in [(Matter::pristine(1.0), 0.0), (short, 0.4)] {
            let (one, four) = (after(matter, ash, 1, 4.0), after(matter, ash, 4, 1.0));
            assert_eq!(one.kind, four.kind);
            for (one, four) in [
                (one.heat, four.heat),
                (one.ash, four.ash),
                (one.swell, four.swell),
                (one.matter.hydrogen, four.matter.hydrogen),
            ] {
                assert!((one - four).abs() < 1e-9, "{one} and {four}");
            }
        }
        assert!(after(short, 0.4, 1, 4.0).swell > 0.0);
    }
}

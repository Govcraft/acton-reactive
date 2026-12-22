//! What the actors say to each other. All matter that changes hands does so
//! in one of these.

use super::star::Home;
use super::watch::Portrait;
use crate::flight::Feeler;
use crate::marks::Mark;
use crate::matter::Matter;
use crate::patch::Borders;
use crate::space::{Bulk, Gathering, Point};
use crate::stellar::{Kind, Laws};
use acton_reactive::prelude::*;
use acton_reactive::runtime::time::Instant;
use std::sync::Arc;

/// A star is at the end of its feeler. Its region rings for it then. Says
/// how often the star had laid one out by then, because one that has turned
/// off its way since is not there.
#[acton_message]
#[derive(Copy)]
pub struct Beat(pub u32);

/// A region's timer: by now the feelers of some of its stars have ended.
/// Says which moment it was set for.
#[acton_message]
#[derive(Copy)]
pub struct Chime(pub u32);

/// The mark a star leaves with its region: what it is, how heavy, and the
/// way it takes until it says so again.
#[acton_message]
#[derive(Copy)]
pub struct Where {
    pub star: u32,
    pub kind: Kind,
    // The matter it holds.
    pub mass: f64,
    // How hard it pulls, and how it shines on others.
    pub weight: f64,
    pub glow: f64,
    pub path: Feeler,
    pub laid_at: Instant,
    // How often it has laid one out.
    pub laid: u32,
    // What it gave off on its way here: its wind, or the layers it shed.
    pub gas: Matter,
}

/// A region tells a star that another passes closer by than it can have
/// reckoned with, so it is to look again where it goes.
#[acton_message]
pub struct Heed;

/// A region tells a star of its own to move to another: into a cluster
/// inside it, or out of one that has no hold on it any more.
#[acton_message]
pub struct Move {
    pub to: ActorHandle,
    // The number of the cluster it moves into.
    pub cluster: Option<u32>,
}

/// A star is moving, and is no longer supervised here. Says which actor
/// that was, because the star may be back as another one by the time this
/// arrives.
#[acton_message]
pub struct Left {
    pub star: u32,
    pub actor: Ern,
    pub cluster: Option<u32>,
}

/// A star hands itself over to the region it moves to.
#[acton_message]
#[derive(Copy, PartialEq)]
pub struct Enrol {
    pub star: u32,
    pub life: u32,
    pub kind: Kind,
    pub bulk: Bulk,
}

/// Gas that falls onto a star.
#[acton_message]
#[derive(Copy)]
pub struct Wind {
    pub matter: Matter,
}

/// A supernova reaches a star: heat, matter, and a push.
#[acton_message]
#[derive(Copy)]
pub struct Shock {
    pub heat: f64,
    pub matter: Matter,
    pub kick: Point,
}

/// A star exploded and gives its region all it throws off.
#[acton_message]
#[derive(Copy)]
pub struct Burst {
    pub star: u32,
    pub at: Point,
    pub heat: f64,
    // How many times as far and as hard as a nova it strikes.
    pub might: f64,
    pub matter: Matter,
}

/// A cluster tells the region around it of an explosion inside, for the
/// stars out there that are near.
#[acton_message]
#[derive(Copy, PartialEq)]
pub struct Blast {
    pub at: Point,
    pub heat: f64,
    pub might: f64,
}

/// The borders of the patches are here from now on.
#[acton_message]
#[derive(Copy)]
pub struct Divide(pub Borders);

/// An explosion in another patch of the sky, for the stars here that are
/// near.
#[acton_message]
#[derive(Copy)]
pub struct Aftershock(pub Blast);

/// The region two stars are in tells one that it met the other and is
/// to become part of it.
#[acton_message]
pub struct Fuse {
    pub star: u32,
    pub into: ActorHandle,
}

/// A star gives everything it is to the star it met.
#[acton_message]
#[derive(Copy, PartialEq)]
pub struct Absorb {
    // Which star that is.
    pub into: u32,
    pub bulk: Bulk,
    // What it was.
    pub kind: Kind,
}

/// A star is no more, and nothing is to be started in its place. Goes
/// outwards to the sky, which hands out the numbers of stars. Says which
/// cluster the star was in, because its number may have gone to another
/// star by the time this arrives.
#[acton_message]
#[derive(Copy)]
pub struct Gone {
    pub star: u32,
    pub cluster: Option<u32>,
}

/// A star stopped and leaves its region what it still held.
#[acton_message]
#[derive(Copy)]
pub struct Stopped {
    pub star: u32,
    pub remains: Remains,
}

/// What is left of a star: what the one started in its place begins as,
/// or only gas.
#[derive(Clone, Copy, Debug, Default)]
pub struct Remains {
    pub kind: Kind,
    pub matter: Matter,
    pub ash: f64,
    pub ghost: f64,
}

/// Heat from the onlooker.
#[acton_message]
#[derive(Copy)]
pub struct Heat {
    pub heat: f64,
}

/// A star's own timer: its fuse has run out.
#[acton_message]
pub struct Blow;

#[acton_message]
pub struct Describe;

impl Request for Describe {
    type Response = Portrait;
}

/// A star started and tells its region its handle.
#[acton_message]
pub struct Arrived {
    pub star: u32,
    pub handle: ActorHandle,
}

/// A region tells a star it started what holds there by now, and one that
/// it started again where the star before it was, how that moved and what
/// it left.
#[acton_message]
pub struct Welcome {
    pub home: Arc<Home>,
    pub at: Point,
    pub speed: Point,
    pub remains: Option<Remains>,
}

/// New laws, for everyone.
#[acton_message]
#[derive(Copy)]
pub struct Decree(pub Laws);

#[acton_message]
pub struct Decreed;

/// What holds in the region of a star from now on.
#[acton_message]
pub struct Settled(pub Arc<Home>);

impl Request for Decree {
    type Response = Decreed;
}

/// The onlooker pours heat into some stars. A region passes it on to
/// its stars and to the clusters in it that have the others.
#[acton_message]
pub struct Pour {
    pub stars: Vec<u32>,
    pub heat: f64,
}

#[acton_message]
pub struct Find(pub u32);

/// Where a star is to be found.
#[acton_message]
pub enum Found {
    /// Here it is.
    Star(ActorHandle),
    /// This cluster knows.
    Within(ActorHandle),
    /// No star has that number.
    Nobody,
}

impl Request for Find {
    type Response = Found;
}

/// A star that forms asks its region for gas.
#[acton_message]
pub struct Gather {
    pub star: u32,
    pub mass: f64,
    pub handle: ActorHandle,
}

#[acton_message]
#[derive(Copy)]
pub struct Gathered(pub Matter);

/// Matter nobody holds any more.
#[acton_message]
#[derive(Copy)]
pub struct Fallback(pub Matter);

/// A cluster started and tells the region around it its handle.
#[acton_message]
pub struct Opened {
    pub cluster: u32,
    pub handle: ActorHandle,
}

/// A cluster tells the region around it what its stars add up to.
#[acton_message]
pub struct Roamed {
    pub cluster: u32,
    pub hub: Gathering,
    pub closing: bool,
    // Its singularities, since those meet the ones of other clusters.
    pub dark: Vec<(Mark, ActorHandle)>,
}

/// A singularity in a cluster has laid out a new feeler, which may cross
/// that of one outside.
#[acton_message]
pub struct Looms {
    pub cluster: u32,
    pub mark: Mark,
    pub handle: ActorHandle,
}

/// A cluster has gas enough for a new star and asks for a number no
/// star has.
#[acton_message]
#[derive(Copy)]
pub struct Want {
    pub cluster: u32,
    pub stars: u32,
}

/// The answer: a number for a new star.
#[acton_message]
#[derive(Copy)]
pub struct Grant {
    pub star: u32,
    pub life: u32,
}

/// A cluster lost its last star and stops. The region around it takes
/// its gas.
#[acton_message]
#[derive(Copy)]
pub struct Dissolved {
    pub cluster: u32,
    pub matter: Matter,
}

/// A region's own timers: time for gas to fall onto its stars, and time
/// to look at what its stars add up to.
#[acton_message]
pub struct Rain;

#[acton_message]
pub struct Survey;

/// Asks the sky to let its first stars shine as soon as so many of them
/// have started.
#[acton_message]
pub struct FirstLight(pub u32);

/// They shine.
#[acton_message]
pub struct Lights;

impl Request for FirstLight {
    type Response = Lights;
}

#[acton_message]
pub struct Audit;

/// What a region holds: its gas, the mass and number of its stars, and
/// the clusters in it with the number of theirs.
#[acton_message]
pub struct Ledger {
    pub gas: Matter,
    pub stars: f64,
    pub members: u32,
    pub bound: u32,
    pub clusters: Vec<ActorHandle>,
}

impl Request for Audit {
    type Response = Ledger;
}

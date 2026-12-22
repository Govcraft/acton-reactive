//! The field of a region: the marks its stars left there, added up.
//!
//! No star tells another where it is. Each leaves a mark with its region,
//! and the region weaves all of them into one fabric now and then. A star
//! feels that where it is, and what it feels bends its way. Only the region
//! ever writes its fabric, and nothing that has to be kept, like matter, is
//! taken from it.

use crate::flight::{Feeler, Pulls};
use crate::marks::{Mark, Masses};
use crate::space::{Body, Extent, Gathering, Point, GRAIN};
use crate::stellar::Kind;
use acton_reactive::runtime::sync::watch::Receiver;
use acton_reactive::runtime::time::Instant;
use std::time::Duration;

/// What the number of a cluster is told apart from that of a star by, among
/// the marks of the sky.
const SITE: u32 = 1 << 31;

/// Whose mark the gas of a cluster is.
const CLOUD: u32 = 1 << 30;

/// For how long a cluster is taken to go straight on, in seconds.
const STEADY: f64 = 1.0;

/// How many seconds lie between two instants, and none if the second is not
/// the later one.
pub fn between(before: Instant, after: Instant) -> f64 {
    after.saturating_duration_since(before).as_secs_f64()
}

/// A cluster, as the sky knows it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Site {
    pub cluster: u32,
    pub hub: Gathering,
    // It takes in no more stars.
    pub closing: bool,
}

impl Site {
    fn mark(&self) -> Mark {
        let well = self.hub.well();
        Mark {
            who: SITE | self.cluster,
            kind: Kind::Star,
            well,
            glow: 0.0,
            path: Feeler::straight(well.body.at, well.speed, STEADY),
            gone: 0.0,
        }
    }
}

/// Everything there is in a region, as it was when this was drawn.
#[derive(Clone, Debug, Default)]
pub struct Fabric {
    pub drawn: Option<Instant>,
    pub masses: Masses,
    // The clusters in it, by number.
    pub sites: Vec<Site>,
    // What its stars add up to, if it is a cluster.
    pub hub: Option<Gathering>,
}

impl Fabric {
    /// The field of the sky: its free stars, and each cluster as one body.
    pub fn sky(marks: Vec<Mark>, sites: Vec<Site>, now: Instant) -> Self {
        let mut fabric = Self::default();
        fabric.weave(marks, sites, now);
        fabric
    }

    /// Weaves the field of the sky anew where the last one was.
    pub fn weave(&mut self, mut marks: Vec<Mark>, sites: Vec<Site>, now: Instant) {
        marks.extend(sites.iter().map(Site::mark));
        self.masses.renew(marks);
        self.sites = sites;
        self.drawn = Some(now);
    }

    /// The field of a cluster: its stars and its gas.
    pub fn cluster(mut marks: Vec<Mark>, hub: Gathering, gas: f64, now: Instant) -> Self {
        if gas > 0.0 {
            let mut well = hub.well();
            well.body.mass = gas;
            marks.push(Mark {
                who: CLOUD,
                kind: Kind::Star,
                well,
                glow: 0.0,
                path: Feeler::straight(well.body.at, well.speed, STEADY),
                gone: 0.0,
            });
        }
        Self {
            drawn: Some(now),
            masses: Masses::new(marks),
            sites: Vec::new(),
            hub: Some(hub),
        }
    }

    /// How many seconds old it is.
    pub fn age(&self, now: Instant) -> f64 {
        self.drawn.map_or(0.0, |at| between(at, now))
    }

    pub fn site(&self, cluster: u32) -> Option<&Site> {
        let nth = self.sites.binary_search_by_key(&cluster, |it| it.cluster);
        self.sites.get(nth.ok()?)
    }

    /// All the mass in it.
    pub fn mass(&self) -> f64 {
        self.masses.whole().body.mass
    }
}

/// What a star can feel: the field of its region, and that of the sky
/// around it if it is in a cluster.
#[derive(Clone, Debug)]
pub struct View {
    pub around: Receiver<Fabric>,
    pub outside: Option<(u32, Receiver<Fabric>)>,
}

/// A star that feels where it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sense {
    pub star: u32,
    pub body: Body,
    pub speed: Point,
    // For how many seconds it wants to know its way.
    pub ahead: f64,
    pub sky: Extent,
}

/// What a star feels.
#[derive(Clone, Copy, Debug)]
pub struct Felt {
    pub pulls: Pulls,
    // How much warmer the light of the others keeps it.
    pub light: f64,
    // Whether there was anything to feel at all yet.
    pub drawn: bool,
}

impl View {
    /// Feels everything that pulls on a star and shines on it now. `was`
    /// tells where the star was at an earlier time: there its own mark is.
    pub fn feel(&self, sense: &Sense, now: Instant, was: impl Fn(Instant) -> Point) -> Felt {
        let star = sense.star;
        let mut pulls = Pulls::on(sense.body, sense.speed, sense.ahead);
        let mut light = 0.0;
        let around = self.around.borrow();
        if let Some(drawn) = around.drawn {
            let ago = between(drawn, now);
            let own = (|who| who == star, was(drawn));
            around.masses.sense(&mut pulls, ago, own, |mark, square| {
                light += mark.glow / (1.0 + square / (GRAIN * GRAIN));
            });
            if let Some(hub) = around.hub {
                pulls.stir(hub.later(ago));
            }
        }
        // What holds itself together does not expand. Did a cluster count
        // its own mass, it would push itself to the edge of the sky, the
        // harder the heavier the singularity in it.
        let in_all = self.outside.as_ref().map_or_else(
            || around.mass(),
            |(cluster, outside)| {
                let outside = outside.borrow();
                let site = outside.site(*cluster).map(|site| site.hub.body);
                if outside.drawn.is_some() {
                    let own = |who| who == SITE | *cluster || who == star;
                    let at = site.map_or(sense.body.at, |body| body.at);
                    let ago = outside.age(now);
                    outside.masses.sense(&mut pulls, ago, (own, at), |_, _| {});
                }
                (outside.mass() - site.map_or(0.0, |body| body.mass)).max(0.0)
            },
        );
        pulls.space(sense.sky, in_all);
        Felt {
            pulls,
            light,
            drawn: around.drawn.is_some(),
        }
    }
}

/// The time so many seconds are, and none for what is no time.
pub fn seconds(so_many: f64) -> Duration {
    Duration::try_from_secs_f64(so_many).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use super::{Fabric, Sense, Site, View};
    use crate::space::{plus, scaled, Body, Extent, Gathering, Point};
    use acton_reactive::runtime::sync::watch::channel;
    use acton_reactive::runtime::time::Instant;

    #[test]
    fn a_heavy_cluster_drifts_to_the_middle_of_the_sky_and_not_to_its_edge() {
        let sky = Extent {
            wide: 1.6,
            tall: 1.0,
        };
        let hub = |at: Point, mass: f64| Gathering {
            body: Body { at, mass },
            radius: 0.05,
            ..Gathering::default()
        };
        // A star in the very middle of a cluster is pulled by nothing in it.
        let at = (1.3, 0.8);
        let sense = Sense {
            star: 1,
            body: Body { at, mass: 0.4 },
            ahead: 1.0,
            sky,
            ..Sense::default()
        };
        let now = Instant::now();
        let pulled = |own: f64, other: Option<Gathering>| {
            let sites = [Some(hub(at, own)), other];
            let sites = (1..).zip(sites.into_iter().flatten());
            let sites = sites.map(|(cluster, hub)| Site {
                cluster,
                hub,
                closing: false,
            });
            let (_sky, outside) = channel(Fabric::sky(Vec::new(), sites.collect(), now));
            let inside = Fabric::cluster(Vec::new(), hub(at, own), own, now);
            let (_cluster, around) = channel(inside);
            let view = View {
                around,
                outside: Some((1, outside)),
            };
            let felt = view.feel(&sense, now, |_| at);
            // Where it goes in a while, if it starts at rest.
            let path = felt.pulls.venture((0.0, 0.0), 1.0, 1.0, sky);
            plus(path.to, scaled(at, -1.0))
        };
        let (light, heavy) = (pulled(50.0, None), pulled(5000.0, None));
        assert!(light.0 < 0.0 && light.1 < 0.0, "{light:?}");
        assert!(heavy.0 < 0.0 && heavy.1 < 0.0, "{heavy:?}");
        // Another one draws it closer.
        let other = pulled(5000.0, Some(hub((0.9, 0.6), 1000.0)));
        assert!(other.0 < heavy.0, "{other:?} {heavy:?}");
    }
}

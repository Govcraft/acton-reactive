//! Where the stars are. Three galaxies of clusters of stars, laid out from
//! a seed, and for every star the neighbours its light and matter reach.
//!
//! Positions are in the plane of a galaxy, with the core at the origin
//! and the rim about one unit away. How a galaxy is drawn on a screen is
//! up to whoever draws it.

use crate::dice::Dice;
use core::f64::consts::{PI, TAU};

/// How a cluster looks after its stars. Each matches an Acton supervision
/// strategy of the same name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Care {
    /// A star that ends is replaced. Its siblings burn on.
    OneForOne,
    /// When one star ends, the whole cluster collapses and forms again.
    OneForAll,
    /// A star that ends takes every star formed after it along.
    RestForOne,
}

/// The number of galaxies in every sky.
pub const GALAXIES: u32 = 3;

/// How many of a star's neighbours share its cluster, and how many are
/// the nearest stars of other clusters.
const NEAR: usize = 3;
const FAR: usize = 2;

/// A point in the plane of a galaxy.
pub type Point = (f64, f64);

/// The stars of three galaxies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sky {
    clusters_each: u32,
    crowd: u32,
    centres: Vec<Point>,
    homes: Vec<Point>,
    links: Vec<Vec<u32>>,
    grain: f64,
}

fn index(number: u32) -> usize {
    usize::try_from(number).unwrap_or(usize::MAX)
}

fn number(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

fn apart(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Where the cluster of this rank sits in a galaxy of this shape.
/// `rank` runs from 0 at the core to 1 at the rim.
fn seat(galaxy: u32, order: u32, rank: f64, dice: &mut Dice) -> Point {
    let (radius, angle) = match galaxy {
        // Two arms winding out from the core.
        0 => {
            let radius = 0.9f64.mul_add(rank.powf(0.75), 0.1);
            let arm = f64::from(order % 2) * PI;
            (
                0.03f64.mul_add(dice.bell(), radius),
                0.16f64.mul_add(
                    dice.bell(),
                    2.4f64.mul_add(3.0f64.mul_add(radius, 1.0).ln(), arm),
                ),
            )
        }
        // A bright core inside a ring.
        1 => {
            let turn = TAU * dice.roll();
            if order.is_multiple_of(4) {
                (0.2 * dice.roll().sqrt(), turn)
            } else {
                (0.06f64.mul_add(dice.bell(), 0.78), turn)
            }
        }
        // A swarm, densest at the middle.
        _ => (0.92f64.mul_add(rank.powf(0.7), 0.04), TAU * dice.roll()),
    };
    let radius = radius.clamp(0.0, 1.05);
    (radius * angle.cos(), radius * angle.sin())
}

/// The indices of the `count` stars nearest to `from` among `among`.
fn nearest(
    homes: &[Point],
    from: usize,
    among: impl Iterator<Item = usize>,
    count: usize,
) -> Vec<usize> {
    let mut found: Vec<(f64, usize)> = among
        .filter(|other| *other != from)
        .map(|other| (apart(homes[from], homes[other]), other))
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    found.truncate(count);
    found.into_iter().map(|(_, other)| other).collect()
}

impl Sky {
    /// Lays out a sky of about `stars` stars, `crowd` to a cluster. Each
    /// galaxy gets at least two clusters and each cluster at least four
    /// stars, so every star has neighbours of both kinds.
    pub fn new(stars: u32, crowd: u32, seed: u32) -> Self {
        let crowd = crowd.clamp(4, 64);
        let clusters_each = (stars / (crowd * GALAXIES)).clamp(2, 4096);
        let mut dice = Dice::new(u64::from(seed) ^ 0x5741_5253_4b59_0000);
        let spread = 0.55 / f64::from(clusters_each).sqrt();
        let mut centres = Vec::new();
        let mut homes = Vec::new();
        for galaxy in 0..GALAXIES {
            for order in 0..clusters_each {
                let rank = (f64::from(order) + dice.roll()) / f64::from(clusters_each);
                let centre = seat(galaxy, order, rank, &mut dice);
                centres.push(centre);
                for _ in 0..crowd {
                    homes.push((
                        spread.mul_add(dice.bell(), centre.0),
                        spread.mul_add(dice.bell(), centre.1),
                    ));
                }
            }
        }
        let mut sky = Self {
            clusters_each,
            crowd,
            centres,
            homes,
            links: Vec::new(),
            grain: 1.0,
        };
        sky.link();
        sky
    }

    /// Gives every star its neighbours: the nearest stars of its own
    /// cluster and the nearest of the other clusters in its galaxy. If one
    /// star reaches another, the other reaches it back.
    fn link(&mut self) {
        let stars = self.homes.len();
        let (crowd, each) = (
            index(self.crowd),
            index(self.clusters_each) * index(self.crowd),
        );
        let mut links = vec![Vec::new(); stars];
        let mut closest = 0.0;
        for star in 0..stars {
            let galaxy = star / each * each..(star / each + 1) * each;
            let cluster = star / crowd * crowd..(star / crowd + 1) * crowd;
            let near = nearest(&self.homes, star, cluster.clone(), NEAR);
            closest += near
                .first()
                .map_or(0.0, |other| apart(self.homes[star], self.homes[*other]));
            let far = nearest(
                &self.homes,
                star,
                galaxy.filter(|other| !cluster.contains(other)),
                FAR,
            );
            for other in near.into_iter().chain(far) {
                links[star].push(number(other));
                links[other].push(number(star));
            }
        }
        for reached in &mut links {
            reached.sort_unstable();
            reached.dedup();
        }
        self.links = links;
        self.grain = (closest / f64::from(number(stars.max(1)))).max(1e-6);
    }

    /// The number of stars.
    pub fn stars(&self) -> u32 {
        number(self.homes.len())
    }

    /// The number of clusters.
    pub fn clusters(&self) -> u32 {
        number(self.centres.len())
    }

    /// The number of stars in each cluster.
    pub const fn crowd(&self) -> u32 {
        self.crowd
    }

    /// The number of stars in each galaxy.
    pub const fn stars_each(&self) -> u32 {
        self.clusters_each * self.crowd
    }

    /// The cluster this star belongs to.
    pub const fn cluster_of(&self, star: u32) -> u32 {
        star / self.crowd
    }

    /// The galaxy this cluster belongs to.
    pub const fn galaxy_of(&self, cluster: u32) -> u32 {
        cluster / self.clusters_each
    }

    /// The clusters of this galaxy.
    pub fn clusters_in(&self, galaxy: u32) -> impl Iterator<Item = u32> {
        galaxy * self.clusters_each..(galaxy + 1) * self.clusters_each
    }

    /// The stars of this cluster, in the order the cluster forms them.
    pub fn members(&self, cluster: u32) -> impl Iterator<Item = u32> {
        cluster * self.crowd..(cluster + 1) * self.crowd
    }

    /// How the clusters of this galaxy look after their stars.
    pub const fn care_of(galaxy: u32) -> Care {
        match galaxy {
            0 => Care::OneForOne,
            1 => Care::OneForAll,
            _ => Care::RestForOne,
        }
    }

    /// Where this star sits in the plane of its galaxy.
    pub fn home(&self, star: u32) -> Point {
        self.homes.get(index(star)).copied().unwrap_or_default()
    }

    /// Where the middle of this cluster sits in the plane of its galaxy.
    pub fn centre(&self, cluster: u32) -> Point {
        self.centres
            .get(index(cluster))
            .copied()
            .unwrap_or_default()
    }

    /// How far this star is from the core of its galaxy.
    pub fn radius(&self, star: u32) -> f64 {
        apart(self.home(star), (0.0, 0.0))
    }

    /// The typical distance between a star and its nearest neighbour.
    pub const fn grain(&self) -> f64 {
        self.grain
    }

    /// The stars this one's light and matter reach, in ascending order.
    pub fn neighbours(&self, star: u32) -> &[u32] {
        self.links.get(index(star)).map_or(&[], Vec::as_slice)
    }

    /// The way from one star to another, in grains.
    pub fn reach(&self, from: u32, to: u32) -> Point {
        let (a, b) = (self.home(from), self.home(to));
        ((b.0 - a.0) / self.grain, (b.1 - a.1) / self.grain)
    }
}

#[cfg(test)]
mod tests {
    use super::{apart, Care, Sky, GALAXIES};

    #[test]
    fn a_sky_is_three_galaxies_of_whole_clusters() {
        let sky = Sky::new(1000, 12, 7);
        assert_eq!(sky.clusters(), 27 * GALAXIES);
        assert_eq!(sky.stars(), 27 * 12 * GALAXIES);
        assert_eq!(sky.stars_each(), 27 * 12);
        assert_eq!(sky.crowd(), 12);
        assert_eq!(sky.cluster_of(0), 0);
        assert_eq!(sky.cluster_of(12 * 27), 27);
        assert_eq!(sky.galaxy_of(26), 0);
        assert_eq!(sky.galaxy_of(27), 1);
        assert_eq!(
            sky.clusters_in(2).collect::<Vec<_>>(),
            (54..81).collect::<Vec<_>>()
        );
        assert_eq!(
            sky.members(2).collect::<Vec<_>>(),
            (24..36).collect::<Vec<_>>()
        );
        // Every star is a member of the cluster it names.
        assert!((0..sky.stars()).all(|star| sky.members(sky.cluster_of(star)).any(|m| m == star)));
    }

    #[test]
    fn the_smallest_sky_still_has_neighbours_of_both_kinds() {
        let sky = Sky::new(0, 0, 1);
        assert_eq!((sky.crowd(), sky.clusters(), sky.stars()), (4, 6, 24));
        for star in 0..sky.stars() {
            let reached = sky.neighbours(star);
            let own = |other: &&u32| sky.cluster_of(**other) == sky.cluster_of(star);
            assert_eq!(reached.iter().filter(own).count(), 3, "star {star}");
            assert!(reached.iter().any(|other| !own(&other)), "star {star}");
        }
    }

    #[test]
    fn each_galaxy_has_its_own_care() {
        assert_eq!(Sky::care_of(0), Care::OneForOne);
        assert_eq!(Sky::care_of(1), Care::OneForAll);
        assert_eq!(Sky::care_of(2), Care::RestForOne);
    }

    #[test]
    fn neighbours_reach_each_other_and_never_cross_between_galaxies() {
        let sky = Sky::new(900, 10, 3);
        for star in 0..sky.stars() {
            let reached = sky.neighbours(star);
            assert!(reached.len() >= 5, "star {star} reaches {}", reached.len());
            assert!(reached.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(!reached.contains(&star));
            for other in reached {
                assert!(sky.neighbours(*other).contains(&star));
                assert_eq!(
                    sky.galaxy_of(sky.cluster_of(*other)),
                    sky.galaxy_of(sky.cluster_of(star))
                );
            }
        }
        assert_eq!(sky.neighbours(u32::MAX), [0_u32; 0]);
    }

    #[test]
    fn stars_sit_near_their_cluster_and_inside_their_galaxy() {
        let sky = Sky::new(1800, 12, 11);
        let spread = 0.55 / f64::from(sky.clusters() / GALAXIES).sqrt();
        for star in 0..sky.stars() {
            let centre = sky.centre(sky.cluster_of(star));
            assert!(apart(sky.home(star), centre) < 6.0 * spread);
            assert!(sky.radius(star) < 6.0f64.mul_add(spread, 1.05));
        }
        assert!(sky.grain() > 0.0 && sky.grain() < spread);
    }

    #[test]
    fn a_reach_is_measured_in_grains_and_reverses_exactly() {
        let sky = Sky::new(600, 8, 5);
        let other = sky.neighbours(40)[0];
        let (there, back) = (sky.reach(40, other), sky.reach(other, 40));
        assert!((there.0 + back.0).abs() < 1e-12 && (there.1 + back.1).abs() < 1e-12);
        let length = there.0.hypot(there.1) * sky.grain();
        assert!((length - apart(sky.home(40), sky.home(other))).abs() < 1e-12);
    }

    #[test]
    fn the_same_seed_lays_out_the_same_sky() {
        assert_eq!(Sky::new(600, 8, 5), Sky::new(600, 8, 5));
        assert_ne!(Sky::new(600, 8, 5), Sky::new(600, 8, 6));
    }
}

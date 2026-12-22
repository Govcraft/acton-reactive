//! Whole skies on a native runtime: the same actors the page runs.
//!
//! The stars here beat once a day, so nothing happens unless a test asks
//! for it.

use acton_test::prelude::*;
use runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use runtime::task::JoinHandle;
use runtime::time::timeout;
use starburst::engine::{tend, Books, Order, Portrait, Report, Sighting, Trouble, Watch};
use starburst::sky::Sky;
use starburst::stellar::{Laws, FLARE, GAS};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

const PATIENT: Duration = Duration::from_secs(10);

/// Laws under which a star does nothing on its own and no star is born
/// heavy enough to explode unaided.
fn quiet() -> Laws {
    Laws {
        shock: 0.1,
        cooling: Duration::from_hours(24),
        giants: 0.0,
        wind: 0.0,
        glow: 0.0,
        beat: Duration::from_hours(24),
        fuse: Duration::from_millis(4),
        rain: Duration::from_hours(24),
    }
}

struct Night {
    sky: Arc<Sky>,
    orders: UnboundedSender<Order>,
    seen: UnboundedReceiver<Sighting>,
    reports: UnboundedReceiver<Report>,
    tending: JoinHandle<Result<(), Trouble>>,
}

impl Night {
    /// Starts a sky and waits until every place has its star.
    async fn begin(sky: Sky, laws: Laws) -> Self {
        let sky = Arc::new(sky);
        let (watch, seen) = Watch::new();
        let (orders, desk) = unbounded_channel();
        let (reporter, reports) = unbounded_channel();
        let tending = runtime::spawn(tend(sky.clone(), laws, 7, watch, desk, reporter));
        let mut night = Self {
            sky,
            orders,
            seen,
            reports,
            tending,
        };
        let stars = night.sky.stars() as usize;
        // A star says how it looks right after it says it has formed.
        let seen = night
            .until(|seen| {
                formed(seen).len() == stars && matches!(seen.last(), Some(Sighting::Shone { .. }))
            })
            .await;
        assert!(burst(&seen).is_empty(), "{seen:?}");
        night
    }

    fn order(&self, order: Order) {
        self.orders.send(order).expect("the sky is running");
    }

    /// Collects sightings until `done` accepts what has been seen so far.
    async fn until(&mut self, done: impl Fn(&[Sighting]) -> bool) -> Vec<Sighting> {
        let mut seen = Vec::new();
        while !done(&seen) {
            let next = timeout(PATIENT, self.seen.recv()).await;
            let Ok(Some(sighting)) = next else {
                panic!("the sky went quiet after {seen:?}");
            };
            seen.push(sighting);
        }
        seen
    }

    async fn report(&mut self) -> Report {
        let report = timeout(PATIENT, self.reports.recv()).await;
        report
            .expect("the answer comes in time")
            .expect("the sky is running")
    }

    async fn portrait(&mut self, star: u32) -> Portrait {
        self.order(Order::Inspect(star));
        match self.report().await {
            Report::Portrait(portrait) => portrait,
            other @ Report::Books(_) => panic!("asked a star, got {other:?}"),
        }
    }

    async fn books(&mut self) -> Books {
        self.order(Order::Audit);
        match self.report().await {
            Report::Books(books) => books,
            other @ Report::Portrait(_) => panic!("asked the clusters, got {other:?}"),
        }
    }

    /// All the matter there is: what every star holds and every cloud.
    async fn matter(&mut self) -> f64 {
        let mut held = 0.0;
        for star in 0..self.sky.stars() {
            held += self.portrait(star).await.matter.mass();
        }
        held + self.books().await.cloud.mass()
    }

    /// Closes the sky and checks that every actor shut down cleanly.
    async fn end(self) {
        drop(self.orders);
        let closed = timeout(PATIENT, self.tending).await;
        closed
            .expect("the sky shuts down in time")
            .expect("the tending task was not cancelled")
            .expect("the sky shuts down cleanly");
    }
}

fn stars(seen: &[Sighting], pick: impl Fn(&Sighting) -> Option<u32>) -> BTreeSet<u32> {
    seen.iter().filter_map(pick).collect()
}

fn formed(seen: &[Sighting]) -> BTreeSet<u32> {
    stars(seen, |sighting| match sighting {
        Sighting::Formed { star, .. } => Some(*star),
        _ => None,
    })
}

fn burst(seen: &[Sighting]) -> BTreeSet<u32> {
    stars(seen, |sighting| match sighting {
        Sighting::Burst(star) => Some(*star),
        _ => None,
    })
}

fn faded(seen: &[Sighting]) -> BTreeSet<u32> {
    stars(seen, |sighting| match sighting {
        Sighting::Faded(star) => Some(*star),
        _ => None,
    })
}

/// The smallest sky: three galaxies of two clusters of four stars.
fn small() -> Sky {
    Sky::new(0, 4, 3)
}

#[acton_test]
async fn a_star_heated_past_its_limit_explodes_and_shocks_its_neighbours() {
    let mut night = Night::begin(small(), quiet()).await;
    let neighbours: Vec<u32> = night.sky.neighbours(0).to_vec();
    let before = night.portrait(neighbours[0]).await;
    assert_eq!((before.shocks, before.life), (0, 0));

    night.order(Order::Heat(vec![0], 1.0));
    let seen = night.until(|seen| formed(seen).contains(&0)).await;
    assert_eq!(burst(&seen), BTreeSet::from([0]), "{seen:?}");

    // Every neighbour took the shock and a share of the matter, and none
    // of them was pushed over by a shock this weak.
    for neighbour in neighbours {
        let after = night.portrait(neighbour).await;
        assert_eq!((after.shocks, after.life), (1, 0), "star {neighbour}");
        assert!(after.matter.metals > 0.0, "star {neighbour}: {after:?}");
        // A newborn's own warmth, and at least the weakest blast there is.
        let least = quiet().blast(0.0);
        assert!(
            after.heat > least && after.heat < 1.0,
            "star {neighbour}: {after:?}"
        );
    }
    assert_eq!(night.portrait(0).await.life, 1);
    night.end().await;
}

#[acton_test]
async fn a_shock_that_pushes_a_neighbour_past_its_limit_starts_a_chain() {
    let laws = Laws {
        shock: 0.5,
        ..quiet()
    };
    let mut night = Night::begin(small(), laws).await;
    let neighbour = night.sky.neighbours(0)[0];

    // Warm, but not past its limit on its own.
    night.order(Order::Heat(vec![neighbour], 0.75));
    let warm = night.portrait(neighbour).await;
    assert!(warm.heat > 0.75 && warm.heat < 1.0, "{warm:?}");
    assert_eq!(warm.life, 0);

    night.order(Order::Heat(vec![0], 1.0));
    let seen = night
        .until(|seen| burst(seen).is_superset(&BTreeSet::from([0, neighbour])))
        .await;
    let first = seen
        .iter()
        .position(|sighting| *sighting == Sighting::Burst(0));
    let second = seen
        .iter()
        .position(|sighting| *sighting == Sighting::Burst(neighbour));
    assert!(first < second, "{seen:?}");
    night.end().await;
}

#[acton_test]
async fn each_galaxy_forms_again_what_its_strategy_says() {
    let mut night = Night::begin(small(), quiet()).await;
    // The second star of the first cluster of each galaxy.
    night.order(Order::Heat(vec![1, 9, 17], 1.0));
    let again = BTreeSet::from([1, 8, 9, 10, 11, 17, 18, 19]);
    let seen = night.until(|seen| formed(seen) == again).await;
    assert_eq!(burst(&seen), BTreeSet::from([1, 9, 17]), "{seen:?}");
    assert_eq!(faded(&seen), again, "{seen:?}");

    let mut lives = Vec::new();
    for star in 0..night.sky.stars() {
        lives.push(night.portrait(star).await.life);
    }
    let expected = [
        [0, 1, 0, 0, 0, 0, 0, 0], // one for one
        [1, 1, 1, 1, 0, 0, 0, 0], // one for all
        [0, 1, 1, 1, 0, 0, 0, 0], // rest for one
    ];
    assert_eq!(lives, expected.concat());
    night.end().await;
}

#[acton_test]
async fn matter_only_moves() {
    let mut night = Night::begin(small(), quiet()).await;
    let all = f64::from(night.sky.stars()) * GAS;

    // At first the clusters count exactly what their stars hold.
    let mut held = 0.0;
    for star in 0..night.sky.stars() {
        held += night.portrait(star).await.matter.mass();
    }
    let books = night.books().await;
    assert!(
        (books.stars - held).abs() < 1e-9,
        "{books:?} against {held}"
    );
    assert!((held + books.cloud.mass() - all).abs() < 1e-9);
    assert!(books.cloud.metals.abs() < 1e-12);

    // Supernovae in all three galaxies, some of whole clusters.
    night.order(Order::Heat(vec![1, 9, 17], 1.0));
    let again = BTreeSet::from([1, 8, 9, 10, 11, 17, 18, 19]);
    night.until(|seen| formed(seen) == again).await;
    let after = night.matter().await;
    assert!((after - all).abs() < 1e-9, "{after} against {all}");
    // What the supernovae forged is still there, in stars and in clouds.
    assert!(night.books().await.cloud.metals > 0.0);
    night.end().await;
}

#[acton_test]
async fn one_broadcast_changes_the_laws_for_every_star() {
    let mut night = Night::begin(small(), quiet()).await;
    let blast = |laws: Laws, portrait: &Portrait| laws.blast(portrait.matter.mass());
    let old = night.portrait(5).await;
    assert!((old.blast - blast(quiet(), &old)).abs() < 1e-12);

    let harder = Laws {
        shock: 0.2,
        ..quiet()
    };
    night.order(Order::Decree(harder));
    for star in 0..night.sky.stars() {
        let portrait = night.portrait(star).await;
        assert!(
            (portrait.blast - blast(harder, &portrait)).abs() < 1e-12,
            "{portrait:?}"
        );
    }

    // A star that forms later learns the new laws from the atlas.
    night.order(Order::Heat(vec![5], 1.0));
    night.until(|seen| formed(seen).contains(&5)).await;
    let reborn = night.portrait(5).await;
    assert_eq!(reborn.life, 1);
    assert!((reborn.blast - blast(harder, &reborn)).abs() < 1e-12);
    night.end().await;
}

#[acton_test]
async fn a_core_flares_when_supernovae_come_close_together() {
    let mut night = Night::begin(small(), quiet()).await;
    // Two supernovae are not yet critical for a galaxy of eight stars.
    // A third one right after them is.
    night.order(Order::Heat(vec![0, 2, 4], 1.0));
    let seen = night
        .until(|seen| seen.contains(&Sighting::Flared(0)))
        .await;
    assert_eq!(burst(&seen), BTreeSet::from([0, 2, 4]), "{seen:?}");
    assert!(!seen.contains(&Sighting::Flared(1)) && !seen.contains(&Sighting::Flared(2)));
    night.end().await;
}

#[acton_test]
async fn a_flare_heats_every_star_of_its_galaxy_and_no_other() {
    let mut night = Night::begin(small(), quiet()).await;
    // A galaxy that does not exist has no core to ask.
    night.order(Order::Flare(9));
    night.order(Order::Flare(2));
    // Nothing else makes these stars report, so every report is a star
    // the flare has reached.
    let warmed = |seen: &[Sighting]| {
        stars(seen, |sighting| match sighting {
            Sighting::Shone { star, heat, .. } if *heat >= FLARE => Some(*star),
            _ => None,
        })
    };
    let galaxy: BTreeSet<u32> = (16..24).collect();
    let seen = night.until(|seen| warmed(seen) == galaxy).await;
    let flared = seen
        .iter()
        .position(|sighting| *sighting == Sighting::Flared(2));
    let shone = seen
        .iter()
        .position(|sighting| matches!(sighting, Sighting::Shone { .. }));
    assert!(flared.is_some() && flared < shone, "{seen:?}");
    assert!(burst(&seen).is_empty() && faded(&seen).is_empty());
    let reported = stars(&seen, |sighting| match sighting {
        Sighting::Shone { star, .. } => Some(*star),
        _ => None,
    });
    assert_eq!(reported, galaxy, "{seen:?}");
    night.end().await;
}

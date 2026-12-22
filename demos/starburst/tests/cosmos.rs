//! Whole skies on a native runtime: the same actors the page runs.

mod roll;

use acton_test::prelude::*;
use roll::Roll;
use runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use runtime::task::JoinHandle;
use runtime::time::timeout;
use starburst::dice::Dice;
use starburst::engine::{tend, Books, Dawn, Order, Portrait, Report, Sighting, Trouble, Watch};
use starburst::space::{scatter, Care, Extent, Point, GRAIN};
use starburst::stellar::Laws;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const PATIENT: Duration = Duration::from_secs(20);

/// How long a sky has to show everything that can happen in one.
const BUSY: Duration = Duration::from_secs(12);

/// Laws under which stars move and meet, but shed nothing, and under
/// which no star forms of the gas between them.
fn quiet() -> Laws {
    Laws {
        shock: 0.05,
        cooling: Duration::from_secs(4),
        giants: 0.0,
        wind: 0.0,
        glow: 0.0,
        beat: Duration::from_millis(50),
        fuse: Duration::from_millis(4),
        rain: Duration::from_hours(24),
    }
}

/// Four rows of four stars, close enough to be a cluster and too far
/// apart to be one star.
fn swarm() -> Vec<Point> {
    (0..16)
        .map(|star| {
            let (col, row) = (f64::from(star % 4), f64::from(star / 4));
            (GRAIN.mul_add(1.4 * col, 0.5), GRAIN.mul_add(1.4 * row, 0.5))
        })
        .collect()
}

struct Night {
    stars: u32,
    // What each star weighed when it first said so.
    first: BTreeMap<u32, f64>,
    roll: Roll,
    orders: UnboundedSender<Order>,
    seen: UnboundedReceiver<Sighting>,
    reports: UnboundedReceiver<Report>,
    tending: JoinHandle<Result<(), Trouble>>,
}

impl Night {
    fn begin(stars: Vec<Point>, care: Care, laws: Laws) -> Self {
        let (watch, seen) = Watch::new();
        let (orders, desk) = unbounded_channel();
        let (reporter, reports) = unbounded_channel();
        let count = u32::try_from(stars.len()).expect("a sky this small");
        let dawn = Dawn {
            extent: Extent::default(),
            stars,
            care,
            seed: 7,
            ..Dawn::default()
        };
        let (post, _) = unbounded_channel();
        Self {
            stars: count,
            first: BTreeMap::new(),
            roll: Roll::default(),
            orders,
            seen,
            reports,
            tending: runtime::spawn(tend(dawn, laws, watch, desk, reporter, post)),
        }
    }

    fn order(&self, order: Order) {
        self.orders.send(order).expect("the sky is running");
    }

    /// Collects sightings until `done` accepts what has been seen so far.
    async fn until(&mut self, done: impl Fn(&[Sighting]) -> bool) -> Vec<Sighting> {
        let seen = self.within(PATIENT, done).await;
        seen.unwrap_or_else(|news| panic!("it never came to that: {news:?}"))
    }

    fn note(&mut self, sighting: &Sighting) {
        self.roll.note(sighting);
        if let Sighting::Seen { star, mass, .. } = sighting {
            self.first.entry(*star).or_insert(*mass);
        }
    }

    /// The stars that burn but have stopped saying where they go.
    fn silent(&mut self) -> Vec<u32> {
        while let Ok(sighting) = self.seen.try_recv() {
            self.note(&sighting);
        }
        self.roll.silent()
    }

    /// Like `until`, but tells how often it saw what if `done` never does.
    async fn within(
        &mut self,
        patience: Duration,
        done: impl Fn(&[Sighting]) -> bool,
    ) -> Result<Vec<Sighting>, BTreeMap<String, u32>> {
        let mut seen = Vec::new();
        let deadline = Instant::now() + patience;
        while !done(&seen) {
            let left = deadline.saturating_duration_since(Instant::now());
            // A timeout lets through what is already there, so a sky that
            // never falls silent would go on past the deadline.
            let next = async {
                match left {
                    Duration::ZERO => None,
                    left => timeout(left, self.seen.recv()).await.ok().flatten(),
                }
            };
            let Some(sighting) = next.await else {
                let mut news = BTreeMap::<String, u32>::new();
                for sighting in &seen {
                    let name = format!("{sighting:?}");
                    let end = name.find([' ', '(']).unwrap_or(name.len());
                    *news.entry(name[..end].to_owned()).or_default() += 1;
                }
                return Err(news);
            };
            self.note(&sighting);
            seen.push(sighting);
        }
        Ok(seen)
    }

    async fn report(&mut self) -> Report {
        let report = timeout(PATIENT, self.reports.recv()).await;
        report
            .expect("the answer comes in time")
            .expect("the sky is running")
    }

    async fn portrait(&mut self, star: u32) -> Option<Portrait> {
        self.order(Order::Inspect(star));
        match self.report().await {
            Report::Portrait(portrait) => Some(portrait),
            Report::Nobody(_) => None,
            other @ Report::Books(_) => panic!("asked a star, got {other:?}"),
        }
    }

    async fn portraits(&mut self) -> Vec<Portrait> {
        let mut all = Vec::new();
        for star in 0..self.stars {
            all.extend(self.portrait(star).await);
        }
        all
    }

    async fn books(&mut self) -> Books {
        self.order(Order::Audit);
        match self.report().await {
            Report::Books(books) => books,
            other => panic!("asked the sky, got {other:?}"),
        }
    }

    /// All the matter there is: what every star holds, asked itself, and
    /// all the gas.
    async fn matter(&mut self) -> f64 {
        let held: f64 = self
            .portraits()
            .await
            .iter()
            .map(|star| star.matter.mass())
            .sum();
        let books = self.books().await;
        held + books.medium.mass() + books.clouds.mass()
    }

    /// Counts all matter again and again until that comes to `whole`.
    ///
    /// Matter on its way from one actor to another is in neither, so a
    /// single count can miss some. Matter that is lost never comes back.
    async fn adds_up_to(&mut self, whole: f64) {
        let mut counts = Vec::new();
        for _ in 0..60 {
            let count = self.matter().await;
            if (count - whole).abs() < 1e-6 {
                return;
            }
            counts.push(count);
            runtime::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("there were {whole} suns, and then {counts:?}");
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

fn count(seen: &[Sighting], pick: impl Fn(&Sighting) -> bool) -> usize {
    seen.iter().filter(|sighting| pick(sighting)).count()
}

/// The stars that started again.
fn again(seen: &[Sighting]) -> BTreeSet<u32> {
    seen.iter()
        .filter_map(|sighting| match sighting {
            Sighting::Formed { star, life } if *life > 0 => Some(*star),
            _ => None,
        })
        .collect()
}

/// The stars that became part of another.
fn merged(seen: &[Sighting]) -> BTreeSet<u32> {
    seen.iter()
        .filter_map(|sighting| match sighting {
            Sighting::Merged { star, .. } => Some(*star),
            _ => None,
        })
        .collect()
}

#[acton_test]
async fn two_stars_near_each_other_pull_each_other_closer() {
    let places = [(0.48, 0.5), (0.52, 0.5)];
    let mut night = Night::begin(places.to_vec(), Care::OneForOne, quiet());
    // Each has heard of the other by its fifth report.
    let seen = night
        .until(|seen| {
            (0..2).all(|one| {
                count(
                    seen,
                    |it| matches!(it, Sighting::Seen { star, .. } if *star == one),
                ) >= 5
            })
        })
        .await;
    // How much faster it is to the right at the end of its way.
    let gains = |one: u32| {
        let last = seen.iter().rev().find_map(|sighting| match sighting {
            Sighting::Seen { star, path, .. } if *star == one => Some(*path),
            _ => None,
        });
        let path = last.expect("seen");
        path.then.0 - path.speed.0
    };
    assert!(gains(0) > 0.0, "the left one goes right: {}", gains(0));
    assert!(gains(1) < 0.0, "the right one goes left: {}", gains(1));
    night.end().await;
}

#[acton_test]
async fn no_star_shines_before_every_star_has_started() {
    let places = scatter(600, Extent::default(), &mut Dice::new(5));
    let mut night = Night::begin(places, Care::OneForOne, quiet());
    let shining = |it: &Sighting| matches!(it, Sighting::Formed { .. });
    let seen = night.until(|seen| count(seen, shining) == 600).await;
    let started = seen
        .iter()
        .position(|it| *it == Sighting::Waiting(500))
        .expect("the onlooker hears of them");
    assert_eq!(count(&seen[..started], shining), 0);
    night.end().await;
}

#[acton_test]
async fn stars_that_meet_become_one_with_the_matter_of_both() {
    let places = vec![(0.5, 0.5), (0.500_001, 0.5), (0.1, 0.1)];
    let mut night = Night::begin(places, Care::OneForOne, quiet());
    let seen = night
        .until(|seen| count(seen, |it| matches!(it, Sighting::Merged { .. })) == 1)
        .await;
    let Some(Sighting::Merged { star, into }) = seen.last().copied() else {
        panic!("the last thing seen is what it waited for");
    };
    assert_eq!(BTreeSet::from([star, into]), BTreeSet::from([0, 1]));
    let whole = night.first.values().sum();
    night.adds_up_to(whole).await;
    assert_eq!(night.portrait(star).await, None);
    // The energy of the collision lights up the star they are now.
    let lit = |it: &Sighting| matches!(it, Sighting::Flared { star, impact } if *star == into && *impact > 0.0);
    night.until(|seen| seen.iter().any(lit)).await;
    let both = night.portrait(into).await.expect("it burns on");
    let expected = night.first[&star] + night.first[&into];
    assert!((both.matter.mass() - expected).abs() < 1e-6, "{both:?}");
    night.end().await;
}

#[acton_test]
async fn stars_that_gather_found_a_cluster_that_supervises_them() {
    let mut night = Night::begin(swarm(), Care::OneForOne, quiet());
    night
        .until(|seen| count(seen, |it| matches!(it, Sighting::Enrolled { .. })) >= 8)
        .await;
    let books = night.books().await;
    assert_eq!(books.clusters, 1, "{books:?}");
    assert!(books.bound >= 8, "{books:?}");
    let homes: Vec<Portrait> = night.portraits().await;
    let bound = homes.iter().filter(|star| star.bound.is_some());
    assert!(bound.clone().count() >= 8, "{homes:?}");
    for star in bound {
        assert!(star.name.contains("cluster-"), "{star:?}");
    }
    night.end().await;
}

/// Heats a star of a cluster until it explodes. Returns its turn, those of
/// all the stars that burned with it, and which ones started again.
async fn explode(care: Care) -> (u32, BTreeMap<u32, u32>, Vec<Sighting>) {
    let mut night = Night::begin(swarm(), care, quiet());
    night
        .until(|seen| count(seen, |it| matches!(it, Sighting::Enrolled { .. })) >= 12)
        .await;
    let turns: BTreeMap<u32, u32> = night
        .portraits()
        .await
        .iter()
        .filter_map(|star| Some((star.star, star.bound?.1)))
        .collect();
    let mut order: Vec<(u32, u32)> = turns.iter().map(|(star, turn)| (*turn, *star)).collect();
    order.sort_unstable();
    let (turn, star) = order[order.len() / 2];
    night.order(Order::Heat(vec![star], 1.5));
    // Whoever is to start again along with it has stopped by then, unless
    // it became part of another star first. Starting takes gas, and the
    // last ones may have to wait for that, so most of them are enough.
    let due: BTreeSet<u32> = turns
        .iter()
        .filter(|(one, joined)| match care {
            Care::OneForOne => **one == star,
            Care::OneForAll => true,
            Care::RestForOne => **joined >= turn,
        })
        .map(|(one, _)| *one)
        .collect();
    let formed = |seen: &[Sighting]| {
        let mut done = merged(seen);
        done.extend(seen.iter().filter_map(|it| match it {
            Sighting::Faded(star) => Some(*star),
            _ => None,
        }));
        due.is_subset(&done) && 2 * again(seen).intersection(&due).count() > due.len()
    };
    let seen = night.until(formed).await;
    assert!(
        seen.iter()
            .any(|it| matches!(it, Sighting::Burst { star: one, .. } if *one == star)),
        "it exploded first"
    );
    night.end().await;
    (turn, turns, seen)
}

#[acton_test]
async fn one_for_one_starts_only_the_star_that_exploded() {
    let (turn, turns, seen) = explode(Care::OneForOne).await;
    let again = again(&seen);
    assert!(again.iter().any(|star| turns.get(star) == Some(&turn)));
    // A star that grew heavy may have come to its own end meanwhile, and
    // one that formed of the gas takes the number of one that merged.
    let gone: BTreeSet<u32> = seen
        .iter()
        .filter_map(|it| match it {
            Sighting::Burst { star, .. } | Sighting::Merged { star, .. } => Some(*star),
            _ => None,
        })
        .collect();
    assert!(again.is_subset(&gone), "{again:?} of {gone:?}");
}

#[acton_test]
async fn one_for_all_starts_every_star_of_the_cluster() {
    let (_, turns, seen) = explode(Care::OneForAll).await;
    let again = again(&seen);
    // Some of them may have become one in the meantime.
    assert!(2 * again.len() > turns.len(), "{again:?} of {turns:?}");
}

#[acton_test]
async fn rest_for_one_starts_the_star_and_those_that_joined_after_it() {
    let (turn, turns, seen) = explode(Care::RestForOne).await;
    let again = again(&seen);
    assert!(!again.is_empty(), "{again:?} of {turns:?}");
    // A star that grew heavy may have come to its own end meanwhile.
    let ended = seen.iter().filter_map(|it| match it {
        Sighting::Burst { star, .. } => turns.get(star).copied(),
        _ => None,
    });
    let turn = ended.min().map_or(turn, |first| first.min(turn));
    // The number of a star that is part of another now is free for a new one.
    for star in again.difference(&merged(&seen)) {
        // A star that is not in the list joined later still.
        let joined = turns.get(star).copied().unwrap_or(u32::MAX);
        assert!(joined >= turn, "star {star}: {again:?} of {turns:?}");
    }
}

#[acton_test]
async fn a_sky_that_is_given_up_starts_no_more_stars() {
    let places = scatter(5000, Extent::default(), &mut Dice::new(5));
    let night = Night::begin(places, Care::OneForOne, quiet());
    let Night {
        orders,
        mut seen,
        tending,
        ..
    } = night;
    // The page starts another sky before this one is complete.
    drop(orders);
    let ended = timeout(PATIENT, tending).await.expect("it stops");
    ended.expect("it was running").expect("without trouble");
    let mut formed = 0;
    while let Ok(sighting) = seen.try_recv() {
        formed += u32::from(matches!(sighting, Sighting::Formed { .. }));
    }
    assert!(formed < 5000, "all of them started");
}

#[acton_test]
async fn a_busy_sky_neither_loses_nor_makes_matter() {
    const STARS: u32 = 900;
    // Half of these are giants, so many explode and some collapse.
    let laws = Laws {
        giants: 0.5,
        wind: 0.02,
        shock: 0.4,
        rain: Duration::from_millis(100),
        // Slow enough for clusters to trade stars before those burn out.
        beat: Duration::from_millis(600),
        ..quiet()
    };
    // Close enough for several clusters to form and to trade stars.
    let places = |seed: u64| -> Vec<Point> {
        scatter(STARS, Extent::default(), &mut Dice::new(seed))
            .iter()
            .map(|(x, y)| (x.mul_add(0.55, 0.225), y.mul_add(0.55, 0.225)))
            .collect()
    };
    // A cluster hardly ever throws a star out, so not every sky sees it all.
    let mut skies = 3..9;
    let mut night = loop {
        let seed = skies.next().expect("one of the skies is busy");
        let mut night = Night::begin(places(seed), Care::OneForOne, laws);
        if night.within(BUSY, busy).await.is_ok() {
            break night;
        }
        night.end().await;
    };
    assert_eq!(night.silent(), [], "nobody rings for these");
    // A calm in which nothing sheds matter shows whether it is all there.
    // A singularity gives off gas on every beat, and what it gives off
    // during a count is in it twice or not at all. So beats all but stop.
    let calm = Laws {
        beat: Duration::from_hours(24),
        ..quiet()
    };
    night.order(Order::Decree(calm));
    let whole = (0..STARS).map(|star| night.first[&star]).sum();
    night.adds_up_to(whole).await;
    night.end().await;
}

/// Whether a sky has seen every way in which matter changes hands.
fn busy(seen: &[Sighting]) -> bool {
    let some = |least: usize, pick: fn(&Sighting) -> bool| count(seen, pick) >= least;
    some(60, |it| matches!(it, Sighting::Burst { .. }))
        && some(60, |it| matches!(it, Sighting::Merged { .. }))
        && some(1, |it| matches!(it, Sighting::Founded { .. }))
        && some(20, |it| matches!(it, Sighting::Enrolled { .. }))
        && some(1, |it| matches!(it, Sighting::Thrown { .. }))
}

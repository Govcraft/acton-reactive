//! Runs a sky without a page and prints what happens in it, to see how
//! the laws play out before anyone watches.
//!
//! ```sh
//! cargo run --release --example observatory -- 15 2400 0 30 4000 3 4
//! ```
//!
//! The arguments are the number of two-second rounds, the number of
//! stars, how clusters restart their stars (0 one for one, 1 one for
//! all, 2 rest for one), then the four dials: shock, cooling, giants and
//! wind.

use acton_reactive::prelude::*;
use runtime::mpsc::unbounded_channel;
use runtime::time::sleep;
use starburst::dice::Dice;
use starburst::engine::{tend, Dawn, Order, Report, Sighting, Trouble, Watch};
use starburst::space::{huddle, scatter, span, Care, Extent, Point};
use starburst::stellar::{Kind, Laws};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const ROUND: Duration = Duration::from_secs(2);
const SHAPE: f64 = 1.6;

/// What one round saw.
#[derive(Clone, Copy, Debug, Default)]
struct Round {
    burst: u32,
    supernovae: u32,
    // Light stars that let their outer layers go.
    shed: u32,
    founded: u32,
    dissolved: u32,
    enrolled: u32,
    thrown: u32,
    merged: u32,
    // Stars that were fast and then came to rest, and reports from the
    // edge of the sky.
    stalled: u32,
    edge: u32,
}

/// What a cluster last said of itself: how many stars it has, how far
/// across they are and where its middle is.
#[derive(Clone, Copy, Debug, Default)]
struct Told {
    members: u32,
    radius: f64,
    at: Point,
}

/// What the observatory keeps track of from one round to the next.
#[derive(Clone, Debug, Default)]
struct Chart {
    extent: Extent,
    clusters: BTreeMap<u32, Told>,
    stars: BTreeMap<u32, Seen>,
}

/// What a star last said of itself.
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    kind: Kind,
    mass: f64,
    pace: f64,
    at: Point,
    cluster: Option<u32>,
    // When it last moved fast, and how fast, and since when it is slow.
    dashed: Option<(Instant, f64)>,
    slow: Option<Instant>,
}

/// From this speed on a star is fast.
const DASH: f64 = 0.04;

impl Chart {
    fn count(&mut self, round: &mut Round, sighting: Sighting) {
        match sighting {
            Sighting::Seen {
                star,
                path,
                mass,
                kind,
                ..
            } => {
                let (at, speed) = (path.at, path.speed);
                let seen = self.stars.entry(star).or_default();
                (seen.kind, seen.mass, seen.at) = (kind, mass, at);
                seen.pace = speed.0.hypot(speed.1);
                // A star that was fast and then hardly moves for seconds
                // did not follow an orbit.
                let now = Instant::now();
                if at.0 <= 0.0
                    || at.1 <= 0.0
                    || at.0 >= self.extent.wide
                    || at.1 >= self.extent.tall
                {
                    round.edge += 1;
                }
                if seen.pace > DASH && seen.dashed.is_none_or(|(_, most)| seen.pace > most) {
                    (seen.dashed, seen.slow) = (Some((now, seen.pace)), None);
                }
                if let Some((_, most)) = seen.dashed {
                    if seen.pace > most / 5.0 {
                        seen.slow = None;
                    } else if now - *seen.slow.get_or_insert(now) > Duration::from_secs(2) {
                        round.stalled += 1;
                        (seen.dashed, seen.slow) = (None, None);
                    }
                }
            }
            Sighting::Burst { supernova, .. } => {
                round.burst += 1;
                round.supernovae += u32::from(supernova);
            }
            Sighting::Shed { .. } => round.shed += 1,
            Sighting::Faded(star) => {
                // It starts again in the same cluster, which says nothing.
                let seen = self.stars.entry(star).or_default();
                *seen = Seen {
                    cluster: seen.cluster,
                    ..Seen::default()
                };
            }
            Sighting::Merged { star, .. } => {
                round.merged += 1;
                self.stars.remove(&star);
            }
            Sighting::Founded { .. } => round.founded += 1,
            Sighting::Enrolled { star, cluster, .. } => {
                round.enrolled += 1;
                self.stars.entry(star).or_default().cluster = Some(cluster);
            }
            Sighting::Thrown { star, .. } => {
                round.thrown += 1;
                self.stars.entry(star).or_default().cluster = None;
            }
            Sighting::Weighed {
                cluster, members, ..
            } => self.clusters.entry(cluster).or_default().members = members,
            Sighting::Moved {
                cluster,
                at,
                radius,
            } => {
                let told = self.clusters.entry(cluster).or_default();
                (told.at, told.radius) = (at, radius);
            }
            Sighting::Dissolved(cluster) => {
                round.dissolved += 1;
                self.clusters.remove(&cluster);
            }
            _ => {}
        }
    }

    /// How many bodies there are of this kind.
    fn kind(&self, kind: Kind) -> usize {
        self.stars.values().filter(|star| star.kind == kind).count()
    }

    /// The largest cluster.
    fn largest(&self) -> Told {
        self.clusters
            .values()
            .max_by_key(|told| told.members)
            .copied()
            .unwrap_or_default()
    }
}

#[acton_main]
async fn main() -> Result<(), Trouble> {
    let numbers: Vec<u32> = std::env::args()
        .skip(1)
        .filter_map(|word| word.parse().ok())
        .collect();
    let number = |index: usize, usual: u32| numbers.get(index).copied().unwrap_or(usual);
    let (rounds, stars) = (number(0, 15), number(1, 4800));
    let care = match number(2, 0) {
        0 => Care::OneForOne,
        1 => Care::OneForAll,
        _ => Care::RestForOne,
    };
    let laws = Laws::from_dials(number(3, 30), number(4, 4000), number(5, 0), number(6, 4));
    let extent = Extent::of(stars, SHAPE);
    let dawn = Dawn {
        extent,
        stars: scatter(stars, extent, &mut Dice::new(7)),
        care,
        seed: 7,
        ..Dawn::default()
    };

    let (watch, mut sightings) = Watch::new();
    let (orders, desk) = unbounded_channel();
    let (reporter, mut reports) = unbounded_channel();
    let (post, _letters) = unbounded_channel();
    let tending = runtime::spawn(tend(dawn, laws, watch.clone(), desk, reporter, post));

    println!("{stars} stars, clusters restart {care:?}, {laws:?}");
    println!("  time  messages/s   free  bound  clusters  founded  ended  joined  thrown  met  burst  super  shed  largest  radius  middle       giants  dwarfs  neutron  holes  heaviest  fastest  matter: free  bound  clouds  between  all");
    let mut handled = watch.handled();
    let mut chart = Chart {
        extent,
        ..Chart::default()
    };
    for round in 1..=rounds {
        sleep(ROUND).await;
        let mut seen = Round::default();
        while let Ok(sighting) = sightings.try_recv() {
            chart.count(&mut seen, sighting);
        }
        orders.send(Order::Audit)?;
        let Some(Report::Books(books)) = reports.recv().await else {
            break;
        };
        let now = watch.handled();
        let rate = f64::from(now.wrapping_sub(handled)) / ROUND.as_secs_f64();
        handled = now;
        let largest = chart.largest();
        let heaviest = chart
            .stars
            .values()
            .map(|star| star.mass)
            .fold(0.0, f64::max);
        let fastest = chart
            .stars
            .values()
            .map(|star| star.pace)
            .fold(0.0, f64::max);
        let (clouds, between) = (books.clouds.mass(), books.medium.mass());
        println!(
            "{:5}s  {rate:10.0}  {:5}  {:5}  {:8}  {:7}  {:5}  {:6}  {:6}  {:3}  {:5}  {:5}  {:4}  {:7}  {:6.3}  {:4.2}, {:4.2}  {:7}  {:7}  {:7}  {:5}  {heaviest:8.1}  {fastest:7.3}  {:12.1}  {:5.1}  {clouds:6.1}  {between:7.1}  {:5.1}",
            round * 2,
            books.free,
            books.bound,
            books.clusters,
            seen.founded,
            seen.dissolved,
            seen.enrolled,
            seen.thrown,
            seen.merged,
            seen.burst,
            seen.supernovae,
            seen.shed,
            largest.members,
            largest.radius,
            largest.at.0,
            largest.at.1,
            chart.kind(Kind::Giant),
            chart.kind(Kind::Dwarf),
            chart.kind(Kind::Neutron),
            chart.kind(Kind::Hole),
            books.loose,
            books.counted,
            books.loose + books.counted + clouds + between,
        );
        println!(
            "          {} stars came to rest after they were fast, {} reports from the edge",
            seen.stalled, seen.edge
        );
        for (star, seen) in chart.stars.iter().filter(|star| star.1.kind == Kind::Hole) {
            // Where it is in its cluster, in sizes of that from its middle.
            let home = seen.cluster.and_then(|home| chart.clusters.get(&home));
            let place = home.map_or_else(
                || {
                    let near = chart.stars.values().filter(|other| {
                        other.mass > 0.0 && span(other.at, seen.at) < huddle(seen.mass)
                    });
                    let free = near.clone().filter(|other| other.cluster.is_none());
                    let around = chart
                        .clusters
                        .values()
                        .map(|told| (span(told.at, seen.at) / told.radius.max(1e-9), told))
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map_or_else(String::new, |(far, told)| {
                            format!("{far:.2} from {}, {:.3} wide", told.members, told.radius)
                        });
                    let (near, free) = (near.count(), free.count());
                    format!("alone, with {near} near and {free} free, {around}")
                },
                |told| {
                    let far = span(told.at, seen.at) / told.radius.max(1e-9);
                    format!("{far:.2} out among {}", told.members)
                },
            );
            println!(
                "          star-{star} is a singularity of {:.1} suns at {:.3}, {place}",
                seen.mass, seen.pace
            );
        }
    }
    drop(orders);
    tending.await??;
    Ok(())
}

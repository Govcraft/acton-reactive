//! Runs a sky without a page and prints what happens in it, to see how
//! the laws play out before anyone watches.
//!
//! ```sh
//! cargo run --release --example observatory -- 15 2400 0 30 4000 3 4 100
//! ```
//!
//! The arguments are the number of two-second rounds, the number of
//! stars, how clusters restart their stars (0 one for one, 1 one for
//! all, 2 rest for one), then the five dials: shock, cooling, giants,
//! wind and gravity.

use acton_reactive::prelude::*;
use runtime::mpsc::unbounded_channel;
use runtime::time::sleep;
use starburst::dice::Dice;
use starburst::engine::{tend, Dawn, Order, Report, Sighting, Trouble, Watch};
use starburst::space::{scatter, Care};
use starburst::stellar::Laws;
use std::collections::BTreeMap;
use std::time::Duration;

const ROUND: Duration = Duration::from_secs(2);
const WIDE: f64 = 1.6;

/// What one round saw.
#[derive(Clone, Copy, Debug, Default)]
struct Round {
    burst: u32,
    founded: u32,
    enrolled: u32,
    thrown: u32,
    formed: u32,
    merged: u32,
}

/// What a cluster last said of itself: how many stars it has, how fast
/// it drifts and how fast it turns.
#[derive(Clone, Copy, Debug, Default)]
struct Told {
    members: u32,
    pace: f64,
    spin: f64,
}

fn count(round: &mut Round, clusters: &mut BTreeMap<u32, Told>, sighting: Sighting) {
    match sighting {
        Sighting::Burst(_) => round.burst += 1,
        Sighting::Founded { .. } => round.founded += 1,
        Sighting::Enrolled { .. } => round.enrolled += 1,
        Sighting::Thrown { .. } => round.thrown += 1,
        Sighting::Formed { .. } => round.formed += 1,
        Sighting::Weighed {
            cluster, members, ..
        } => clusters.entry(cluster).or_default().members = members,
        Sighting::Moved {
            cluster,
            speed,
            spin,
            ..
        } => {
            let told = clusters.entry(cluster).or_default();
            told.pace = speed.0.hypot(speed.1);
            told.spin = spin;
        }
        Sighting::Dissolved(cluster) => {
            round.merged += 1;
            clusters.remove(&cluster);
        }
        _ => {}
    }
}

#[acton_main]
async fn main() -> Result<(), Trouble> {
    let numbers: Vec<u32> = std::env::args()
        .skip(1)
        .filter_map(|word| word.parse().ok())
        .collect();
    let number = |index: usize, usual: u32| numbers.get(index).copied().unwrap_or(usual);
    let (rounds, stars) = (number(0, 15), number(1, 2400));
    let care = match number(2, 0) {
        0 => Care::OneForOne,
        1 => Care::OneForAll,
        _ => Care::RestForOne,
    };
    let laws = Laws::from_dials(
        number(3, 30),
        number(4, 4000),
        number(5, 3),
        number(6, 4),
        number(7, 100),
    );
    let dawn = Dawn {
        wide: WIDE,
        stars: scatter(stars, WIDE, &mut Dice::new(7)),
        care,
        seed: 7,
    };

    let (watch, mut sightings) = Watch::new();
    let (orders, desk) = unbounded_channel();
    let (reporter, mut reports) = unbounded_channel();
    let tending = runtime::spawn(tend(dawn, laws, watch.clone(), desk, reporter));

    println!("{stars} stars, clusters restart {care:?}, {laws:?}");
    println!("  time  messages/s   free  bound  clusters  founded  merged  joined  thrown  burst  formed  largest  drift  spin   in stars  in clouds  between");
    let mut handled = watch.handled();
    let mut clusters = BTreeMap::new();
    for round in 1..=rounds {
        sleep(ROUND).await;
        let mut seen = Round::default();
        while let Ok(sighting) = sightings.try_recv() {
            count(&mut seen, &mut clusters, sighting);
        }
        orders.send(Order::Audit)?;
        let Some(Report::Books(books)) = reports.recv().await else {
            break;
        };
        let now = watch.handled();
        let rate = f64::from(now.wrapping_sub(handled)) / ROUND.as_secs_f64();
        handled = now;
        // The cluster with the most stars, the fastest drift of any and
        // the fastest turn.
        let largest = clusters.values().map(|told| told.members).max();
        let pace = clusters.values().map(|told| told.pace).fold(0.0, f64::max);
        let spin = clusters
            .values()
            .map(|told| told.spin.abs())
            .fold(0.0, f64::max);
        println!(
            "{:5}s  {rate:10.0}  {:5}  {:5}  {:8}  {:7}  {:6}  {:6}  {:6}  {:5}  {:6}  {:7}  {pace:5.3}  {spin:4.2}  {:9.1}  {:9.1}  {:7.1}",
            round * 2,
            books.free,
            books.bound,
            books.clusters,
            seen.founded,
            seen.merged,
            seen.enrolled,
            seen.thrown,
            seen.burst,
            seen.formed,
            largest.unwrap_or_default(),
            books.counted,
            books.clouds.mass(),
            books.medium.mass(),
        );
    }
    drop(orders);
    tending.await??;
    Ok(())
}

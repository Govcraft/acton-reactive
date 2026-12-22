//! Watches a sky without a page: the same actors on a native runtime.
//!
//! Prints what happened in every two seconds: the supernovae and the new
//! stars of each galaxy, and what the clusters hold. The arguments are
//! the number of rounds, the number of stars and the four dials of the
//! page: `cargo run --release --example observatory 15 3000 24 4000 3 20`.

use acton_reactive::prelude::*;
use runtime::mpsc::unbounded_channel;
use runtime::time::{timeout, Instant};
use starburst::engine::{tend, Order, Report, Sighting, Trouble, Watch};
use starburst::sky::{Sky, GALAXIES};
use starburst::stellar::Laws;
use std::sync::Arc;
use std::time::Duration;

const ROUND: Duration = Duration::from_secs(2);

/// What one round saw in each galaxy.
#[derive(Clone, Copy, Debug, Default)]
struct Round {
    formed: u32,
    burst: u32,
    flared: u32,
}

#[acton_main]
async fn main() -> Result<(), Trouble> {
    let mut words = std::env::args().skip(1);
    let rounds: u32 = words
        .next()
        .and_then(|word| word.parse().ok())
        .unwrap_or(10);
    let stars: u32 = words
        .next()
        .and_then(|word| word.parse().ok())
        .unwrap_or(3000);
    let dials: Vec<u32> = words.filter_map(|word| word.parse().ok()).collect();
    let laws = match dials[..] {
        [shock, cooling, giants, wind] => Laws::from_dials(shock, cooling, giants, wind),
        _ => Laws::default(),
    };
    let sky = Arc::new(Sky::new(stars, 12, 2026));
    let (watch, mut seen) = Watch::new();
    let (orders, desk) = unbounded_channel();
    let (reporter, mut reports) = unbounded_channel();
    let tending = runtime::spawn(tend(sky.clone(), laws, 2026, watch.clone(), desk, reporter));
    println!("{} stars in {} clusters", sky.stars(), sky.clusters());
    let mut handled = 0;
    for round in 1..=rounds {
        let mut galaxies = [Round::default(); 3];
        let until = Instant::now() + ROUND;
        while let Ok(Some(sighting)) =
            timeout(until.saturating_duration_since(Instant::now()), seen.recv()).await
        {
            let galaxy_of =
                |star: u32| usize::try_from(sky.galaxy_of(sky.cluster_of(star))).unwrap_or(0);
            match sighting {
                Sighting::Formed { star, .. } => galaxies[galaxy_of(star)].formed += 1,
                Sighting::Burst(star) => galaxies[galaxy_of(star)].burst += 1,
                Sighting::Flared(galaxy) => {
                    galaxies[usize::try_from(galaxy % GALAXIES).unwrap_or(0)].flared += 1;
                }
                _ => {}
            }
        }
        orders.send(Order::Audit)?;
        let books = match timeout(Duration::from_secs(20), reports.recv()).await {
            Ok(Some(Report::Books(books))) => books,
            other => return Err(format!("no books: {other:?}").into()),
        };
        let now = watch.handled();
        println!(
            "round {round:>3}: {:>6} messages/s, stars hold {:>7.1}, clouds {:>7.1} ({:>4.1}% heavy), burst {:>3} {:>3} {:>3}, formed {:>3} {:>3} {:>3}, flared {} {} {}",
            now.wrapping_sub(handled) / 2,
            books.stars,
            books.cloud.mass(),
            100.0 * books.cloud.metal_share(),
            galaxies[0].burst,
            galaxies[1].burst,
            galaxies[2].burst,
            galaxies[0].formed,
            galaxies[1].formed,
            galaxies[2].formed,
            galaxies[0].flared,
            galaxies[1].flared,
            galaxies[2].flared,
        );
        handled = now;
    }
    drop(orders);
    tending.await??;
    Ok(())
}

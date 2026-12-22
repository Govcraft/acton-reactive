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
}

const fn count(round: &mut Round, sighting: Sighting) {
    match sighting {
        Sighting::Burst(_) => round.burst += 1,
        Sighting::Founded { .. } => round.founded += 1,
        Sighting::Enrolled { .. } => round.enrolled += 1,
        Sighting::Thrown { .. } => round.thrown += 1,
        Sighting::Formed { .. } => round.formed += 1,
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
    println!("  time  messages/s   free  bound  clusters  founded  joined  thrown  burst  formed   in stars  in clouds  between");
    let mut handled = watch.handled();
    for round in 1..=rounds {
        sleep(ROUND).await;
        let mut seen = Round::default();
        while let Ok(sighting) = sightings.try_recv() {
            count(&mut seen, sighting);
        }
        orders.send(Order::Audit)?;
        let Some(Report::Books(books)) = reports.recv().await else {
            break;
        };
        let now = watch.handled();
        let rate = f64::from(now.wrapping_sub(handled)) / ROUND.as_secs_f64();
        handled = now;
        println!(
            "{:5}s  {rate:10.0}  {:5}  {:5}  {:8}  {:7}  {:6}  {:6}  {:5}  {:6}  {:9.1}  {:9.1}  {:7.1}",
            round * 2,
            books.free,
            books.bound,
            books.clusters,
            seen.founded,
            seen.enrolled,
            seen.thrown,
            seen.burst,
            seen.formed,
            books.counted,
            books.clouds.mass(),
            books.medium.mass(),
        );
    }
    drop(orders);
    tending.await??;
    Ok(())
}

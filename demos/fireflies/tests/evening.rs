//! Whole meadows on a native runtime: the same actors the page runs.
//!
//! The fireflies here keep a tempo of a day, so nothing flashes unless a
//! test asks for it.

use acton_test::prelude::*;
use fireflies::engine::{tend, Order, Portrait, Sighting, Trouble, Watch};
use fireflies::meadow::Meadow;
use fireflies::rhythm::Tempo;
use runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use runtime::task::JoinHandle;
use runtime::time::timeout;
use std::collections::BTreeSet;
use std::time::Duration;

const PATIENT: Duration = Duration::from_secs(10);

fn quiet() -> Tempo {
    Tempo {
        period: Duration::from_hours(24),
        reaction: Duration::from_millis(4),
        // A rest of nine seconds: long enough that a wave never turns back,
        // short enough that a newborn is all but never born resting.
        rest: 1e-4,
        drift: 0.0,
    }
}

struct Evening {
    orders: UnboundedSender<Order>,
    seen: UnboundedReceiver<Sighting>,
    portraits: UnboundedReceiver<Portrait>,
    tending: JoinHandle<Result<(), Trouble>>,
}

impl Evening {
    /// Starts a meadow and waits until every cell has its firefly.
    async fn begin(meadow: Meadow) -> Self {
        let (watch, seen) = Watch::new();
        let (orders, desk) = unbounded_channel();
        let (painter, portraits) = unbounded_channel();
        let tending = runtime::spawn(tend(meadow, quiet(), 7, watch, desk, painter));
        let mut evening = Self {
            orders,
            seen,
            portraits,
            tending,
        };
        let planted = Sighting::Planted(meadow.cells());
        let born = evening.until(|seen| seen.last() == Some(&planted)).await;
        assert_eq!(born.len(), meadow.cells() as usize + 1, "{born:?}");
        evening
    }

    fn order(&self, order: Order) {
        self.orders.send(order).expect("the meadow is running");
    }

    /// Collects sightings until `done` accepts what has been seen so far.
    async fn until(&mut self, done: impl Fn(&[Sighting]) -> bool) -> Vec<Sighting> {
        let mut seen = Vec::new();
        while !done(&seen) {
            let next = timeout(PATIENT, self.seen.recv()).await;
            let Ok(Some(sighting)) = next else {
                panic!("the meadow went quiet after {seen:?}");
            };
            seen.push(sighting);
        }
        seen
    }

    async fn portrait(&mut self, cell: u32) -> Portrait {
        self.order(Order::Inspect(cell));
        let portrait = timeout(PATIENT, self.portraits.recv()).await;
        portrait
            .expect("the firefly answers in time")
            .expect("the meadow is running")
    }

    async fn lives(&mut self, cells: u32) -> Vec<u32> {
        let mut lives = Vec::new();
        for cell in 0..cells {
            lives.push(self.portrait(cell).await.life);
        }
        lives
    }

    /// Closes the meadow and checks that every actor shut down cleanly.
    async fn end(self) {
        drop(self.orders);
        let closed = timeout(PATIENT, self.tending).await;
        closed
            .expect("the meadow shuts down in time")
            .expect("the tending task was not cancelled")
            .expect("the meadow shuts down cleanly");
    }
}

fn cells(seen: &[Sighting], pick: impl Fn(&Sighting) -> Option<u32>) -> BTreeSet<u32> {
    seen.iter().filter_map(pick).collect()
}

fn died(seen: &[Sighting]) -> BTreeSet<u32> {
    cells(seen, |sighting| match sighting {
        Sighting::Died(cell) => Some(*cell),
        _ => None,
    })
}

fn born(seen: &[Sighting]) -> BTreeSet<u32> {
    cells(seen, |sighting| match sighting {
        Sighting::Born(cell) => Some(*cell),
        _ => None,
    })
}

#[acton_test]
async fn a_spark_travels_from_neighbour_to_neighbour() {
    let mut evening = Evening::begin(Meadow::new(5, 1, 5)).await;

    evening.order(Order::Spark(0));
    let wave = evening.until(|seen| seen.len() == 5).await;
    assert_eq!(
        wave,
        [
            Sighting::Led(0),
            Sighting::Followed(1),
            Sighting::Followed(2),
            Sighting::Followed(3),
            Sighting::Followed(4),
        ]
    );

    let first = evening.portrait(0).await;
    assert_eq!((first.flashes, first.led, first.neighbours), (1, 1, 1));
    let middle = evening.portrait(2).await;
    assert_eq!((middle.flashes, middle.led, middle.neighbours), (1, 0, 2));
    assert!(middle.name.contains("firefly-2"), "{}", middle.name);
    evening.end().await;
}

#[acton_test]
async fn each_colony_restarts_what_its_strategy_says() {
    // Three colonies of four, one in each band of the meadow.
    let meadow = Meadow::new(6, 2, 2);
    let mut evening = Evening::begin(meadow).await;

    // One for one: colony 0 holds cells 0, 1, 6 and 7.
    evening.order(Order::Swat(vec![1]));
    let seen = evening.until(|seen| born(seen).len() == 1).await;
    assert_eq!(seen, [Sighting::Died(1), Sighting::Born(1)]);

    // One for all: colony 1 holds cells 2, 3, 8 and 9.
    evening.order(Order::Swat(vec![3]));
    let seen = evening.until(|seen| born(seen).len() == 4).await;
    assert_eq!(died(&seen), BTreeSet::from([2, 3, 8, 9]));
    assert_eq!(born(&seen), BTreeSet::from([2, 3, 8, 9]));

    // Rest for one: colony 2 started cells 4, 5, 10 and 11 in that order.
    evening.order(Order::Swat(vec![5]));
    let seen = evening.until(|seen| born(seen).len() == 3).await;
    assert_eq!(died(&seen), BTreeSet::from([5, 10, 11]));
    assert_eq!(born(&seen), BTreeSet::from([5, 10, 11]));

    // Nothing else was restarted, then or since.
    assert_eq!(
        evening.lives(meadow.cells()).await,
        [0, 1, 1, 1, 0, 1, 0, 0, 1, 1, 1, 1]
    );
    evening.end().await;
}

#[acton_test]
async fn a_reborn_firefly_rejoins_the_wave() {
    let mut evening = Evening::begin(Meadow::new(3, 1, 3)).await;

    evening.order(Order::Swat(vec![1]));
    let seen = evening.until(|seen| born(seen).len() == 1).await;
    assert_eq!(seen, [Sighting::Died(1), Sighting::Born(1)]);

    // The new actor in the middle has a new handle. Both neighbours must
    // have learned it for the spark to cross.
    evening.order(Order::Spark(0));
    let wave = evening.until(|seen| seen.len() == 3).await;
    assert_eq!(
        wave,
        [
            Sighting::Led(0),
            Sighting::Followed(1),
            Sighting::Followed(2)
        ]
    );
    let reborn = evening.portrait(1).await;
    assert_eq!((reborn.life, reborn.flashes, reborn.neighbours), (1, 1, 2));
    evening.end().await;
}

#[acton_test]
async fn one_broadcast_retunes_every_firefly() {
    let mut evening = Evening::begin(Meadow::new(3, 2, 3)).await;

    // Each firefly's timer was set for a day. The new tempo replaces it.
    evening.order(Order::Retune(Tempo::from_dials(400, 10, 50, 0)));
    let flashed = |seen: &[Sighting]| {
        cells(seen, |sighting| match sighting {
            Sighting::Led(cell) | Sighting::Followed(cell) => Some(*cell),
            _ => None,
        })
    };
    let seen = evening.until(|seen| flashed(seen).len() == 6).await;
    assert_eq!(flashed(&seen), BTreeSet::from([0, 1, 2, 3, 4, 5]));
    evening.end().await;
}

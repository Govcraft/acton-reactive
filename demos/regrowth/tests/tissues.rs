//! What each tissue does when it loses cells, from the outside.

use acton_reactive::prelude::*;
use acton_test::prelude::*;
use regrowth::growth::{slide, Sizes, GROWN};
use regrowth::tissue::{prepare, Event, Pace, Poke};
use runtime::mpsc::{unbounded_channel, UnboundedReceiver};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

const PATIENT: Duration = Duration::from_secs(20);

// Where the cells of a small slide are.
const VILLUS: Range<u32> = 0..30;
const CYST: Range<u32> = 60..76;
const ARM: Range<u32> = 92..292;
const FINGER: Range<u32> = 292..312;
const ALL: Range<u32> = 0..332;

fn small() -> Sizes {
    Sizes {
        villi: vec![30, 30],
        cysts: vec![16, 16],
        arm: 200,
        fingers: vec![20, 20],
        row: 10,
        finger_row: 3,
    }
}

fn quick() -> Pace {
    Pace {
        stage: Duration::from_millis(4),
        outwards: Duration::from_millis(1),
        patience: Arc::new(RestartLimiterConfig {
            initial_backoff_ms: 40,
            max_backoff_ms: 40,
            ..(*Pace::default().patience).clone()
        }),
    }
}

/// A slide and everything that happened on it.
struct Bench {
    app: ActorRuntime,
    slide: ActorHandle,
    seen: UnboundedReceiver<Event>,
}

impl Bench {
    /// A slide whose cells are all grown.
    async fn new() -> Self {
        let mut app = ActonApp::launch_async().await;
        let (watch, seen) = unbounded_channel();
        let slide = prepare(&mut app, slide(&small()), quick(), watch).await;
        let mut bench = Self { app, slide, seen };
        bench.grown(ALL).await;
        bench
    }

    /// Everything until all of these cells have grown, each after it was
    /// last born.
    async fn grown(&mut self, cells: Range<u32>) -> Vec<Event> {
        let mut left: Vec<u32> = cells.collect();
        let mut events = Vec::new();
        while !left.is_empty() {
            let next = runtime::time::timeout(PATIENT, self.seen.recv()).await;
            let Ok(Some(event)) = next else {
                panic!("{left:?} never grew: {events:?}");
            };
            events.push(event);
            if let Event::Grew { cell, stage } = event {
                if stage == u32::from(GROWN) {
                    left.retain(|it| *it != cell);
                }
            }
        }
        events
    }

    async fn poke(&self, cells: impl IntoIterator<Item = u32>) {
        for cell in cells {
            self.slide.send(Poke { cell }).await;
        }
    }

    async fn end(mut self) {
        self.app.shutdown_all().await.expect("it stops");
    }
}

fn stopped(events: &[Event]) -> Vec<u32> {
    let cell = |event: &Event| match event {
        Event::Stopped { cell } => Some(*cell),
        _ => None,
    };
    events.iter().filter_map(cell).collect()
}

/// Which cells were started. A supervisor launches them
/// in this order, but side by side, so on several threads any of them can be
/// the first to be there.
fn born(events: &[Event]) -> Vec<u32> {
    let cell = |event: &Event| match event {
        Event::Born { cell } => Some(*cell),
        _ => None,
    };
    sorted(events.iter().filter_map(cell).collect())
}

fn sorted(mut cells: Vec<u32>) -> Vec<u32> {
    cells.sort_unstable();
    cells
}

/// Hurts one cell of a grown slide, and tells everything that happens until
/// these cells have grown again.
async fn hurt(cell: u32, replaced: Range<u32>) -> Vec<Event> {
    let mut bench = Bench::new().await;
    bench.poke([cell]).await;
    let events = bench.grown(replaced.clone()).await;
    assert_eq!(events[0], Event::Hurt { cell });
    assert_eq!(born(&events), replaced.clone().collect::<Vec<_>>());
    assert_eq!(sorted(stopped(&events)), replaced.collect::<Vec<_>>());
    bench.end().await;
    events
}

#[acton_test]
async fn a_lining_replaces_only_the_cell_that_was_hurt() {
    hurt(VILLUS.start + 7, VILLUS.start + 7..VILLUS.start + 8).await;
}

#[acton_test]
async fn a_cyst_starts_again_with_all_its_cells_and_no_other_cyst_does() {
    let cell = CYST.start + 5;
    let events = hurt(cell, CYST).await;
    let mut order = vec![cell];
    order.extend(CYST.rev().filter(|it| *it != cell));
    assert_eq!(stopped(&events), order);
}

#[acton_test]
async fn an_arm_regrows_what_was_beyond_the_cut_with_the_whole_hand() {
    let cut = ARM.start + 120;
    let events = hurt(cut, cut..ALL.end).await;
    // No finger grows before the arm it grows from is finished.
    let last = |event: &Event| matches!(event, Event::Grew { cell, stage } if ARM.contains(cell) && *stage == u32::from(GROWN));
    let first = |event: &Event| matches!(event, Event::Grew { cell, .. } if *cell >= ARM.end);
    assert!(events.iter().rposition(last) < events.iter().position(first));
}

#[acton_test]
async fn a_cut_finger_costs_no_other_finger() {
    hurt(FINGER.start + 12, FINGER.start + 12..FINGER.end).await;
}

#[acton_test]
async fn everything_grows_back_when_many_cells_are_hurt_at_once() {
    let mut bench = Bench::new().await;
    let cut = ARM.start + 80;
    let wounds = (VILLUS.start + 3..VILLUS.start + 12)
        .chain(CYST.start + 2..CYST.start + 9)
        .chain((cut..cut + 30).rev())
        .chain(FINGER.start + 4..FINGER.start + 9);
    bench.poke(wounds).await;
    let events = bench.grown(cut..ALL.end).await;
    // What is nearer the body stays, and so do the other groups.
    let touched = |cell: &u32| {
        (VILLUS.start + 3..VILLUS.start + 12).contains(cell) || CYST.contains(cell) || *cell >= cut
    };
    let strangers: Vec<u32> = stopped(&events)
        .into_iter()
        .filter(|cell| !touched(cell))
        .collect();
    assert_eq!(strangers, []);

    // All of them still answer to their supervisors.
    for cell in [VILLUS.start + 5, CYST.start + 3, cut + 10] {
        bench.poke([cell]).await;
        bench.grown(cell..cell + 1).await;
    }
    bench.end().await;
}

#[acton_test]
async fn a_group_that_loses_one_cell_too_often_is_started_again_itself() {
    let mut bench = Bench::new().await;
    let cell = VILLUS.start + 3;
    for _ in 0..3 {
        bench.poke([cell]).await;
        let events = bench.grown(cell..cell + 1).await;
        assert_eq!(stopped(&events), [cell]);
    }
    bench.poke([cell]).await;
    let events = bench.grown(VILLUS).await;
    let gave_up = Event::GaveUp {
        first: VILLUS.start,
        cells: 30,
    };
    assert!(events.contains(&gave_up), "{events:?}");
    // The other groups never heard of it.
    assert_eq!(sorted(stopped(&events)), VILLUS.collect::<Vec<_>>());
    bench.end().await;
}

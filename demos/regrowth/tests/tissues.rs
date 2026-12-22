//! What each tissue does when it loses a cell, from the outside.

use acton_reactive::prelude::*;
use acton_test::prelude::*;
use regrowth::growth::{Kind, CELLS, GROWN};
use regrowth::tissue::{prepare, Event, Pace, Poke};
use runtime::mpsc::{unbounded_channel, UnboundedReceiver};
use std::sync::Arc;
use std::time::Duration;

const PATIENT: Duration = Duration::from_secs(20);
const HURT: u32 = 3;

fn quick() -> Pace {
    Pace {
        stage: Duration::from_millis(4),
        patience: Arc::new(RestartLimiterConfig {
            initial_backoff_ms: 20,
            max_backoff_ms: 20,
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
    /// A slide whose tissues are all grown.
    async fn new() -> Self {
        let mut app = ActonApp::launch_async().await;
        let (watch, seen) = unbounded_channel();
        let slide = prepare(&mut app, quick(), watch).await;
        let mut bench = Self { app, slide, seen };
        bench.grown(3 * CELLS).await;
        bench
    }

    /// Everything until this many cells have grown.
    async fn grown(&mut self, cells: usize) -> Vec<Event> {
        let mut left = cells;
        self.until(|event| {
            left -= usize::from(
                matches!(event, Event::Grew { stage, .. } if *stage == u32::from(GROWN)),
            );
            left == 0
        })
        .await
    }

    async fn until(&mut self, mut done: impl FnMut(&Event) -> bool) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            let next = runtime::time::timeout(PATIENT, self.seen.recv()).await;
            let Ok(Some(event)) = next else {
                panic!("it never came to that: {events:?}");
            };
            events.push(event);
            if done(&event) {
                return events;
            }
        }
    }

    async fn poke(&self, kind: Kind, cell: u32) {
        let tissue = kind.number();
        self.slide.send(Poke { tissue, cell }).await;
    }

    async fn end(mut self) {
        self.app.shutdown_all().await.expect("it stops");
    }
}

fn stopped(events: &[Event]) -> Vec<u32> {
    let cell = |event: &Event| match event {
        Event::Stopped { cell, .. } => Some(*cell),
        _ => None,
    };
    events.iter().filter_map(cell).collect()
}

/// Which cells were started. A tissue launches them in this order, but side
/// by side, so on several threads any of them can be the first to be there.
fn born(events: &[Event]) -> Vec<u32> {
    let cell = |event: &Event| match event {
        Event::Born { cell, life, .. } => {
            assert_eq!(*life, 1, "each is replaced once");
            Some(*cell)
        }
        _ => None,
    };
    let mut cells: Vec<u32> = events.iter().filter_map(cell).collect();
    cells.sort_unstable();
    cells
}

fn finished(events: &[Event]) -> Vec<u32> {
    let cell = |event: &Event| match event {
        Event::Grew { cell, stage, .. } if *stage == u32::from(GROWN) => Some(*cell),
        _ => None,
    };
    events.iter().filter_map(cell).collect()
}

/// Hurts one cell of a grown tissue, and tells everything that happens until
/// so many cells have grown again. Nothing may happen to the other tissues.
async fn hurt(kind: Kind, replaced: usize) -> Vec<Event> {
    let mut bench = Bench::new().await;
    bench.poke(kind, HURT).await;
    let events = bench.grown(replaced).await;
    let elsewhere = events.iter().filter(|it| it.packed()[1] != kind.number());
    assert_eq!(elsewhere.count(), 0, "{events:?}");
    assert_eq!(
        events[0],
        Event::Hurt {
            tissue: kind.number(),
            cell: HURT
        }
    );
    bench.end().await;
    events
}

#[acton_test]
async fn a_lining_replaces_only_the_cell_that_was_hurt() {
    let events = hurt(Kind::Lining, 1).await;
    assert_eq!(stopped(&events), [HURT]);
    assert_eq!(born(&events), [HURT]);
}

#[acton_test]
async fn a_cyst_starts_again_with_all_its_cells() {
    let events = hurt(Kind::Cyst, CELLS).await;
    assert_eq!(stopped(&events), [HURT, 7, 6, 5, 4, 2, 1, 0]);
    assert_eq!(born(&events), [0, 1, 2, 3, 4, 5, 6, 7]);
}

#[acton_test]
async fn a_limb_regrows_what_was_beyond_the_cut_from_there_outwards() {
    let events = hurt(Kind::Limb, 5).await;
    assert_eq!(stopped(&events), [HURT, 7, 6, 5, 4]);
    assert_eq!(born(&events), [HURT, 4, 5, 6, 7]);
    assert_eq!(finished(&events), [HURT, 4, 5, 6, 7]);
}

#[acton_test]
async fn a_tissue_that_loses_one_cell_too_often_is_started_again_itself() {
    let mut bench = Bench::new().await;
    let tissue = Kind::Lining.number();
    for replaced in 1..=3 {
        bench.poke(Kind::Lining, HURT).await;
        let events = bench.grown(1).await;
        let restarts = events.iter().find_map(|event| match event {
            Event::Born { restarts, .. } => Some(*restarts),
            _ => None,
        });
        assert_eq!(restarts, Some(replaced));
    }
    bench.poke(Kind::Lining, HURT).await;
    let events = bench.grown(CELLS).await;
    let fallen = events.iter().position(|it| *it == Event::Fallen { tissue });
    let raised = events
        .iter()
        .position(|it| *it == Event::Raised { tissue, life: 1 });
    assert!(fallen.is_some() && fallen < raised, "{events:?}");
    let mut gone = stopped(&events);
    assert_eq!(gone.remove(0), HURT);
    gone.sort_unstable();
    assert_eq!(gone, [0, 1, 2, 4, 5, 6, 7]);
    // The others never heard of it.
    assert!(events.iter().all(|it| it.packed()[1] == tissue));
    bench.end().await;
}

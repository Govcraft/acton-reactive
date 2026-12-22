//! Living cells on a bench, and what happens to them.

use acton_reactive::prelude::*;
use regrowth::growth::{Group, GROWN};
use regrowth::tissue::{prepare, Event, Pace, Poke};
use runtime::mpsc::{unbounded_channel, UnboundedReceiver};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

const PATIENT: Duration = Duration::from_secs(20);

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

/// Living cells and everything that happened on it.
pub struct Bench {
    app: ActorRuntime,
    slide: ActorHandle,
    seen: UnboundedReceiver<Event>,
}

impl Bench {
    /// These cells once they are all grown.
    pub async fn new(group: Group, all: Range<u32>) -> Self {
        let mut app = ActonApp::launch_async().await;
        let (watch, seen) = unbounded_channel();
        let slide = prepare(&mut app, group, quick(), watch)
            .await
            .expect("it isn't nested too deep");
        let mut bench = Self { app, slide, seen };
        bench.grown(all).await;
        bench
    }

    /// Everything until all of these cells have grown, each after it was
    /// last born.
    pub async fn grown(&mut self, cells: Range<u32>) -> Vec<Event> {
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

    pub async fn poke(&self, cells: impl IntoIterator<Item = u32>) {
        for cell in cells {
            self.slide.send(Poke { cell }).await;
        }
    }

    pub async fn end(mut self) {
        self.app.shutdown_all().await.expect("it stops");
    }
}

pub fn stopped(events: &[Event]) -> Vec<u32> {
    let cell = |event: &Event| match event {
        Event::Stopped { cell } => Some(*cell),
        _ => None,
    };
    events.iter().filter_map(cell).collect()
}

/// Which cells were started. A supervisor launches them in order, but side by
/// side, so on several threads any of them can be the first to be there.
pub fn born(events: &[Event]) -> Vec<u32> {
    let cell = |event: &Event| match event {
        Event::Born { cell } => Some(*cell),
        _ => None,
    };
    sorted(events.iter().filter_map(cell).collect())
}

pub fn sorted(mut cells: Vec<u32>) -> Vec<u32> {
    cells.sort_unstable();
    cells
}

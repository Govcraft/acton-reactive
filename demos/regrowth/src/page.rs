//! What the web page calls. Nothing here decides anything about the
//! tissues: it starts them and carries words between the page and the
//! actors.

use crate::growth::{nerve, slide, Group, Sizes, Stretch};
use crate::tissue::{prepare, Event, Pace, Poke};
use acton_reactive::prelude::{ActonApp, ActorHandleInterface};
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use wasm_bindgen::prelude::*;

/// A slide with its living tissues.
#[wasm_bindgen]
pub struct Slide {
    pokes: UnboundedSender<Poke>,
    seen: UnboundedReceiver<Event>,
    pace: Pace,
}

#[wasm_bindgen]
impl Slide {
    /// Starts so many cells around each villus of a gut, in each cyst of a
    /// testis, in an arm and in each of its fingers. The cells are numbered
    /// in this order, and those of the arm and its fingers outwards. Of the
    /// arm, `row` lie side by side, and `finger_row` of a finger.
    #[wasm_bindgen(constructor)]
    pub fn open(
        villi: Vec<u32>,
        cysts: Vec<u32>,
        arm: u32,
        fingers: Vec<u32>,
        row: u32,
        finger_row: u32,
    ) -> Result<Self, JsError> {
        Self::of(slide(&Sizes {
            villi,
            cysts,
            arm,
            fingers,
            row,
            finger_row,
        }))
    }

    /// Starts nerve cells with their fibres, stretch by stretch. A stretch
    /// goes from one fork to the next and comes before its `branches`, each
    /// of which comes with all of its own. The segments are numbered in this
    /// order, outwards from the cell body.
    pub fn nerve(segments: &[u32], branches: &[u32]) -> Result<Self, JsError> {
        let both = segments.iter().zip(branches);
        let stretches: Vec<Stretch> = both
            .map(|(&segments, &branches)| Stretch { segments, branches })
            .collect();
        Self::of(nerve(&stretches))
    }

    /// Hurts a cell.
    pub fn poke(&self, cell: u32) {
        self.pokes.send(Poke { cell }).ok();
    }

    /// What happened since the last call, three numbers for each event: what
    /// it was, its cell and one more. What it was is 0 for a cell that
    /// started, 1 for one that reached a stage, 2 for one that was hurt, 3
    /// for one that stopped, and 4 for a supervisor that gave up, with its
    /// first cell and how many it has.
    pub fn events(&mut self) -> Vec<u32> {
        let mut words = Vec::new();
        while let Ok(event) = self.seen.try_recv() {
            words.extend(event.packed());
        }
        words
    }

    /// How often a supervisor replaces the same cell within
    /// [`span`](Self::span).
    #[wasm_bindgen(getter)]
    pub fn allowance(&self) -> u32 {
        self.pace.patience.max_restarts
    }

    /// The time that a cell's restarts are counted in, in seconds.
    #[wasm_bindgen(getter)]
    pub fn span(&self) -> f64 {
        std::time::Duration::from_secs(self.pace.patience.window_secs).as_secs_f64()
    }
}

impl Slide {
    /// Starts these cells with all their supervisors.
    fn of(group: Group) -> Result<Self, JsError> {
        group.check()?;
        let pace = Pace::default();
        let (watch, seen) = unbounded_channel();
        let (pokes, mut orders) = unbounded_channel();
        let begun = pace.clone();
        acton_web::spawn(async move {
            let mut app = ActonApp::launch_async().await;
            let Ok(slide) = prepare(&mut app, group, begun, watch).await else {
                return;
            };
            while let Some(poke) = orders.recv().await {
                slide.send(poke).await;
            }
            // The page has let go of the slide.
            app.shutdown_all().await.ok();
        });
        Ok(Self { pokes, seen, pace })
    }
}

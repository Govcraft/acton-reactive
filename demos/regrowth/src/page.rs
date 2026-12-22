//! What the web page calls. Nothing here decides anything about the
//! tissues: it starts them and carries words between the page and the
//! actors.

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
    /// Starts the tissues.
    #[wasm_bindgen(constructor)]
    pub fn open() -> Self {
        let pace = Pace::default();
        let (watch, seen) = unbounded_channel();
        let (pokes, mut orders) = unbounded_channel();
        let begun = pace.clone();
        acton_web::spawn(async move {
            let mut app = ActonApp::launch_async().await;
            let slide = prepare(&mut app, begun, watch).await;
            while let Some(poke) = orders.recv().await {
                slide.send(poke).await;
            }
            // The page has let go of the slide.
            app.shutdown_all().await.ok();
        });
        Self { pokes, seen, pace }
    }

    /// Hurts a cell. Both numbers count from 0.
    pub fn poke(&self, tissue: u32, cell: u32) {
        self.pokes.send(Poke { tissue, cell }).ok();
    }

    /// What happened since the last call, five numbers for each event: what
    /// it was, its tissue, its cell and two more. What it was is 0 for a
    /// tissue that started, 1 for one that stopped, 2 for a cell that started,
    /// 3 for one that grew, 4 for one that was hurt and 5 for one that
    /// stopped.
    pub fn events(&mut self) -> Vec<u32> {
        let mut words = Vec::new();
        while let Ok(event) = self.seen.try_recv() {
            words.extend(event.packed());
        }
        words
    }

    /// How often a tissue replaces the same cell within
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

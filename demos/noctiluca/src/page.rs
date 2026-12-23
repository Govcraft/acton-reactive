//! What the web page calls. Nothing here decides anything about the sea: it
//! starts the actors and carries words between them and the page.

use crate::engine::{Basin, Board, Reach};
use crate::flow::Flow;
use crate::water::{Climate, Stir, Water};
use acton_reactive::prelude::ActonApp;
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use core::time::Duration;
use std::sync::{Arc, OnceLock};
use wasm_bindgen::prelude::*;

/// The water, in a worker of its own.
#[wasm_bindgen]
pub struct Spring {
    orders: UnboundedSender<Vec<Stir>>,
    flows: UnboundedReceiver<Vec<f32>>,
}

#[wasm_bindgen]
impl Spring {
    /// Still water on so many points, `ratio` times as wide as it is high.
    /// Each step takes `beat` milliseconds of its time.
    #[wasm_bindgen(constructor)]
    pub fn open(across: u32, down: u32, ratio: f32, seed: u32, beat: u32) -> Self {
        let points = |count| usize::try_from(count).unwrap_or(1);
        let (across, down) = (points(across), points(down));
        let (orders, mut desk) = unbounded_channel::<Vec<Stir>>();
        let (says, flows) = unbounded_channel();
        let beat = Duration::from_millis(u64::from(beat));
        drop(acton_web::spawn(async move {
            let mut app = ActonApp::launch_async().await;
            let water = Water::new(across, down, ratio, Climate::default(), u64::from(seed));
            let basin = Basin::open(&mut app, water, says).await;
            while let Some(stirs) = desk.recv().await {
                basin.onward(stirs, beat).await;
            }
        }));
        Self { orders, flows }
    }

    /// Lets the water flow on for one beat. A push is five numbers: where,
    /// how much speed it gives both ways, and how far it reaches.
    pub fn onward(&self, pushes: &[f32]) {
        let stirs = pushes.chunks_exact(5).filter_map(|push| match *push {
            [x, y, across, down, reach] => Some(Stir {
                at: [x, y],
                push: [across, down],
                reach,
            }),
            _ => None,
        });
        self.orders.send(stirs.collect()).ok();
    }

    /// How the water flows after the next beat, if that is worked out.
    pub fn flow(&mut self) -> Option<Vec<f32>> {
        self.flows.try_recv().ok()
    }
}

/// A grid and its share of the specks, in one of the other workers.
#[wasm_bindgen]
pub struct Shoal {
    flows: UnboundedSender<Flow>,
    board: Arc<OnceLock<Arc<Board>>>,
    points: (usize, usize),
    ratio: f32,
    beat: Duration,
}

#[wasm_bindgen]
impl Shoal {
    /// Starts so many specks, which hear of water on so many points every
    /// `beat` milliseconds. The sea is `ratio` times as wide as it is high.
    #[wasm_bindgen(constructor)]
    pub fn open(specks: u32, seed: u32, across: u32, down: u32, ratio: f32, beat: u32) -> Self {
        let points = |count| usize::try_from(count).unwrap_or(1);
        let (flows, mut heard) = unbounded_channel::<Flow>();
        let board = Arc::new(OnceLock::new());
        let place = Arc::clone(&board);
        drop(acton_web::spawn(async move {
            let mut app = ActonApp::launch_async().await;
            let reach = Reach::open(&mut app, specks, u64::from(seed)).await;
            place.set(reach.board()).ok();
            while let Some(flow) = heard.recv().await {
                reach.carry(flow).await;
            }
        }));
        Self {
            flows,
            board,
            points: (points(across), points(down)),
            ratio,
            beat: Duration::from_millis(u64::from(beat)),
        }
    }

    /// Whether all its specks have started.
    pub fn ready(&self) -> bool {
        self.board.get().is_some()
    }

    /// Tells it how the water flows for the next beat.
    pub fn carry(&self, speeds: &[f32]) {
        let speeds = speeds.chunks_exact(2).map(|speed| match *speed {
            [across, down] => [across, down],
            _ => [0.0; 2],
        });
        if let Some(flow) = Flow::new(self.points, self.ratio, speeds.collect(), self.beat) {
            self.flows.send(flow).ok();
        }
    }

    /// The ways all its specks take in this beat, four words each, once
    /// every one of them has said so.
    pub fn legs(&self) -> Option<Vec<u32>> {
        self.board.get()?.read()
    }

    /// Messages its actors have handled so far, wrapping at 2^32.
    pub fn handled(&self) -> u32 {
        self.board.get().map_or(0, |board| board.handled())
    }
}

//! What the web page calls. Nothing here decides anything about the
//! fireflies: it starts the meadow and carries words between the page
//! and the actors.

use crate::engine::{tend, Order, Portrait, Sighting, Watch};
use crate::meadow::{Care, Meadow};
use crate::rhythm::Tempo;
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use wasm_bindgen::prelude::*;

/// A running meadow.
#[wasm_bindgen]
pub struct Field {
    meadow: Meadow,
    watch: Watch,
    sightings: UnboundedReceiver<Sighting>,
    orders: UnboundedSender<Order>,
    portraits: UnboundedReceiver<Portrait>,
    troubles: UnboundedReceiver<String>,
}

#[wasm_bindgen]
impl Field {
    /// Starts a meadow of `cols` by `rows` fireflies in colonies `side`
    /// fireflies wide. `seed` makes one evening differ from the next.
    #[wasm_bindgen(constructor)]
    pub fn open(cols: u32, rows: u32, side: u32, seed: u32) -> Self {
        let meadow = Meadow::new(cols, rows, side);
        let (watch, sightings) = Watch::new();
        let (orders, desk) = unbounded_channel();
        let (painter, portraits) = unbounded_channel();
        let (complaints, troubles) = unbounded_channel();
        let tending = tend(meadow, Tempo::default(), seed, watch.clone(), desk, painter);
        drop(acton_web::spawn(async move {
            if let Err(trouble) = tending.await {
                complaints.send(trouble.to_string()).ok();
            }
        }));
        Self {
            meadow,
            watch,
            sightings,
            orders,
            portraits,
            troubles,
        }
    }

    /// Everything seen since the last call, one word per sighting: the
    /// kind in the top four bits and the cell below them.
    pub fn sightings(&mut self) -> Vec<u32> {
        let mut seen = Vec::with_capacity(self.sightings.len());
        while let Ok(sighting) = self.sightings.try_recv() {
            seen.push(sighting.packed());
        }
        seen
    }

    /// Messages the actors have handled so far, wrapping at 2^32.
    pub fn handled(&self) -> u32 {
        self.watch.handled()
    }

    /// The number of colonies, then the first column of the second and
    /// of the third band.
    pub fn layout(&self) -> Vec<u32> {
        let [second, third] = self.meadow.band_edges();
        vec![self.meadow.colonies(), second, third]
    }

    /// The cells that restart together with `cell`, itself included.
    pub fn kin(&self, cell: u32) -> Vec<u32> {
        let colony = self.meadow.colony_of(cell);
        let members = self.meadow.members(colony);
        match self.meadow.care_of(colony) {
            Care::OneForOne => vec![cell],
            Care::OneForAll => members,
            Care::RestForOne => members
                .into_iter()
                .skip_while(|&member| member != cell)
                .collect(),
        }
    }

    /// Stops every firefly within `radius` cells of a cell.
    pub fn swat(&self, col: u32, row: u32, radius: u32) {
        self.order(Order::Swat(self.meadow.within(col, row, radius)));
    }

    /// Stops every firefly in the meadow.
    pub fn swat_all(&self) {
        self.order(Order::Swat((0..self.meadow.cells()).collect()));
    }

    /// Makes one firefly flash now.
    pub fn spark(&self, cell: u32) {
        self.order(Order::Spark(cell));
    }

    /// Broadcasts a new tempo: two times in milliseconds, two shares in
    /// percent.
    pub fn retune(&self, period: u32, reaction: u32, rest: u32, drift: u32) {
        self.order(Order::Retune(Tempo::from_dials(
            period, reaction, rest, drift,
        )));
    }

    /// Asks one firefly to describe itself. The answer arrives through
    /// [`Field::portrait`].
    pub fn inspect(&self, cell: u32) {
        self.order(Order::Inspect(cell));
    }

    /// The newest answer to [`Field::inspect`], if one has arrived.
    pub fn portrait(&mut self) -> Option<Likeness> {
        let mut newest = None;
        while let Ok(portrait) = self.portraits.try_recv() {
            let colony = self.meadow.colony_of(portrait.cell);
            newest = Some(Likeness::new(portrait, colony));
        }
        newest
    }

    /// Why the meadow stopped, if it did.
    pub fn trouble(&mut self) -> Option<String> {
        self.troubles.try_recv().ok()
    }

    fn order(&self, order: Order) {
        // Once the meadow has stopped, `trouble` says why.
        self.orders.send(order).ok();
    }
}

/// One firefly's description of itself.
#[wasm_bindgen(getter_with_clone)]
pub struct Likeness {
    /// The cell it lives in.
    #[wasm_bindgen(readonly)]
    pub cell: u32,
    /// The colony that supervises that cell.
    #[wasm_bindgen(readonly)]
    pub colony: u32,
    /// How many fireflies lived in this cell before it.
    #[wasm_bindgen(readonly)]
    pub life: u32,
    /// Its flashes so far.
    #[wasm_bindgen(readonly)]
    pub flashes: u32,
    /// How many of those its own timer started.
    #[wasm_bindgen(readonly)]
    pub led: u32,
    /// How many neighbours it has been introduced to.
    #[wasm_bindgen(readonly)]
    pub neighbours: u32,
    /// Its full actor name.
    #[wasm_bindgen(readonly)]
    pub name: String,
}

impl Likeness {
    fn new(portrait: Portrait, colony: u32) -> Self {
        Self {
            cell: portrait.cell,
            colony,
            life: portrait.life,
            flashes: portrait.flashes,
            led: portrait.led,
            neighbours: portrait.neighbours,
            name: portrait.name,
        }
    }
}

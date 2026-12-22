//! What the web page calls. Nothing here decides anything about the
//! stars: it starts the sky and carries words between the page and the
//! actors.

use crate::engine::{tend, Order, Portrait, Report, Sighting, Watch};
use crate::sky::{Care, Sky};
use crate::stellar::Laws;
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

/// A running sky.
#[wasm_bindgen]
pub struct Field {
    sky: Arc<Sky>,
    watch: Watch,
    sightings: UnboundedReceiver<Sighting>,
    orders: UnboundedSender<Order>,
    reports: UnboundedReceiver<Report>,
    troubles: UnboundedReceiver<String>,
}

#[wasm_bindgen]
impl Field {
    /// Starts a sky of about `stars` stars. `seed` makes one sky differ
    /// from the next.
    #[wasm_bindgen(constructor)]
    pub fn open(stars: u32, seed: u32) -> Self {
        let sky = Arc::new(Sky::new(stars, 12, seed));
        let (watch, sightings) = Watch::new();
        let (orders, desk) = unbounded_channel();
        let (reporter, reports) = unbounded_channel();
        let (complaints, troubles) = unbounded_channel();
        let tending = tend(
            sky.clone(),
            Laws::default(),
            seed,
            watch.clone(),
            desk,
            reporter,
        );
        drop(acton_web::spawn(async move {
            if let Err(trouble) = tending.await {
                complaints.send(trouble.to_string()).ok();
            }
        }));
        Self {
            sky,
            watch,
            sightings,
            orders,
            reports,
            troubles,
        }
    }

    /// Everything seen since the last call, two words per sighting. The
    /// kind is in the top four bits of the first.
    pub fn sightings(&mut self) -> Vec<u32> {
        let mut seen = Vec::with_capacity(2 * self.sightings.len());
        while let Ok(sighting) = self.sightings.try_recv() {
            seen.extend(sighting.packed());
        }
        seen
    }

    /// Messages the actors have handled so far, wrapping at 2^32.
    pub fn handled(&self) -> u32 {
        self.watch.handled()
    }

    /// The number of stars, of clusters and of stars in each cluster.
    pub fn layout(&self) -> Vec<u32> {
        vec![self.sky.stars(), self.sky.clusters(), self.sky.crowd()]
    }

    /// Where every star sits in the plane of its galaxy: two numbers a
    /// star, with the core at the origin and the rim one unit away.
    pub fn homes(&self) -> Vec<f64> {
        (0..self.sky.stars())
            .flat_map(|star| <[f64; 2]>::from(self.sky.home(star)))
            .collect()
    }

    /// Where the middle of every cluster sits, in the same way.
    pub fn centres(&self) -> Vec<f64> {
        (0..self.sky.clusters())
            .flat_map(|cluster| <[f64; 2]>::from(self.sky.centre(cluster)))
            .collect()
    }

    /// The typical distance between a star and its nearest neighbour.
    pub fn grain(&self) -> f64 {
        self.sky.grain()
    }

    /// The stars whose light and matter reach `star`.
    pub fn reached(&self, star: u32) -> Vec<u32> {
        self.sky.neighbours(star).to_vec()
    }

    /// The stars that form again together with `star`, itself included.
    pub fn kin(&self, star: u32) -> Vec<u32> {
        let cluster = self.sky.cluster_of(star);
        let members = self.sky.members(cluster);
        match Sky::care_of(self.sky.galaxy_of(cluster)) {
            Care::OneForOne => vec![star],
            Care::OneForAll => members.collect(),
            Care::RestForOne => members.skip_while(|&member| member != star).collect(),
        }
    }

    /// Pours heat into these stars: `percent` of what a star can take.
    pub fn heat(&self, stars: Vec<u32>, percent: u32) {
        self.order(Order::Heat(stars, f64::from(percent.min(400)) / 100.0));
    }

    /// Makes the core of a galaxy flare.
    pub fn flare(&self, galaxy: u32) {
        self.order(Order::Flare(galaxy));
    }

    /// Broadcasts new laws: the shock in percent, the cooling time in
    /// milliseconds, the giants in percent and the wind in tenths of a
    /// percent.
    pub fn decree(&self, shock: u32, cooling: u32, giants: u32, wind: u32) {
        self.order(Order::Decree(Laws::from_dials(
            shock, cooling, giants, wind,
        )));
    }

    /// Asks one star to describe itself. The answer arrives through
    /// [`Field::portrait`].
    pub fn inspect(&self, star: u32) {
        self.order(Order::Inspect(star));
    }

    /// The newest answer to [`Field::inspect`], if one has arrived.
    pub fn portrait(&mut self) -> Option<Likeness> {
        let mut newest = None;
        while let Ok(report) = self.reports.try_recv() {
            if let Report::Portrait(portrait) = report {
                let cluster = self.sky.cluster_of(portrait.star);
                newest = Some(Likeness::new(
                    portrait,
                    cluster,
                    self.sky.galaxy_of(cluster),
                ));
            }
        }
        newest
    }

    /// Why the sky stopped, if it did.
    pub fn trouble(&mut self) -> Option<String> {
        self.troubles.try_recv().ok()
    }

    fn order(&self, order: Order) {
        // Once the sky has stopped, `trouble` says why.
        self.orders.send(order).ok();
    }
}

/// One star's description of itself.
#[wasm_bindgen(getter_with_clone)]
pub struct Likeness {
    /// The star.
    #[wasm_bindgen(readonly)]
    pub star: u32,
    /// The cluster that supervises it.
    #[wasm_bindgen(readonly)]
    pub cluster: u32,
    /// The galaxy of that cluster.
    #[wasm_bindgen(readonly)]
    pub galaxy: u32,
    /// How many stars were in this place before it.
    #[wasm_bindgen(readonly)]
    pub life: u32,
    /// Its mass.
    #[wasm_bindgen(readonly)]
    pub mass: f64,
    /// How much of that is hydrogen.
    #[wasm_bindgen(readonly)]
    pub hydrogen: f64,
    /// How much of it is helium.
    #[wasm_bindgen(readonly)]
    pub helium: f64,
    /// How much of it is heavier than helium.
    #[wasm_bindgen(readonly)]
    pub metals: f64,
    /// Its heat, as a share of the limit.
    #[wasm_bindgen(readonly)]
    pub heat: f64,
    /// Its surface temperature.
    #[wasm_bindgen(readonly)]
    pub warmth: f64,
    /// How often it has burned and shone.
    #[wasm_bindgen(readonly)]
    pub beats: u32,
    /// How many supernovae have hit it.
    #[wasm_bindgen(readonly)]
    pub shocks: u32,
    /// How many neighbours it has been introduced to.
    #[wasm_bindgen(readonly)]
    pub neighbours: u32,
    /// Its full actor name.
    #[wasm_bindgen(readonly)]
    pub name: String,
}

impl Likeness {
    fn new(portrait: Portrait, cluster: u32, galaxy: u32) -> Self {
        Self {
            star: portrait.star,
            cluster,
            galaxy,
            life: portrait.life,
            mass: portrait.matter.mass(),
            hydrogen: portrait.matter.hydrogen,
            helium: portrait.matter.helium,
            metals: portrait.matter.metals,
            heat: portrait.heat,
            warmth: portrait.warmth,
            beats: portrait.beats,
            shocks: portrait.shocks,
            neighbours: portrait.neighbours,
            name: portrait.name,
        }
    }
}

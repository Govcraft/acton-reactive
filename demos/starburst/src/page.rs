//! What the web page calls. Nothing here decides anything about the
//! stars: it starts the sky and carries words between the page and the
//! actors.

use crate::dice::Dice;
use crate::engine::{tend, Dawn, Order, Portrait, Report, Sighting, Watch};
use crate::space::{horizon, scatter, Care, GRAIN};
use crate::stellar::{Laws, MASSIVE};
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use wasm_bindgen::prelude::*;

/// How many times as wide as it is high a sky may be, or as high as it
/// is wide.
const WIDEST: f64 = 5.0;

/// A running sky.
#[wasm_bindgen]
pub struct Field {
    wide: f64,
    watch: Watch,
    sightings: UnboundedReceiver<Sighting>,
    orders: UnboundedSender<Order>,
    reports: UnboundedReceiver<Report>,
    troubles: UnboundedReceiver<String>,
}

/// The laws four dials stand for, in the order shock, cooling, giants and
/// wind. A dial that is missing stays where it usually is.
fn laws(dials: &[u32]) -> Laws {
    let dial = |index: usize, usual: u32| dials.get(index).copied().unwrap_or(usual);
    Laws::from_dials(dial(0, 30), dial(1, 4000), dial(2, 0), dial(3, 4))
}

#[wasm_bindgen]
impl Field {
    /// Starts a sky of `stars` stars, `wide` times as wide as it is
    /// high. `care` says how every cluster will restart its stars: 0 one
    /// for one, 1 one for all, 2 rest for one. The same `seed` scatters
    /// the stars the same way.
    #[wasm_bindgen(constructor)]
    pub fn open(stars: u32, wide: f64, care: u32, seed: u32, dials: &[u32]) -> Self {
        let wide = wide.clamp(1.0 / WIDEST, WIDEST);
        let dawn = Dawn {
            wide,
            stars: scatter(stars, wide, &mut Dice::new(u64::from(seed))),
            care: match care {
                0 => Care::OneForOne,
                1 => Care::OneForAll,
                _ => Care::RestForOne,
            },
            seed,
        };
        let (watch, sightings) = Watch::new();
        let (orders, desk) = unbounded_channel();
        let (reporter, reports) = unbounded_channel();
        let (complaints, troubles) = unbounded_channel();
        let tending = tend(dawn, laws(dials), watch.clone(), desk, reporter);
        drop(acton_web::spawn(async move {
            if let Err(trouble) = tending.await {
                complaints.send(trouble.to_string()).ok();
            }
        }));
        Self {
            wide,
            watch,
            sightings,
            orders,
            reports,
            troubles,
        }
    }

    /// Everything seen since the last call, four words per sighting. The
    /// kind is in the top four bits of the first.
    pub fn sightings(&mut self) -> Vec<u32> {
        let mut seen = Vec::with_capacity(4 * self.sightings.len());
        while let Ok(sighting) = self.sightings.try_recv() {
            seen.extend(sighting.packed(self.wide));
        }
        seen
    }

    /// Messages the actors have handled so far, wrapping at 2^32.
    pub fn handled(&self) -> u32 {
        self.watch.handled()
    }

    /// Two lengths and a mass the page draws by: the length close to
    /// which stars touch, how wide a sky may be for its height at most,
    /// and the mass from which a star ends in a supernova.
    pub fn measures() -> Vec<f64> {
        vec![GRAIN, WIDEST, MASSIVE]
    }

    /// How close to a singularity of this mass nothing gets away.
    pub fn horizon(mass: f64) -> f64 {
        horizon(mass)
    }

    /// Pours heat into these stars: `percent` of what a star can take.
    pub fn heat(&self, stars: Vec<u32>, percent: u32) {
        self.order(Order::Heat(stars, f64::from(percent.min(400)) / 100.0));
    }

    /// Broadcasts new laws: the shock in percent, the cooling time in
    /// milliseconds, the giants in percent and the wind in tenths of a
    /// percent.
    pub fn decree(&self, dials: &[u32]) {
        self.order(Order::Decree(laws(dials)));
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
                newest = Some(Likeness::from(portrait));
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
    /// The cluster that supervises it, unless the sky does.
    #[wasm_bindgen(readonly)]
    pub cluster: Option<u32>,
    /// How many stars had this number before it.
    #[wasm_bindgen(readonly)]
    pub life: u32,
    /// What it is: 0 a star, 1 a white dwarf, 2 a neutron star, 3 a
    /// singularity.
    #[wasm_bindgen(readonly)]
    pub kind: u32,
    /// Its mass.
    #[wasm_bindgen(readonly)]
    pub mass: f64,
    /// The mass it has radiated away as a singularity, which still
    /// pulls.
    #[wasm_bindgen(readonly)]
    pub ghost: f64,
    /// How fast it moves, in sky heights a second.
    #[wasm_bindgen(readonly)]
    pub speed: f64,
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
    /// How many of the bodies closest to it it pulls on by itself.
    #[wasm_bindgen(readonly)]
    pub neighbours: u32,
    /// Its full actor name.
    #[wasm_bindgen(readonly)]
    pub name: String,
}

impl From<Portrait> for Likeness {
    fn from(portrait: Portrait) -> Self {
        Self {
            star: portrait.star,
            cluster: portrait.bound.map(|(cluster, _)| cluster),
            life: portrait.life,
            kind: portrait.kind.code(),
            mass: portrait.matter.mass(),
            ghost: portrait.ghost,
            speed: portrait.speed,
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

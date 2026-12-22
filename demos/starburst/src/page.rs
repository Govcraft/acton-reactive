//! What the web page calls. Nothing here decides anything about the
//! stars: it starts the sky and carries words between the page and the
//! actors.

use crate::dice::Dice;
use crate::engine::{tend, Dawn, Letter, Order, Portrait, Punctuality, Report, Sighting, Watch};
use crate::patch::{Borders, Patch};
use crate::space::{horizon, scatter, Care, Extent, GRAIN, ROOMY};
use crate::stellar::{Laws, CHANDRASEKHAR, MASSIVE};
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use wasm_bindgen::prelude::*;

/// How many times as wide as it is high a sky may be, or as high as it
/// is wide.
const WIDEST: f64 = 5.0;

/// A running sky.
#[wasm_bindgen]
pub struct Field {
    extent: Extent,
    watch: Watch,
    sightings: UnboundedReceiver<Sighting>,
    orders: UnboundedSender<Order>,
    reports: UnboundedReceiver<Report>,
    troubles: UnboundedReceiver<String>,
    letters: UnboundedReceiver<(u32, Letter)>,
}

#[wasm_bindgen]
impl Field {
    /// Starts a sky of `stars` stars, `shape` times as wide as it is
    /// high and as large as so many stars need, or larger if they are few. `care` says how every
    /// cluster will restart its stars: 0 one for one, 1 one for all, 2 rest
    /// for one. The same `seed` scatters the stars the same way.
    ///
    /// Several of these can share the sky. Then each looks after patch
    /// `nth`, counted by rows, of so many `across` and `down`.
    #[wasm_bindgen(constructor)]
    pub fn open(
        stars: u32,
        shape: f64,
        care: u32,
        seed: u32,
        nth: u32,
        across: u32,
        down: u32,
    ) -> Self {
        let extent = Extent::around(stars, shape.clamp(1.0 / WIDEST, WIDEST));
        let begun = Dawn {
            extent,
            stars: scatter(stars, extent, &mut Dice::new(u64::from(seed))),
            care: match care {
                0 => Care::OneForOne,
                1 => Care::OneForAll,
                _ => Care::RestForOne,
            },
            seed,
            patch: Patch::new(nth, across, down),
        };
        let (watch, sightings) = Watch::new();
        let (orders, desk) = unbounded_channel();
        let (reporter, reports) = unbounded_channel();
        let (complaints, troubles) = unbounded_channel();
        let (post, letters) = unbounded_channel();
        let tending = tend(begun, Laws::default(), watch.clone(), desk, reporter, post);
        drop(acton_web::spawn(async move {
            if let Err(trouble) = tending.await {
                complaints.send(trouble.to_string()).ok();
            }
        }));
        Self {
            extent,
            watch,
            sightings,
            orders,
            reports,
            troubles,
            letters,
        }
    }

    /// How wide the sky of so many stars is and how high, in the unit of
    /// every length.
    pub fn extent(stars: u32, shape: f64) -> Vec<f64> {
        let extent = Extent::around(stars, shape.clamp(1.0 / WIDEST, WIDEST));
        vec![extent.wide, extent.tall]
    }

    /// Everything seen since the last call, seven words per sighting. The
    /// kind is in the top four bits of the first.
    pub fn sightings(&mut self) -> Vec<u32> {
        let mut seen = Vec::with_capacity(7 * self.sightings.len());
        while let Ok(sighting) = self.sightings.try_recv() {
            seen.extend(sighting.packed(self.extent));
        }
        seen
    }

    /// Messages the actors have handled so far, wrapping at 2^32.
    pub fn handled(&self) -> u32 {
        self.watch.handled()
    }

    /// Whether the actors keep up: how often a star has beaten, how many
    /// of those beats came late, both wrapping at 2^32, and the most
    /// milliseconds one was late since the last call.
    pub fn punctuality(&self) -> Vec<u32> {
        let Punctuality {
            beats,
            late,
            latest,
        } = self.watch.punctuality();
        vec![beats, late, latest]
    }

    /// What the page goes by: the length close to which stars touch, how
    /// wide a sky may be for its height at most, the mass from which a star
    /// explodes at its end, the mass of the burned-out core that makes it a
    /// supernova, and how many stars the smallest sky has room for.
    pub fn measures() -> Vec<f64> {
        vec![GRAIN, WIDEST, MASSIVE, CHANDRASEKHAR, f64::from(ROOMY)]
    }

    /// How close to a singularity of this mass nothing gets away.
    pub fn horizon(mass: f64) -> f64 {
        horizon(mass)
    }

    /// Pours heat into these stars: `percent` of what a star can take.
    pub fn heat(&self, stars: Vec<u32>, percent: u32) {
        self.order(Order::Heat(stars, f64::from(percent.min(400)) / 100.0));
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

    /// The next letter for another host of this sky, after the number of
    /// the patch that one looks after. Whoever takes it has to deliver it:
    /// there may be a star in it.
    pub fn letter(&mut self) -> Option<Vec<f64>> {
        let (to, letter) = self.letters.try_recv().ok()?;
        let mut words = letter.written();
        words.insert(0, f64::from(to));
        Some(words)
    }

    /// Hands over a letter from another host, without the number in front.
    pub fn deliver(&self, words: &[f64]) {
        if let Some(letter) = Letter::read(words) {
            self.order(Order::Deliver(letter));
        }
    }

    /// Where the borders between the patches are at first, for
    /// [`Field::divide`].
    pub fn borders(across: u32, down: u32) -> Vec<f64> {
        Patch::new(0, across, down).borders.written()
    }

    /// Where they move to when the hosts have this much work, patch by
    /// patch, of so many `across`.
    pub fn eased(borders: &[f64], work: &[f64], across: usize) -> Option<Vec<f64>> {
        Some(Borders::read(borders)?.eased(work, across).written())
    }

    /// Moves the borders. The stars that are in another patch then go there.
    pub fn divide(&self, borders: &[f64]) {
        if let Some(borders) = Borders::read(borders) {
            self.order(Order::Divide(borders));
        }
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
    /// singularity, 4 a red giant.
    #[wasm_bindgen(readonly)]
    pub kind: u32,
    /// Its mass.
    #[wasm_bindgen(readonly)]
    pub mass: f64,
    /// The mass of its burned-out core.
    #[wasm_bindgen(readonly)]
    pub core: f64,
    /// The mass it has radiated away as a singularity, which still
    /// pulls.
    #[wasm_bindgen(readonly)]
    pub ghost: f64,
    /// How fast it moves, in units a second.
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
    /// How wide it is, in widths of the Sun.
    #[wasm_bindgen(readonly)]
    pub radius: f64,
    /// How much light it gives off, in suns.
    #[wasm_bindgen(readonly)]
    pub luminosity: f64,
    /// How hot its surface is, in kelvin.
    #[wasm_bindgen(readonly)]
    pub temperature: f64,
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
            core: portrait.core,
            ghost: portrait.ghost,
            speed: portrait.speed,
            hydrogen: portrait.matter.hydrogen,
            helium: portrait.matter.helium,
            metals: portrait.matter.metals,
            heat: portrait.heat,
            radius: portrait.light.radius,
            luminosity: portrait.light.luminosity,
            temperature: portrait.light.temperature,
            beats: portrait.beats,
            shocks: portrait.shocks,
            neighbours: portrait.neighbours,
            name: portrait.name,
        }
    }
}

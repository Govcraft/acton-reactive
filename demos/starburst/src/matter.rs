//! What stars are made of. Matter only ever moves: every function here
//! hands back exactly as much as it took.

use core::ops::{Add, AddAssign};

/// An amount of matter, by element. A star whose matter adds up to `1.0`
/// rests at the heat that ends it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Matter {
    /// What stars burn.
    pub hydrogen: f64,
    /// What burning leaves behind.
    pub helium: f64,
    /// Everything heavier, forged when a star explodes.
    pub metals: f64,
}

impl Add for Matter {
    type Output = Self;

    /// Two amounts of matter together.
    fn add(self, other: Self) -> Self {
        Self {
            hydrogen: self.hydrogen + other.hydrogen,
            helium: self.helium + other.helium,
            metals: self.metals + other.metals,
        }
    }
}

impl AddAssign for Matter {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Matter {
    /// Matter as the young universe made it: no heavy elements yet.
    pub fn pristine(mass: f64) -> Self {
        let mass = mass.max(0.0);
        Self {
            hydrogen: mass * 0.75,
            helium: mass * 0.25,
            metals: 0.0,
        }
    }

    /// The total amount.
    pub fn mass(&self) -> f64 {
        self.hydrogen + self.helium + self.metals
    }

    /// The share that is heavier than helium, from 0 to 1.
    pub fn metal_share(&self) -> f64 {
        let mass = self.mass();
        if mass > 0.0 {
            self.metals / mass
        } else {
            0.0
        }
    }

    fn scaled(&self, share: f64) -> Self {
        Self {
            hydrogen: self.hydrogen * share,
            helium: self.helium * share,
            metals: self.metals * share,
        }
    }

    /// Removes up to `mass` of this matter, every element in proportion,
    /// and returns what was removed.
    #[must_use]
    pub fn take(&mut self, mass: f64) -> Self {
        let whole = self.mass();
        if whole <= 0.0 || mass <= 0.0 {
            return Self::default();
        }
        if mass >= whole {
            return core::mem::take(self);
        }
        let taken = self.scaled(mass / whole);
        self.hydrogen -= taken.hydrogen;
        self.helium -= taken.helium;
        self.metals -= taken.metals;
        taken
    }

    /// Burns up to `mass` of the hydrogen into helium and says how much
    /// burned. Less than was asked for means the hydrogen is gone.
    pub fn burn(&mut self, mass: f64) -> f64 {
        let burnt = mass.clamp(0.0, self.hydrogen.max(0.0));
        self.hydrogen -= burnt;
        self.helium += burnt;
        burnt
    }

    /// Turns this share of all of it into heavier elements, as a supernova
    /// does: the helium of the core first, and hydrogen only after that.
    pub fn forge(&mut self, share: f64) {
        let wanted = share.clamp(0.0, 1.0) * self.mass();
        let helium = wanted.min(self.helium);
        let hydrogen = (wanted - helium).min(self.hydrogen);
        self.hydrogen -= hydrogen;
        self.helium -= helium;
        self.metals += hydrogen + helium;
    }

    /// Takes off the outer layers, which hold all the hydrogen that is
    /// left and a third as much helium, and returns them.
    #[must_use]
    pub fn peel(&mut self) -> Self {
        let hydrogen = core::mem::take(&mut self.hydrogen);
        let helium = (hydrogen / 3.0).min(self.helium);
        self.helium -= helium;
        Self {
            hydrogen,
            helium,
            metals: 0.0,
        }
    }

    /// Blows away all but a core of this mass, the hydrogen first because
    /// it lies furthest out, and returns what is blown away.
    #[must_use]
    pub fn bare(&mut self, core: f64) -> Self {
        let blown = (self.mass() - core).max(0.0);
        let hydrogen = blown.min(self.hydrogen);
        self.hydrogen -= hydrogen;
        let mut gas = self.take(blown - hydrogen);
        gas.hydrogen += hydrogen;
        gas
    }

    /// Divides all of this matter in proportion to `weights`, or evenly
    /// when no weight is positive. The parts add up to the whole.
    pub fn split(self, weights: &[f64]) -> Vec<Self> {
        let pull = |weight: &f64| weight.max(0.0);
        let total: f64 = weights.iter().map(pull).sum();
        let even = 1.0 / f64::from(u32::try_from(weights.len().max(1)).unwrap_or(u32::MAX));
        weights
            .iter()
            .map(|weight| {
                self.scaled(if total > 0.0 {
                    pull(weight) / total
                } else {
                    even
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Matter;

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 1e-12
    }

    fn sample() -> Matter {
        Matter {
            hydrogen: 0.6,
            helium: 0.3,
            metals: 0.1,
        }
    }

    #[test]
    fn pristine_matter_holds_no_heavy_elements() {
        let cloud = Matter::pristine(2.0);
        assert!(close(cloud.mass(), 2.0) && close(cloud.hydrogen, 1.5));
        assert!(close(cloud.metal_share(), 0.0));
        assert_eq!(Matter::pristine(-1.0), Matter::default());
        assert!(close(Matter::default().metal_share(), 0.0));
        assert!(close(sample().metal_share(), 0.1));
    }

    #[test]
    fn taking_matter_moves_it_without_changing_the_total_or_the_mix() {
        let mut star = sample();
        let wind = star.take(0.25);
        assert!(close(wind.mass(), 0.25) && close(star.mass(), 0.75));
        assert!(close(wind.metal_share(), 0.1) && close(star.metal_share(), 0.1));
        // Asking for more than there is takes everything.
        let rest = star.take(9.0);
        assert!(close(rest.mass(), 0.75));
        assert_eq!(star, Matter::default());
        assert_eq!(star.take(1.0), Matter::default());
        assert_eq!(sample().take(-1.0), Matter::default());
    }

    #[test]
    fn burning_and_forging_change_the_mix_and_keep_the_mass() {
        let mut spent = sample();
        assert!(close(spent.burn(0.25), 0.25) && close(spent.hydrogen, 0.35));
        // A star cannot burn more hydrogen than it has.
        assert!(close(spent.burn(5.0), 0.35) && close(spent.hydrogen, 0.0));
        assert!(close(spent.helium, 0.9) && close(spent.mass(), 1.0));
        assert!(close(spent.burn(0.1), 0.0) && close(spent.burn(-1.0), 0.0));

        let mut star = sample();
        assert!(close(star.burn(0.3), 0.3));
        assert!(close(star.hydrogen, 0.3) && close(star.helium, 0.6) && close(star.mass(), 1.0));
        star.forge(0.1);
        // It is the core that is forged, and that is helium.
        assert!(close(star.hydrogen, 0.3) && close(star.helium, 0.5));
        assert!(close(star.metals, 0.2) && close(star.mass(), 1.0));
        star.forge(0.6);
        assert!(close(star.helium, 0.0) && close(star.hydrogen, 0.2));
        star.forge(7.0);
        assert!(close(star.metals, 1.0));
    }

    #[test]
    fn the_outer_layers_hold_the_hydrogen() {
        let mut star = sample();
        let layers = star.peel();
        assert!(close(layers.hydrogen, 0.6) && close(layers.helium, 0.2));
        assert!(close(star.hydrogen, 0.0) && close(star.helium, 0.1));
        assert!(close(star.metals, 0.1) && close(star.mass() + layers.mass(), 1.0));
        assert_eq!(star.peel(), Matter::default());
    }

    #[test]
    fn an_explosion_bares_a_core_without_hydrogen() {
        let mut star = sample();
        let gas = star.bare(0.2);
        assert!(close(gas.hydrogen, 0.6) && close(gas.mass(), 0.8));
        assert!(close(star.hydrogen, 0.0) && close(star.mass(), 0.2));
        // Of the rest it keeps every element in proportion.
        assert!(close(star.helium, 0.15) && close(star.metals, 0.05));
        // A core heavier than all that is not hydrogen holds some of it.
        let mut star = sample();
        assert!(close(star.bare(0.7).hydrogen, 0.3) && close(star.hydrogen, 0.3));
        assert_eq!(star.bare(2.0), Matter::default());
    }

    #[test]
    fn a_split_follows_the_weights_and_adds_up_to_the_whole() {
        let parts = sample().split(&[1.0, 3.0, 0.0, -2.0]);
        let masses: Vec<f64> = parts.iter().map(Matter::mass).collect();
        assert!(close(masses[0], 0.25) && close(masses[1], 0.75));
        assert!(close(masses[2], 0.0) && close(masses[3], 0.0));
        assert!(close(masses.iter().sum::<f64>(), 1.0));
        // Nobody pulls: everybody gets the same.
        let even = sample().split(&[0.0, 0.0, 0.0, 0.0]);
        assert!(even.iter().all(|part| close(part.mass(), 0.25)));
        assert_eq!(sample().split(&[]), []);
    }
}

//! How a star heats, cools and ends. The rules are arithmetic on numbers
//! and durations, so they are tested without a clock or an actor.
//!
//! Heat is counted in shares of the limit: a star at `1.0` goes supernova.
//! So does a massive star that has burned all its hydrogen.

use crate::dice::Dice;
use core::time::Duration;

/// The heat at which a star goes supernova.
pub const LIMIT: f64 = 1.0;

/// The heat above which a star blows a wind.
pub const WINDY: f64 = 0.5;

/// The mass from which a star collapses and goes supernova once its
/// hydrogen is burned. A lighter star just goes dark.
pub const MASSIVE: f64 = 1.0;

/// The mass from which what a supernova leaves is a singularity. Below
/// it, it is a neutron star.
pub const HEAVIEST: f64 = 3.5;

/// The mass from which it leaves a neutron star. A lighter one leaves
/// nothing but gas.
pub const HEAVY: f64 = 1.8;

/// How much matter a singularity radiates away on each beat, in suns. Its
/// pull stays what it was.
pub const HAWKING: f64 = 0.04;

/// The least gas a cluster's cloud needs to form a new star of it.
pub const NURSERY: f64 = 1.2;

/// The hydrogen a star of mass one burns into helium on each beat.
pub const THIRST: f64 = 0.011;

/// The heat no star reaches by burning alone, however heavy it is.
const HOTTEST: f64 = 0.9;

/// The share of a dying star's light elements its supernova forges into
/// heavier ones.
pub const FORGED: f64 = 0.12;

/// The share of a dying star's matter that its supernova throws at the
/// neighbours. The rest falls back into the cluster's cloud.
pub const EJECTED: f64 = 0.25;

/// How much cooler than its heat a star of nothing but heavy elements
/// looks.
const DIMMED: f64 = 0.5;

/// The least gas between the stars that gathers into a new star.
pub const SEED: f64 = 0.25;

/// The share of a cluster's cloud that falls onto its stars each time.
pub const RAIN: f64 = 0.005;

/// The laws every star obeys. One broadcast changes them for all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Laws {
    /// The heat a supernova throws at each neighbour.
    pub shock: f64,
    /// The time in which a star left alone loses about two thirds of
    /// its heat.
    pub cooling: Duration,
    /// The share of newborn stars that gather enough matter to collapse
    /// once their hydrogen is burned.
    pub giants: f64,
    /// The share of its mass the hottest star sheds as wind on each beat.
    pub wind: f64,
    /// The share of its own heat a star adds to each neighbour's resting
    /// heat by shining on it.
    pub glow: f64,
    /// The time between two beats of a star. On each beat it burns and
    /// shines.
    pub beat: Duration,
    /// The time between a star reaching the limit and its supernova.
    pub fuse: Duration,
    /// The time between two falls of gas from a cluster's cloud onto its
    /// stars, and between two looks at whether the gas between the stars
    /// has gathered into a new one.
    pub rain: Duration,
}

impl Default for Laws {
    fn default() -> Self {
        Self::from_dials(30, 4000, 0, 4)
    }
}

impl Laws {
    /// Builds laws from whole numbers, as a page's sliders supply them:
    /// milliseconds for the cooling time, tenths of a percent for the
    /// wind and percent for the rest. Values outside the workable range
    /// are pulled back into it.
    pub fn from_dials(shock: u32, cooling_ms: u32, giants: u32, wind: u32) -> Self {
        Self {
            shock: f64::from(shock.clamp(5, 100)) / 100.0,
            cooling: Duration::from_millis(u64::from(cooling_ms.clamp(500, 20_000))),
            giants: f64::from(giants.min(30)) / 100.0,
            wind: f64::from(wind.min(100)) / 1000.0,
            glow: 0.03,
            beat: Duration::from_millis(900),
            fuse: Duration::from_millis(170),
            rain: Duration::from_secs(2),
        }
    }

    /// What is left of `heat` after cooling for `elapsed`.
    pub fn cooled(&self, heat: f64, elapsed: Duration) -> f64 {
        faded(heat, elapsed, self.cooling)
    }

    /// The mass a newborn star tries to gather from its cluster's cloud.
    /// `quirk` in `0.0..1.0` is the star's rank among its peers: the top
    /// share of them are the giants, massive enough to end in a
    /// supernova.
    pub fn appetite(&self, quirk: f64) -> f64 {
        let quirk = quirk.clamp(0.0, 1.0);
        let dwarfs = 1.0 - self.giants;
        if self.giants > 0.0 && quirk >= dwarfs {
            let rank = (quirk - dwarfs) / self.giants.max(f64::EPSILON);
            0.6f64.mul_add(rank.min(1.0), 1.05)
        } else {
            0.7f64.mul_add((quirk / dwarfs).powf(1.8), 0.1)
        }
    }

    /// The share of its heat a star loses between two beats.
    fn lost_per_beat(&self) -> f64 {
        1.0 - faded(1.0, self.beat, self.cooling)
    }

    /// The heat a star of this mass gives itself on each beat that it
    /// has hydrogen to burn. It is exactly what a star at its resting
    /// heat loses between beats, so a star left alone settles there.
    pub fn burn(&self, mass: f64) -> f64 {
        rest(mass) * self.lost_per_beat()
    }

    /// The mass a star this heavy and this hot sheds as wind on one beat.
    /// Only a hot star blows a wind, and the hotter the stronger.
    pub fn shed(&self, mass: f64, heat: f64) -> f64 {
        let gale = ((heat - WINDY) / (LIMIT - WINDY)).clamp(0.0, 1.0);
        self.wind * mass.max(0.0) * gale
    }

    /// The heat a star this hot throws at each neighbour on each beat.
    pub fn radiance(&self, heat: f64) -> f64 {
        self.glow * heat * self.lost_per_beat()
    }

    /// The heat a supernova of this mass throws at each neighbour. A
    /// heavier star hits harder.
    pub fn blast(&self, mass: f64) -> f64 {
        self.shock * mass.clamp(0.25, 1.6).sqrt()
    }

    /// The time between two beats of one star. `pace` in `-1.0..1.0` is
    /// lifelong, so neighbours do not beat in step.
    pub fn beat_of(&self, pace: f64) -> Duration {
        self.beat
            .mul_f64(0.2f64.mul_add(pace.clamp(-1.0, 1.0), 1.0))
    }

    /// How long this star teeters at the limit before it explodes.
    pub fn fuse_of(&self, dice: &mut Dice) -> Duration {
        dice.around(self.fuse, 0.4)
    }
}

/// The heat a star of this mass settles at while it burns: the heavier
/// the hotter, but never at the limit on its own.
pub fn rest(mass: f64) -> f64 {
    -HOTTEST * (-mass.max(0.0)).exp_m1()
}

/// The hydrogen a star of this mass burns on each beat. A heavy star
/// burns far more than in proportion, so it is the first to run out.
pub fn thirst(mass: f64) -> f64 {
    THIRST * mass.clamp(0.0, 4.0).powf(3.5)
}

/// What a body in the sky is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A star that burns hydrogen.
    #[default]
    Star,
    /// A white dwarf: what a light star is once it has burned out. It
    /// only cools, unless it gathers enough to explode after all.
    Dwarf,
    /// A neutron star: what the supernova of a massive star leaves.
    Neutron,
    /// A singularity: what the supernova of the most massive leaves.
    Hole,
}

impl Kind {
    /// The number an onlooker is told.
    pub const fn code(self) -> u32 {
        match self {
            Self::Star => 0,
            Self::Dwarf => 1,
            Self::Neutron => 2,
            Self::Hole => 3,
        }
    }
}

/// What becomes of a star of this mass that runs out of hydrogen.
///
/// It `burnt` this much of it on a beat, and `wanted` is what it needs to
/// hold itself up. `None` while it has enough. A light star settles as a
/// white dwarf. A massive one collapses, which [`remnant`] tells the end
/// of.
pub fn ending(mass: f64, wanted: f64, burnt: f64) -> Option<Kind> {
    if burnt >= wanted {
        None
    } else if mass < MASSIVE {
        Some(Kind::Dwarf)
    } else {
        Some(remnant(Kind::Star, mass).map_or(Kind::Star, |(kind, _)| kind))
    }
}

/// What the supernova of a body of this kind and mass leaves behind, and
/// the share of its mass that stays in it. A light star and a white
/// dwarf leave nothing.
pub fn remnant(kind: Kind, mass: f64) -> Option<(Kind, f64)> {
    match kind {
        Kind::Star if mass >= HEAVIEST => Some((Kind::Hole, 0.6)),
        Kind::Star if mass >= HEAVY => Some((Kind::Neutron, 0.45)),
        _ => None,
    }
}

/// The share of a body that gets away as gas when another takes it in.
///
/// A singularity tears it apart first, and half of what is left of it is
/// flung out again. Two singularities have nothing to tear, and stars
/// simply become one.
pub fn spilt(into: Kind, taken: Kind) -> f64 {
    if into == Kind::Hole && taken != Kind::Hole {
        0.5
    } else {
        0.0
    }
}

/// Whether a body that does not burn has gathered so much that it
/// changes: a white dwarf explodes, a neutron star collapses further.
pub fn overgrown(kind: Kind, mass: f64) -> bool {
    match kind {
        Kind::Dwarf => mass >= MASSIVE,
        Kind::Neutron => mass >= HEAVIEST,
        Kind::Star | Kind::Hole => false,
    }
}

/// What is left of `amount` after `elapsed`, when it loses about two
/// thirds of itself in every `span`.
pub fn faded(amount: f64, elapsed: Duration, span: Duration) -> f64 {
    let spans = elapsed.as_secs_f64() / span.as_secs_f64().max(1e-6);
    amount * (-spans).exp()
}

/// The surface temperature that gives a star its colour. Heavy elements
/// let a star shed heat more easily, so of two stars equally hot inside
/// the one richer in them looks cooler.
pub fn temperature(heat: f64, metal_share: f64) -> f64 {
    heat * DIMMED.mul_add(-metal_share.clamp(0.0, 1.0), 1.0)
}

/// How much of the gas that falls on a cluster's stars a star of this
/// mass catches. The heavier the star, the more it sweeps up, and more
/// than in proportion.
pub fn sweep(mass: f64) -> f64 {
    let mass = mass.max(0.0);
    mass * mass
}

/// Whether a star this hot goes supernova.
pub fn overloaded(heat: f64) -> bool {
    heat >= LIMIT
}

/// The whole number nearest to `value` that fits in `bits` bits, for an
/// onlooker that counts in steps.
pub fn steps(value: f64, bits: u32) -> u32 {
    let scaled = value + 0.5;
    // Finds the largest step that is not above the value, one bit at a
    // time, because a float does not convert to an integer losslessly.
    (0..bits.min(32)).rev().fold(0, |step, bit| {
        let higher = step | 1 << bit;
        if scaled >= f64::from(higher) {
            higher
        } else {
            step
        }
    })
}

/// A share from 0 to 1 as one of 256 steps: 0 is none, 255 all of it.
pub fn level(share: f64) -> u32 {
    steps(share * 255.0, 8)
}

#[cfg(test)]
mod tests {
    use super::{
        ending, faded, level, overgrown, overloaded, remnant, rest, spilt, steps, temperature,
        thirst, Dice, Duration, Kind, Laws, HEAVIEST, HEAVY, LIMIT, MASSIVE, THIRST,
    };

    const fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 1e-9
    }

    #[test]
    fn only_what_a_singularity_tears_apart_spills_gas() {
        for taken in [Kind::Star, Kind::Dwarf, Kind::Neutron] {
            assert!((spilt(Kind::Hole, taken) - 0.5).abs() < 1e-12, "{taken:?}");
            assert!(spilt(Kind::Star, taken).abs() < 1e-12, "{taken:?}");
        }
        assert!(spilt(Kind::Hole, Kind::Hole).abs() < 1e-12);
    }

    #[test]
    fn dials_outside_the_workable_range_are_pulled_back() {
        let wild = Laws::from_dials(0, u32::MAX, 999, 999);
        assert!(close(wild.shock, 0.05) && close(wild.giants, 0.3) && close(wild.wind, 0.1));
        assert_eq!(wild.cooling, ms(20_000));
        let tame = Laws::from_dials(40, 3000, 5, 25);
        assert!(close(tame.shock, 0.4) && close(tame.giants, 0.05) && close(tame.wind, 0.025));
        assert_eq!(tame.cooling, ms(3000));
        assert_eq!(Laws::from_dials(200, 0, 0, 0).cooling, ms(500));
        assert!(close(Laws::from_dials(200, 0, 0, 0).shock, 1.0));
    }

    #[test]
    fn a_star_out_of_hydrogen_ends_by_its_mass() {
        // A light one settles as a white dwarf.
        assert_eq!(ending(0.99, 0.01, 0.0), Some(Kind::Dwarf));
        assert_eq!(ending(0.2, 0.001, 0.0005), Some(Kind::Dwarf));
        // A massive one explodes. What is left of a heavy one is a neutron
        // star, and of the heaviest a singularity.
        assert_eq!(ending(MASSIVE, 0.01, 0.009), Some(Kind::Star));
        assert_eq!(ending(HEAVY, 0.01, 0.0), Some(Kind::Neutron));
        assert_eq!(ending(HEAVIEST - 0.01, 0.01, 0.0), Some(Kind::Neutron));
        assert_eq!(ending(HEAVIEST, 0.01, 0.0), Some(Kind::Hole));
        // None of it while there is enough.
        assert_eq!(ending(2.0, 0.01, 0.01), None);
        assert_eq!(ending(0.4, 0.001, 0.001), None);
        assert_eq!(ending(2.0, 0.0, 0.0), None);
    }

    #[test]
    fn a_supernova_leaves_a_core_only_of_a_massive_star() {
        assert_eq!(remnant(Kind::Star, HEAVY - 0.01), None);
        assert_eq!(remnant(Kind::Star, HEAVY), Some((Kind::Neutron, 0.45)));
        assert_eq!(remnant(Kind::Star, HEAVIEST), Some((Kind::Hole, 0.6)));
        // A white dwarf that explodes is gone, however heavy.
        assert_eq!(remnant(Kind::Dwarf, 1.2), None);
        assert_eq!(remnant(Kind::Neutron, 9.0), None);
        // What does not burn changes once it has gathered too much.
        assert!(overgrown(Kind::Dwarf, MASSIVE) && !overgrown(Kind::Dwarf, 0.99));
        assert!(overgrown(Kind::Neutron, HEAVIEST) && !overgrown(Kind::Neutron, 1.5));
        assert!(!overgrown(Kind::Star, 9.0) && !overgrown(Kind::Hole, 9.0));
        assert_eq!(
            [Kind::Star, Kind::Dwarf, Kind::Neutron, Kind::Hole].map(Kind::code),
            [0, 1, 2, 3]
        );
    }

    #[test]
    fn heat_fades_by_the_same_share_in_every_span() {
        let laws = Laws::from_dials(40, 2000, 5, 2);
        assert!(close(laws.cooled(0.8, ms(0)), 0.8));
        assert!(close(
            laws.cooled(0.8, ms(2000)),
            0.8 / core::f64::consts::E
        ));
        let twice = laws.cooled(laws.cooled(0.8, ms(700)), ms(700));
        assert!(close(twice, laws.cooled(0.8, ms(1400))));
        assert!(close(faded(3.0, ms(500), ms(0)), 0.0));
    }

    #[test]
    fn only_the_top_share_of_newborns_want_a_giants_mass() {
        let laws = Laws::from_dials(40, 4000, 10, 2);
        assert!(close(laws.appetite(0.0), 0.1));
        assert!(laws.appetite(0.899) < 0.8 && laws.appetite(0.899) > 0.75);
        assert!(close(laws.appetite(0.9), 1.05));
        assert!(close(laws.appetite(1.0), 1.65));
        // Appetite never falls as rank rises.
        let wants: Vec<f64> = (0..=100)
            .map(|rank| laws.appetite(f64::from(rank) / 100.0))
            .collect();
        assert!(wants.windows(2).all(|pair| pair[0] <= pair[1]));
        // With no giants at all, no newborn is massive.
        let calm = Laws::from_dials(40, 4000, 0, 2);
        assert!((0..=100).all(|rank| calm.appetite(f64::from(rank) / 100.0) < 0.81));
    }

    #[test]
    fn a_star_that_burns_alone_settles_below_the_limit_however_heavy() {
        let laws = Laws::from_dials(40, 4000, 5, 2);
        let mut last = 0.0;
        for mass in [0.2, 0.7, 1.3, 4.0] {
            let mut heat = 0.0;
            for _ in 0..400 {
                heat = laws.cooled(heat, laws.beat) + laws.burn(mass);
                assert!(!overloaded(heat));
            }
            assert!(
                (heat - rest(mass)).abs() < 1e-6,
                "mass {mass} settled at {heat}"
            );
            // The heavier, the hotter.
            assert!(heat > last && heat < LIMIT);
            last = heat;
        }
        assert!(close(rest(0.0), 0.0) && close(rest(-3.0), 0.0));
        assert!(rest(0.3) < 0.25 && rest(1.3) > 0.6);
    }

    #[test]
    fn a_heavy_star_burns_through_its_hydrogen_first() {
        assert!(close(thirst(1.0), THIRST) && close(thirst(0.0), 0.0) && close(thirst(-1.0), 0.0));
        // The beats a newborn of three quarters hydrogen lasts.
        let beats = |mass: f64| 0.75 * mass / thirst(mass);
        assert!((25.0..45.0).contains(&beats(1.3)), "{}", beats(1.3));
        assert!((60.0..80.0).contains(&beats(1.0)));
        assert!(beats(0.35) > 800.0);
    }

    #[test]
    fn shining_adds_its_share_to_a_neighbours_resting_heat() {
        let laws = Laws {
            glow: 0.05,
            ..Laws::default()
        };
        // A neighbour resting at 0.8 shines on a star of mass 0.4.
        let mut heat = 0.0;
        for _ in 0..400 {
            heat = laws.cooled(heat, laws.beat) + laws.burn(0.4) + laws.radiance(0.8);
        }
        assert!(
            (heat - 0.05f64.mul_add(0.8, rest(0.4))).abs() < 1e-6,
            "{heat}"
        );
        let dark = Laws { glow: 0.0, ..laws };
        assert!(close(dark.radiance(0.8), 0.0));
    }

    #[test]
    fn beats_and_fuses_differ_between_stars_within_bounds() {
        let laws = Laws::default();
        assert_eq!(laws.beat_of(-1.0), laws.beat.mul_f64(0.8));
        assert_eq!(laws.beat_of(0.0), laws.beat);
        assert_eq!(laws.beat_of(9.0), laws.beat.mul_f64(1.2));
        let mut dice = Dice::new(4);
        for _ in 0..500 {
            let fuse = laws.fuse_of(&mut dice);
            assert!((laws.fuse.mul_f64(0.6)..=laws.fuse.mul_f64(1.4)).contains(&fuse));
        }
    }

    #[test]
    fn only_a_hot_star_blows_a_wind_and_a_metal_rich_one_looks_cooler() {
        let laws = Laws::from_dials(40, 4000, 5, 20);
        assert!(close(laws.shed(0.8, 0.5), 0.0) && close(laws.shed(0.8, 0.2), 0.0));
        assert!(close(laws.shed(0.8, 0.75), 0.02 * 0.8 * 0.5));
        assert!(close(laws.shed(0.8, 1.0), 0.02 * 0.8));
        assert!(close(laws.shed(0.8, 3.0), 0.02 * 0.8));
        assert!(close(laws.shed(-1.0, 1.0), 0.0));
        assert!(close(temperature(0.8, 0.0), 0.8));
        assert!(close(temperature(0.8, 0.5), 0.6));
        assert!(close(temperature(0.8, 4.0), 0.4));
    }

    #[test]
    fn heat_is_reported_in_256_steps_and_the_limit_is_the_last() {
        assert_eq!(level(0.0), 0);
        assert_eq!(level(0.4), 102);
        assert_eq!(level(0.5), 128);
        assert_eq!(level(0.999), 255);
        assert_eq!(level(1.0), 255);
        assert_eq!(level(7.5), 255);
        assert_eq!(level(-3.0), 0);
        assert_eq!(level(f64::NAN), 0);
        assert!(!overloaded(0.999_999) && overloaded(1.0));
    }

    #[test]
    fn steps_round_to_the_nearest_and_stop_at_what_the_bits_hold() {
        assert_eq!(steps(0.49, 16), 0);
        assert_eq!(steps(0.5, 16), 1);
        assert_eq!(steps(1234.4, 16), 1234);
        assert_eq!(steps(70_000.0, 16), 65_535);
        assert_eq!(steps(3e12, 32), u32::MAX);
        assert_eq!(steps(-1.0, 8), 0);
        assert_eq!(steps(5.0, 0), 0);
    }

    #[test]
    fn a_heavier_star_hits_harder_within_bounds() {
        let laws = Laws::from_dials(40, 4000, 5, 20);
        assert!(close(laws.blast(1.0), 0.4));
        assert!(close(laws.blast(0.25), 0.2));
        assert!(close(laws.blast(0.0), 0.2));
        assert!(close(laws.blast(9.0), 0.4 * 1.6f64.sqrt()));
    }
}

//! How a star heats, cools and ends. The rules are arithmetic on numbers
//! and durations, so they are tested without a clock or an actor.
//!
//! Heat is counted in shares of the limit: a star at `1.0` goes supernova.
//! So does a massive star that has burned all its hydrogen.

use crate::dice::Dice;
use core::time::Duration;

/// The heat at which a star explodes.
pub const LIMIT: f64 = 1.0;

/// The heat above which a star blows a wind.
pub const WINDY: f64 = 0.5;

/// For how many beats a star whose hydrogen is gone swells up as a red
/// giant before it ends.
pub const SWELLING: f64 = 6.0;

/// How many times as wide as before a red giant is at its end.
const GIRTH: f64 = 40.0;

/// The share of its hydrogen that a star can burn: what is in its core. The
/// rest lies in the layers around that, where it is never hot enough.
const CORE: f64 = 0.4;

/// A red giant whose fuel comes to this share of its mass again burns on as
/// an ordinary star. In a newborn it is three times that.
const REVIVED: f64 = 0.1;

/// The mass from which a star that has burned its fuel explodes. A lighter
/// one lets its outer layers drift off. Either leaves a white dwarf, unless
/// its core weighs [`CHANDRASEKHAR`].
pub const MASSIVE: f64 = 1.5;

/// The share of the hydrogen a star has burned that ends up in its dead
/// core. The rest is helium around that.
const INERT: f64 = 0.6;

/// The most a burned-out core or a white dwarf can weigh. From here on it
/// cannot carry itself: it collapses, and that is a supernova.
pub const CHANDRASEKHAR: f64 = 1.4;

/// The share of hydrogen in a white dwarf from which on that burns in a
/// shell around it, which swells up as a red giant.
const SKIN: f64 = 0.1;

/// The most a neutron star can weigh. From here on it is a singularity.
const HEAVIEST: f64 = 2.2;

/// The share of a star that falls into the singularity it leaves.
const FALLEN: f64 = 0.6;

/// How many times as far as a nova a supernova reaches, and how many times
/// as hard it pushes.
const MIGHT: f64 = 2.5;

/// The mass from which the pull of a body counts by itself, however far
/// off it is among those close by.
pub const HEAVY: f64 = 1.8;

/// How much matter a singularity radiates away on each beat, in suns. Its
/// pull stays what it was.
pub const HAWKING: f64 = 0.04;

/// The least gas a cluster's cloud needs to form a new star of it.
pub const NURSERY: f64 = 1.2;

/// The hydrogen a star of mass one burns into helium on each beat.
pub const THIRST: f64 = 0.0044;

/// The heat no star reaches by burning alone, however heavy it is.
const HOTTEST: f64 = 0.9;

/// The heat that two stars of the same mass get from their collision.
const STIR: f64 = 0.35;

/// The share of a dying star's matter that its supernova throws at the
/// neighbours. The rest falls back into the cluster's cloud.
pub const EJECTED: f64 = 0.25;

/// How hot the surface of the Sun is, in kelvin.
const SUNNY: f64 = 5772.0;

/// How hot the surface of a red giant is at its end, in kelvin.
const RED: f64 = 3300.0;

/// How much cooler than another a star of nothing but heavy elements is.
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
    /// The share of its own heat a star adds to the resting heat of another
    /// one right next to it by shining on it.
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

    /// What has become of `heat` after some time in a body that settles at
    /// `rest` when nothing else happens to it.
    ///
    /// It is the same however many steps that time is cut into, so a star
    /// may live through a long time at once.
    pub fn settled(&self, heat: f64, rest: f64, elapsed: Duration) -> f64 {
        rest + faded(heat - rest, elapsed, self.cooling)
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

    /// The mass a star this heavy and this hot sheds as wind on one beat.
    /// Only a hot star blows a wind, and the hotter the stronger.
    pub fn shed(&self, mass: f64, heat: f64) -> f64 {
        let gale = ((heat - WINDY) / (LIMIT - WINDY)).clamp(0.0, 1.0);
        self.wind * mass.max(0.0) * gale
    }

    /// How much higher the resting heat of a star is right next to one
    /// this hot.
    pub fn radiance(&self, heat: f64) -> f64 {
        self.glow * heat.max(0.0)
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
    /// A red giant: what a star becomes when its hydrogen is gone. It
    /// burns what is left and swells until it ends.
    Giant,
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
            Self::Giant => 4,
        }
    }

    /// The kind of this number.
    pub const fn of(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Star),
            1 => Some(Self::Dwarf),
            2 => Some(Self::Neutron),
            3 => Some(Self::Hole),
            4 => Some(Self::Giant),
            _ => None,
        }
    }

    /// Whether it still burns, and so shines on others.
    pub const fn burns(self) -> bool {
        matches!(self, Self::Star | Self::Giant)
    }

    /// Whether heat from outside gets into it, and enough of it makes it
    /// explode.
    pub const fn heats(self) -> bool {
        matches!(self, Self::Star | Self::Giant | Self::Dwarf)
    }
}

/// How a red giant ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// Its outer layers drift off and bare a white dwarf.
    Shed,
    /// It explodes, and [`remnant`] tells what is left.
    Blast,
}

/// What becomes of a red giant of this mass and with this core, which has
/// gone this share of the way to its end. `None` while it is on its way.
pub fn ending(mass: f64, core: f64, swell: f64) -> Option<Ending> {
    // Steps that make up the whole way may add up to a hair less.
    if swell < 0.999 {
        None
    } else if mass < MASSIVE && !collapses(core) {
        Some(Ending::Shed)
    } else {
        Some(Ending::Blast)
    }
}

/// How much of a body of this kind and mass is burned out, when it has made
/// this much hydrogen into ash. What does not burn is so all through.
pub fn core(kind: Kind, mass: f64, ash: f64) -> f64 {
    if kind.burns() {
        (INERT * ash).min(mass)
    } else {
        mass
    }
}

/// The hydrogen a star has burned whose dead core has this mass.
pub fn burned(core: f64) -> f64 {
    core / INERT
}

/// Whether a white dwarf of this mass has gathered so much hydrogen that it
/// is the core of a red giant from now on.
pub fn buried(mass: f64, hydrogen: f64) -> bool {
    hydrogen >= SKIN * mass
}

/// Whether a core of this mass cannot carry itself. What explodes with one
/// is a supernova, and without one a mere nova.
pub fn collapses(core: f64) -> bool {
    core >= CHANDRASEKHAR
}

/// How far an explosion with this core reaches and how hard it pushes,
/// where a nova is one.
pub fn might(core: f64) -> f64 {
    if collapses(core) {
        MIGHT
    } else {
        1.0
    }
}

/// The hydrogen a star can still burn, when it has this much and has made
/// this much of it into ash since it formed.
pub fn fuel(hydrogen: f64, ash: f64) -> f64 {
    CORE.mul_add(hydrogen + ash, -ash).max(0.0)
}

/// Whether a red giant has taken in so much fuel that it burns on as an
/// ordinary star.
pub fn revived(mass: f64, fuel: f64) -> bool {
    fuel >= REVIVED * mass
}

/// The share of a body of this kind and mass that its explosion makes into
/// heavier elements.
///
/// The heavier a star, the more of it has been hot enough. A white dwarf
/// burns nearly all of itself at once.
pub fn forged(kind: Kind, mass: f64) -> f64 {
    match kind {
        Kind::Dwarf => 0.9,
        _ => 0.06f64.mul_add(mass - MASSIVE, 0.06).clamp(0.06, 0.3),
    }
}

/// How many times as wide as before a red giant is that has gone this
/// share of the way to its end. It swells ever faster.
pub fn girth(swell: f64) -> f64 {
    let swell = swell.clamp(0.0, 1.0);
    (GIRTH - 1.0).mul_add(swell * swell, 1.0)
}

/// What the explosion of a body of this kind, mass and core leaves behind,
/// and the mass that stays in it.
///
/// The nova of a red giant bares its core. A core that collapses becomes a
/// neutron star, or a singularity that takes much of the star with it. A
/// star torn apart by heat before its time and a white dwarf leave nothing.
pub fn remnant(kind: Kind, mass: f64, core: f64) -> Option<(Kind, f64)> {
    match kind {
        Kind::Star | Kind::Giant if core >= HEAVIEST => Some((Kind::Hole, core.max(FALLEN * mass))),
        Kind::Star | Kind::Giant if collapses(core) => Some((Kind::Neutron, core)),
        Kind::Giant => Some((Kind::Dwarf, core)),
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

/// How hard two bodies hit each other when they become one: 1 if they weigh
/// the same, and the less the lighter one of them is.
///
/// What falls into a singularity gives off its light in the disc around
/// that, on its way in.
pub fn impact(one: (Kind, f64), other: (Kind, f64)) -> f64 {
    if one.0 == Kind::Hole || other.0 == Kind::Hole {
        return 0.0;
    }
    let (one, other) = (one.1.max(0.0), other.1.max(0.0));
    4.0 * one * other / (one + other).powi(2).max(1e-12)
}

/// The heat of a star that was hit this hard. The energy of the collision
/// goes into it, and it shines all the more until it has cooled down. That
/// alone never makes it explode.
pub const fn stirred(heat: f64, impact: f64) -> f64 {
    (STIR.mul_add(impact, heat)).min(HOTTEST).max(heat)
}

/// Whether a body that does not burn has gathered so much that it
/// changes: a white dwarf explodes, a neutron star collapses further.
pub fn overgrown(kind: Kind, mass: f64) -> bool {
    match kind {
        Kind::Dwarf => collapses(mass),
        Kind::Neutron => mass >= HEAVIEST,
        Kind::Star | Kind::Giant | Kind::Hole => false,
    }
}

/// What is left of `amount` after `elapsed`, when it loses about two
/// thirds of itself in every `span`.
pub fn faded(amount: f64, elapsed: Duration, span: Duration) -> f64 {
    let spans = elapsed.as_secs_f64() / span.as_secs_f64().max(1e-6);
    amount * (-spans).exp()
}

/// How a body shines. Every star keeps its own and works it out anew
/// whenever its mass or its heat changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Light {
    /// How wide it is, in widths of the Sun.
    pub radius: f64,
    /// How much light it gives off, in suns.
    pub luminosity: f64,
    /// How hot its surface is, in kelvin.
    pub temperature: f64,
}

impl Light {
    /// The light of a body with this much heat in it, `metal_share` of
    /// which is heavy elements and which is `swell` of the way to its end
    /// if it is a red giant.
    pub fn of(kind: Kind, mass: f64, heat: f64, metal_share: f64, swell: f64) -> Self {
        let (mass, heat) = (mass.max(1e-3), heat.max(0.0));
        match kind {
            Kind::Star => Self::burning(mass, heat, metal_share),
            Kind::Giant => {
                let young = Self::burning(mass, heat, metal_share);
                let swell = swell.clamp(0.0, 1.0);
                // It cools first and does most of its swelling after that.
                let cooler = (young.temperature - RED).max(0.0) * swell * (2.0 - swell);
                Self::shining(young.radius * girth(swell), young.temperature - cooler)
            }
            // The heavier a white dwarf, the smaller it is.
            Kind::Dwarf => Self::shining(0.009 / mass.cbrt(), 40_000.0 * heat),
            Kind::Neutron => Self::shining(1.7e-5, 1e6 * heat),
            // What there is of a singularity ends at its horizon.
            Kind::Hole => Self::shining(4.2e-6 * mass, 0.0),
        }
    }

    /// A star that burns hydrogen. Its light grows with the power of 3.5
    /// of its mass and its width with that of 0.8. One with more heat in
    /// it than it makes by itself shines that much brighter.
    fn burning(mass: f64, heat: f64, metal_share: f64) -> Self {
        let excess = heat / rest(mass);
        let luminosity = mass.powf(3.5) * excess;
        let bare = SUNNY * (luminosity / mass.powf(1.6)).powf(0.25);
        // Heavy elements hold the light back, so it leaves from further
        // out, where the star is cooler.
        let temperature = bare * DIMMED.mul_add(-metal_share.clamp(0.0, 1.0), 1.0);
        let radius = if temperature > 0.0 {
            luminosity.sqrt() / (temperature / SUNNY).powi(2)
        } else {
            mass.powf(0.8)
        };
        Self {
            radius,
            luminosity,
            temperature,
        }
    }

    /// A body this wide and this hot. It gives off light by its surface
    /// and by the fourth power of its temperature.
    fn shining(radius: f64, temperature: f64) -> Self {
        Self {
            radius,
            luminosity: radius.powi(2) * (temperature / SUNNY).powi(4),
            temperature,
        }
    }

    /// Its luminosity and its temperature as shares from 0 to 1, for a
    /// page to draw.
    ///
    /// Both go up by factors, not by steps: the first from a hundred
    /// thousandth of the Sun to ten million suns, and the second from
    /// 1,000 to 50,000 kelvin.
    pub fn shares(self) -> (f64, f64) {
        let share = |value: f64, least: f64, most: f64| {
            (value.max(least) / least).log(most / least).min(1.0)
        };
        (
            share(self.luminosity, 1e-5, 1e7),
            share(self.temperature, 1e3, 5e4),
        )
    }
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
    // From here on up a float has no room for a fraction, and its last
    // bits are the whole number that was added to this one.
    const WHOLE: f64 = 4_503_599_627_370_496.0;
    let most = u32::MAX.checked_shr(32 - bits.min(32)).unwrap_or(0);
    let raised = (value.max(0.0) + 0.5).min(f64::from(most));
    let near = raised + WHOLE;
    let step = u32::try_from(near.to_bits() & u64::from(u32::MAX)).unwrap_or(most);
    // That went to the nearest one, which may be the next above.
    step - u32::from(near - WHOLE > raised)
}

/// A share from 0 to 1 as one of 256 steps: 0 is none, 255 all of it.
pub fn level(share: f64) -> u32 {
    steps(share * 255.0, 8)
}

#[cfg(test)]
mod tests {
    use super::{
        burned, collapses, core, ending, faded, forged, fuel, girth, impact, level, might,
        overgrown, overloaded, remnant, rest, revived, spilt, steps, stirred, thirst, Dice,
        Duration, Ending, Kind, Laws, Light, CHANDRASEKHAR, CORE, GIRTH, HEAVIEST, HOTTEST, LIMIT,
        MASSIVE, MIGHT, RED, SUNNY, THIRST,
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
    fn equals_hit_each_other_hardest_and_singularities_show_nothing() {
        let hit = |one: f64, other: f64| impact((Kind::Star, one), (Kind::Star, other));
        assert!(close(hit(0.4, 0.4), 1.0) && close(hit(30.0, 30.0), 1.0));
        assert!(close(hit(0.4, 3.0), hit(3.0, 0.4)));
        assert!(hit(0.1, 3.0) < hit(1.0, 3.0) && hit(1.0, 3.0) < 1.0);
        assert!(close(hit(0.0, 0.0), 0.0));
        for one in [Kind::Star, Kind::Hole] {
            assert!(close(impact((Kind::Hole, 9.0), (one, 9.0)), 0.0));
        }
    }

    #[test]
    fn a_collision_heats_a_star_and_never_makes_it_explode() {
        assert!(close(stirred(0.2, 0.0), 0.2));
        assert!(stirred(0.2, 0.5) < stirred(0.2, 1.0));
        assert!(close(stirred(0.8, 1.0), HOTTEST));
        // One that is about to explode does not get any cooler.
        assert!(close(stirred(0.97, 1.0), 0.97));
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
        assert_eq!(ending(1.49, 0.3, 1.0), Some(Ending::Shed));
        assert_eq!(ending(0.2, 0.1, 1.0), Some(Ending::Shed));
        // A massive one explodes, and so does any whose core collapses.
        assert_eq!(ending(MASSIVE, 0.3, 1.0), Some(Ending::Blast));
        assert_eq!(ending(1.45, CHANDRASEKHAR, 1.0), Some(Ending::Blast));
        // None of it while there is enough.
        assert_eq!(ending(2.0, 0.4, 0.99), None);
        assert_eq!(ending(0.4, 0.1, 0.99), None);
    }

    #[test]
    fn a_star_needs_some_eight_suns_for_a_supernova() {
        // Three quarters of a newborn star are hydrogen, and it burns what
        // is in its core.
        let dead = |mass: f64| core(Kind::Giant, mass, CORE * 0.75 * mass);
        assert!(!collapses(dead(7.5)) && collapses(dead(8.0)));
        assert!(close(might(dead(7.5)), 1.0) && close(might(dead(8.0)), MIGHT));
        // A white dwarf is burned out all through, and no star is so by
        // more than all of it.
        assert!(close(core(Kind::Dwarf, 1.2, 0.0), 1.2));
        assert!(close(core(Kind::Star, 1.0, 5.0), 1.0));
        assert!(close(core(Kind::Giant, 9.0, burned(1.1)), 1.1));
    }

    #[test]
    fn what_is_left_of_a_star_depends_on_its_core() {
        // A nova bares the core, unless heat tore the star apart too soon.
        assert_eq!(remnant(Kind::Giant, 3.0, 0.6), Some((Kind::Dwarf, 0.6)));
        assert_eq!(remnant(Kind::Star, 3.0, 0.6), None);
        for kind in [Kind::Star, Kind::Giant] {
            assert_eq!(remnant(kind, 9.0, 1.4), Some((Kind::Neutron, 1.4)));
            assert_eq!(remnant(kind, 20.0, 2.2), Some((Kind::Hole, 12.0)));
        }
        assert_eq!(remnant(Kind::Giant, 3.0, 2.5), Some((Kind::Hole, 2.5)));
        // A heavy star forges more of itself than a light one.
        assert!(close(forged(Kind::Giant, MASSIVE), 0.06) && close(forged(Kind::Star, 3.0), 0.15));
        assert!(close(forged(Kind::Giant, 50.0), 0.3) && close(forged(Kind::Star, 0.2), 0.06));
        assert!(forged(Kind::Dwarf, 1.0) > 0.8);
        // A white dwarf that explodes is gone, however heavy.
        assert_eq!(remnant(Kind::Dwarf, 1.5, 1.5), None);
        assert_eq!(remnant(Kind::Neutron, 9.0, 9.0), None);
        // What does not burn changes once it has gathered too much.
        assert!(overgrown(Kind::Dwarf, CHANDRASEKHAR) && !overgrown(Kind::Dwarf, 1.39));
        assert!(overgrown(Kind::Neutron, HEAVIEST) && !overgrown(Kind::Neutron, 1.5));
        assert!(!overgrown(Kind::Star, 9.0) && !overgrown(Kind::Hole, 9.0));
        assert_eq!(
            [
                Kind::Star,
                Kind::Dwarf,
                Kind::Neutron,
                Kind::Hole,
                Kind::Giant
            ]
            .map(Kind::code),
            [0, 1, 2, 3, 4]
        );
    }

    #[test]
    fn heat_settles_the_same_way_in_one_step_as_in_many() {
        let laws = Laws::from_dials(40, 2000, 5, 2);
        assert!(close(laws.settled(0.8, 0.0, ms(0)), 0.8));
        assert!(close(
            laws.settled(0.8, 0.0, ms(2000)),
            0.8 / core::f64::consts::E
        ));
        for rest in [0.0, 0.5, 0.95] {
            let whole = laws.settled(0.8, rest, ms(3600));
            let steps = (0..4).fold(0.8, |heat, _| laws.settled(heat, rest, ms(900)));
            assert!(close(whole, steps), "{whole} {steps}");
        }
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
            let heat = laws.settled(0.0, rest(mass), 400 * laws.beat);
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
        // A little hydrogen that falls on a red giant changes nothing.
        assert!(!revived(2.0, 0.19) && revived(2.0, 0.21));
        // Only the core burns, and what it has burned does not come back.
        assert!(close(fuel(0.75, 0.0), 0.3) && close(fuel(0.6, 0.15), 0.15));
        assert!(close(fuel(0.45, 0.3), 0.0) && close(fuel(0.1, 0.5), 0.0));
        // More hydrogen that falls on it does.
        assert!(close(fuel(0.95, 0.3), 0.2));
        // The beats a newborn of three quarters hydrogen lasts.
        let beats = |mass: f64| fuel(0.75 * mass, 0.0) / thirst(mass);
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
        assert!(close(laws.radiance(0.8), 0.04));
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
    fn the_mass_of_a_star_sets_its_light_and_its_colour() {
        let star = |mass: f64| Light::of(Kind::Star, mass, rest(mass), 0.0, 0.0);
        // One like the Sun is one.
        let sun = star(1.0);
        assert!(close(sun.luminosity, 1.0) && close(sun.radius, 1.0));
        assert!(close(sun.temperature, SUNNY));
        // A light one is a dim red one, a heavy one a bright blue one.
        let (red, blue) = (star(0.2), star(10.0));
        assert!((2500.0..3000.0).contains(&red.temperature) && red.luminosity < 0.01);
        assert!((17_000.0..18_000.0).contains(&blue.temperature));
        assert!((3100.0..3200.0).contains(&blue.luminosity));
        assert!((6.0..7.0).contains(&blue.radius));
        // Heat from outside makes it brighter and hotter, and heavy
        // elements make it cooler and wider but no less bright.
        let hot = Light::of(Kind::Star, 1.0, 1.5 * rest(1.0), 0.0, 0.0);
        assert!(close(hot.luminosity, 1.5) && hot.temperature > sun.temperature);
        let rich = Light::of(Kind::Star, 1.0, rest(1.0), 0.5, 0.0);
        assert!(close(rich.luminosity, 1.0) && close(rich.temperature, 0.75 * SUNNY));
        assert!(rich.radius > sun.radius);
    }

    #[test]
    fn what_a_star_turns_into_shines_by_its_size_and_its_heat() {
        // A red giant is cool, and yet far brighter than the star it was,
        // because it is so wide.
        let giant = |swell: f64| Light::of(Kind::Giant, 2.0, rest(2.0), 0.0, swell);
        assert_eq!(giant(0.0).temperature, giant(-1.0).temperature);
        let (young, old) = (giant(0.0), giant(1.0));
        assert!(close(old.temperature, RED) && close(old.radius, GIRTH * young.radius));
        assert!(old.luminosity > 30.0 * young.luminosity);
        for step in 0..10 {
            let (now, then) = (
                giant(f64::from(step) / 10.0),
                giant(f64::from(step + 1) / 10.0),
            );
            assert!(then.luminosity > now.luminosity && then.temperature < now.temperature);
        }
        // A white dwarf is hot, tiny and dim, and fades as it cools.
        let dwarf = |heat: f64| Light::of(Kind::Dwarf, 0.6, heat, 0.0, 0.0);
        assert!(close(dwarf(0.5).temperature, 20_000.0) && dwarf(0.5).luminosity < 0.05);
        assert!(dwarf(0.1).luminosity < 0.01 * dwarf(0.5).luminosity);
        // Nothing gets out of a singularity.
        let hole = Light::of(Kind::Hole, 9.0, 0.7, 0.0, 0.0);
        assert!(close(hole.luminosity, 0.0) && close(hole.temperature, 0.0));
    }

    #[test]
    fn light_is_told_to_a_page_by_factors() {
        let told = |luminosity: f64, temperature: f64| {
            Light {
                luminosity,
                temperature,
                radius: 1.0,
            }
            .shares()
        };
        assert_eq!(told(0.0, 0.0), (0.0, 0.0));
        assert_eq!(told(1e9, 1e6), (1.0, 1.0));
        let (bright, hot) = told(10.0, 1e3 * 50f64.sqrt());
        assert!(close(bright, 0.5) && close(hot, 0.5));
    }

    #[test]
    fn only_a_hot_star_blows_a_wind() {
        let laws = Laws::from_dials(40, 4000, 5, 20);
        assert!(close(laws.shed(0.8, 0.5), 0.0) && close(laws.shed(0.8, 0.2), 0.0));
        assert!(close(laws.shed(0.8, 0.75), 0.02 * 0.8 * 0.5));
        assert!(close(laws.shed(0.8, 1.0), 0.02 * 0.8));
        assert!(close(laws.shed(0.8, 3.0), 0.02 * 0.8));
        assert!(close(laws.shed(-1.0, 1.0), 0.0));
        assert!(close(girth(0.0), 1.0) && close(girth(1.0), GIRTH) && close(girth(7.0), GIRTH));
        assert!(girth(0.5) - girth(0.0) < girth(1.0) - girth(0.5));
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

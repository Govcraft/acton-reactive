//! The water: the Navier-Stokes equations for a flat sea, on a grid.
//!
//! One step has three parts, after Jos Stam's method. The flow carries itself
//! along. Then, as a sum of waves, it loses what would squeeze the water
//! together, which is what pressure does, and friction wears it down. The
//! wind pushes it on, so the sea never comes to rest.
//!
//! Lengths are in heights of the sea.

use crate::dice::Dice;
use crate::flow::{real, whole};
use core::f32::consts::TAU;
use core::fmt;
use core::time::Duration;
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

/// How the sea is set up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Climate {
    /// How syrupy the water is, in square heights a second.
    pub viscosity: f32,
    /// How much of its speed the sea bed takes from it each second.
    pub bed: f32,
    /// How hard the wind pushes, in heights a second each second.
    pub wind: f32,
    /// How many gusts fit into the height of the sea, at least and at most.
    pub gusts: (f32, f32),
    /// How long a gust lasts, in seconds.
    pub shifts: f32,
}

impl Default for Climate {
    fn default() -> Self {
        Self {
            viscosity: 5.0e-6,
            bed: 0.2,
            wind: 0.128,
            gusts: (2.5, 5.5),
            shifts: 2.5,
        }
    }
}

/// A push somebody gives the water.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stir {
    /// Where, in parts of the sea.
    pub at: [f32; 2],
    /// How much speed it adds there, in heights a second.
    pub push: [f32; 2],
    /// How far it reaches, in heights.
    pub reach: f32,
}

/// One wave of the wind.
#[derive(Clone, Copy, Debug)]
struct Gust {
    // Its places in the spectrum: its own and that of its mirror wave.
    here: usize,
    there: usize,
    // The way it blows, across the way it goes.
    way: Complex32,
    strength: Complex32,
}

/// The water of a sea.
///
/// Speeds are kept as complex numbers: across is the real part, and down the
/// imaginary one.
pub struct Water {
    across: usize,
    down: usize,
    ratio: f32,
    climate: Climate,
    speeds: Vec<Complex32>,
    spare: Vec<Complex32>,
    scratch: Vec<Complex32>,
    // For rows and for columns, there and back.
    rows: [Arc<dyn Fft<f32>>; 2],
    columns: [Arc<dyn Fft<f32>>; 2],
    gusts: Vec<Gust>,
    dice: Dice,
}

impl fmt::Debug for Water {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Water")
            .field("across", &self.across)
            .field("down", &self.down)
            .field("climate", &self.climate)
            .finish_non_exhaustive()
    }
}

impl Water {
    /// Still water on so many points across and down, `ratio` times as wide
    /// as it is high. The numbers of points are raised to powers of two.
    pub fn new(across: usize, down: usize, ratio: f32, climate: Climate, seed: u64) -> Self {
        let (across, down) = (across.next_power_of_two(), down.next_power_of_two());
        let mut planner = FftPlanner::new();
        let rows = [
            planner.plan_fft_forward(across),
            planner.plan_fft_inverse(across),
        ];
        let columns = [
            planner.plan_fft_forward(down),
            planner.plan_fft_inverse(down),
        ];
        let scratch = rows
            .iter()
            .chain(&columns)
            .map(|plan| plan.get_inplace_scratch_len());
        let mut water = Self {
            across,
            down,
            ratio,
            climate,
            speeds: vec![Complex32::ZERO; across * down],
            spare: vec![Complex32::ZERO; across * down],
            scratch: vec![Complex32::ZERO; scratch.max().unwrap_or(0)],
            rows,
            columns,
            gusts: Vec::new(),
            dice: Dice::new(seed),
        };
        water.gusts = water.breeze();
        water
    }

    /// How many points it has across and down.
    pub const fn points(&self) -> (usize, usize) {
        (self.across, self.down)
    }

    /// The speeds at all points, row by row, in parts of the sea a second.
    pub fn speeds(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.speeds
            .iter()
            .map(|speed| [speed.re / self.ratio, speed.im])
    }

    /// The mean of the speed squared, in heights a second.
    pub fn liveliness(&self) -> f32 {
        let sum: f32 = self.speeds.iter().map(Complex32::norm_sqr).sum();
        sum / self.cells()
    }

    fn cells(&self) -> f32 {
        real(self.across) * real(self.down)
    }

    /// Pushes the water in one place.
    pub fn stir(&mut self, stir: &Stir) {
        let push = Complex32::new(stir.push[0], stir.push[1]);
        let reach = stir.reach.max(1.0 / real(self.down));
        // The shortest way there, round the edge if need be.
        let off = |cell: usize, cells: usize, at: f32| {
            let part = real(cell) / real(cells) - at;
            part - part.round()
        };
        let wide: Vec<f32> = (0..self.across)
            .map(|column| off(column, self.across, stir.at[0]) * self.ratio / reach)
            .map(|away| (-away * away).exp())
            .collect();
        for (row, speeds) in self.speeds.chunks_exact_mut(self.across).enumerate() {
            let away = off(row, self.down, stir.at[1]) / reach;
            let high = (-away * away).exp();
            if high > 1e-4 {
                for (speed, wide) in speeds.iter_mut().zip(&wide) {
                    *speed += push * (high * wide);
                }
            }
        }
    }

    /// Lets time pass.
    pub fn flow(&mut self, time: Duration) {
        let time = time.as_secs_f32();
        self.carry(time);
        self.spectrum();
        self.calm(time);
        self.blow(time);
        self.surface();
    }

    /// The flow carries itself along: each point takes over the speed of the
    /// water that gets there.
    fn carry(&mut self, time: f32) {
        // From heights a second to points a step.
        let (wide, high) = (
            time * real(self.across) / self.ratio,
            time * real(self.down),
        );
        let mut carried = core::mem::take(&mut self.spare);
        for (row, line) in carried.chunks_exact_mut(self.across).enumerate() {
            let here = row * self.across;
            let speeds = self.speeds.iter().skip(here);
            for ((column, new), speed) in line.iter_mut().enumerate().zip(speeds) {
                let (x, y) = (real(column), real(row));
                let half = self.between(
                    (speed.re * wide).mul_add(-0.5, x),
                    (speed.im * high).mul_add(-0.5, y),
                );
                *new = self.smooth(half.re.mul_add(-wide, x), half.im.mul_add(-high, y));
            }
        }
        self.spare = core::mem::replace(&mut self.speeds, carried);
    }

    /// The speed at a point that may be past the edge.
    #[inline]
    fn point(&self, column: usize, row: usize) -> Complex32 {
        let nth = (row & (self.down - 1)) * self.across + (column & (self.across - 1));
        self.speeds.get(nth).copied().unwrap_or_default()
    }

    /// Which point a place comes after, counted from outside the edge so
    /// that it is never negative, and how far it is past it.
    #[inline]
    fn split(place: f32, cells: usize) -> (usize, f32) {
        // Nothing gets further than this in one step.
        let place = place.clamp(-real(cells), 2.0 * real(cells)) + real(cells);
        let before = place.floor();
        (whole(before), place - before)
    }

    /// The speed at a place, from the four points around it.
    fn between(&self, x: f32, y: f32) -> Complex32 {
        let ((column, along), (row, below)) =
            (Self::split(x, self.across), Self::split(y, self.down));
        let mix = |row: usize| {
            self.point(column, row) * (1.0 - along) + self.point(column + 1, row) * along
        };
        mix(row) * (1.0 - below) + mix(row + 1) * below
    }

    /// The speed at a place, from the sixteen points around it, so that
    /// small eddies stay sharp when they are carried along.
    fn smooth(&self, x: f32, y: f32) -> Complex32 {
        let ((column, along), (row, below)) =
            (Self::split(x, self.across), Self::split(y, self.down));
        // One point back is one lap less one point on.
        let (left, top) = (column + self.across - 1, row + self.down - 1);
        let (wide, high) = (shares(along), shares(below));
        let mut sum = Complex32::ZERO;
        for (line, share) in high.into_iter().enumerate() {
            let mut across = Complex32::ZERO;
            for (nth, share) in wide.into_iter().enumerate() {
                across += self.point(left + nth, top + line) * share;
            }
            sum += across * share;
        }
        sum
    }

    /// Turns the speeds into waves. Columns become rows by the way, and stay
    /// so until [`Self::surface`].
    fn spectrum(&mut self) {
        self.rows[0].process_with_scratch(&mut self.speeds, &mut self.scratch);
        turn(&self.speeds, &mut self.spare, self.across);
        self.columns[0].process_with_scratch(&mut self.spare, &mut self.scratch);
        core::mem::swap(&mut self.speeds, &mut self.spare);
    }

    /// Turns the waves back into speeds.
    fn surface(&mut self) {
        self.columns[1].process_with_scratch(&mut self.speeds, &mut self.scratch);
        turn(&self.speeds, &mut self.spare, self.down);
        self.rows[1].process_with_scratch(&mut self.spare, &mut self.scratch);
        let share = 1.0 / self.cells();
        for (speed, wave) in self.speeds.iter_mut().zip(&self.spare) {
            *speed = wave * share;
        }
    }

    /// Takes from every wave what squeezes the water, and what friction does.
    fn calm(&mut self, time: f32) {
        let ratio = self.ratio;
        let Climate { viscosity, bed, .. } = self.climate;
        // What is left of a wave is the product of these for its two ways.
        let worn = |wave: f32| (-viscosity * wave * wave * time).exp();
        let rows: Vec<f32> = (0..self.down)
            .map(|row| worn(tide(row, self.down)))
            .collect();
        let slowed = (-bed * time).exp();
        for (column, waves) in self.spare.chunks_exact_mut(self.down).enumerate() {
            let mirror = ((self.across - column) & (self.across - 1)) * self.down;
            let across = tide(column, self.across) / ratio;
            let left = worn(across) * slowed;
            for ((row, new), worn) in waves.iter_mut().enumerate().zip(&rows) {
                let wave = Complex32::new(across, tide(row, self.down));
                let square = wave.norm_sqr();
                let nth = column * self.down + row;
                let other = mirror + ((self.down - row) & (self.down - 1));
                let (Some(own), Some(other)) = (self.speeds.get(nth), self.speeds.get(other))
                else {
                    continue;
                };
                let worn = left * worn;
                // The shortest waves have no mirror of their own.
                *new = if column * 2 == self.across || row * 2 == self.down {
                    Complex32::ZERO
                } else if square > 0.0 {
                    (own - wave * wave * other.conj() / square) * (0.5 * worn)
                } else {
                    own * worn
                };
            }
        }
        core::mem::swap(&mut self.speeds, &mut self.spare);
    }

    /// The waves the wind blows in.
    fn breeze(&self) -> Vec<Gust> {
        let (least, most) = self.climate.gusts;
        let mut gusts = Vec::new();
        for column in 0..self.across / 2 {
            for row in (0..self.down).filter(|row| row * 2 != self.down) {
                let across = tide(column, self.across) / self.ratio;
                let wave = Complex32::new(across, tide(row, self.down));
                // Of a wave and its mirror, one is enough.
                let first = column > 0 || row * 2 < self.down;
                if first && (least * TAU..most * TAU).contains(&wave.norm()) {
                    let back = (self.across - column) & (self.across - 1);
                    gusts.push(Gust {
                        here: column * self.down + row,
                        there: back * self.down + ((self.down - row) & (self.down - 1)),
                        way: Complex32::I * wave / wave.norm(),
                        strength: Complex32::ZERO,
                    });
                }
            }
        }
        gusts
    }

    /// Lets the wind change a little, and push the water.
    fn blow(&mut self, time: f32) {
        let kept = (-time / self.climate.shifts).exp();
        let new = kept.mul_add(-kept, 1.0).max(0.0).sqrt();
        // All of them together are as strong as the wind.
        let each = self.climate.wind / real(self.gusts.len().max(1)).sqrt();
        let scale = time * self.cells() / core::f32::consts::SQRT_2;
        for gust in &mut self.gusts {
            let fresh = Complex32::new(self.dice.bell(), self.dice.bell());
            gust.strength = gust.strength * kept + fresh * (each * new);
            let push = gust.strength * scale;
            for (nth, push) in [(gust.here, push), (gust.there, push.conj())] {
                if let Some(wave) = self.speeds.get_mut(nth) {
                    *wave += gust.way * push;
                }
            }
        }
    }
}

/// How fast a wave goes up and down for each height, by its place in the
/// spectrum. The second half goes the other way.
fn tide(nth: usize, cells: usize) -> f32 {
    if nth * 2 <= cells {
        TAU * real(nth)
    } else {
        -TAU * real(cells - nth)
    }
}

/// How much each of four points in a row counts for a place `part` of the
/// way from the second to the third.
fn shares(part: f32) -> [f32; 4] {
    // Catmull and Rom.
    let rest = 1.0 - part;
    let outer = |near: f32, far: f32| -0.5 * near * far * far;
    let inner = |far: f32| (1.5_f32.mul_add(far, -2.5) * far).mul_add(far, 1.0);
    [
        outer(part, rest),
        inner(part),
        inner(rest),
        outer(rest, part),
    ]
}

/// Writes rows of `across` as columns. Goes in blocks, which stay in the
/// cache.
fn turn(from: &[Complex32], to: &mut [Complex32], across: usize) {
    const BLOCK: usize = 16;
    let down = from.len() / across;
    for (nth, columns) in to.chunks_mut(down * BLOCK).enumerate() {
        for top in (0..down).step_by(BLOCK) {
            for (column, line) in columns.chunks_exact_mut(down).enumerate() {
                let places = line.iter_mut().skip(top).take(BLOCK).enumerate();
                for (row, place) in places {
                    if let Some(value) = from.get((top + row) * across + nth * BLOCK + column) {
                        *place = *value;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Climate, Stir, Water, TAU};
    use crate::flow::real;
    use core::time::Duration;
    use rustfft::num_complex::Complex32;

    const STEP: Duration = Duration::from_millis(50);
    const CALM: Climate = Climate {
        viscosity: 0.002,
        bed: 0.0,
        wind: 0.0,
        gusts: (2.0, 5.0),
        shifts: 1.0,
    };

    /// How much more water flows into each point than out of it.
    fn squeeze(water: &Water) -> f32 {
        let (across, down) = water.points();
        let mut worst = 0.0_f32;
        for row in 0..down {
            for column in 0..across {
                let wide =
                    water.point(column + 1, row).re - water.point(column + across - 1, row).re;
                let high = water.point(column, row + 1).im - water.point(column, row + down - 1).im;
                let (wide, high) = (wide * real(across) / water.ratio, high * real(down));
                worst = worst.max((wide + high).abs() / 2.0);
            }
        }
        worst
    }

    #[test]
    fn eddies_of_taylor_and_green_fade_as_the_equations_say() {
        // One of the few flows whose exact future is known.
        let mut water = Water::new(128, 64, 2.0, CALM, 1);
        for (nth, speed) in water.speeds.iter_mut().enumerate() {
            let (x, y) = (TAU * real(nth % 128) / 64.0, TAU * real(nth / 128) / 64.0);
            *speed = Complex32::new(0.2 * x.sin() * y.cos(), -0.2 * x.cos() * y.sin());
        }
        let before = water.speeds.clone();
        for _ in 0..40 {
            water.flow(STEP);
        }
        let left = (-2.0 * CALM.viscosity * TAU * TAU * 2.0).exp();
        for (now, then) in water.speeds.iter().zip(&before) {
            assert!(
                (now - then * left).norm() < 0.004,
                "{now}, not {}",
                then * left
            );
        }
    }

    #[test]
    fn stirred_water_is_not_squeezed_and_calms_down() {
        let mut water = Water::new(64, 64, 1.5, CALM, 1);
        water.stir(&Stir {
            at: [0.98, 0.5],
            push: [1.0, 0.4],
            reach: 0.1,
        });
        assert!(squeeze(&water) > 1.0, "a push alone squeezes it");
        water.flow(STEP);
        assert!(squeeze(&water) < 0.1, "{}", squeeze(&water));
        // The push went round the edge as well.
        assert!(water.point(2, 32).norm() > 0.1);
        let mut lively = water.liveliness();
        for _ in 0..20 {
            water.flow(STEP);
            assert!(water.liveliness() < lively);
            lively = water.liveliness();
        }
    }

    #[test]
    fn the_wind_keeps_the_sea_moving_at_a_steady_pace() {
        let mut water = Water::new(128, 64, 1.8, Climate::default(), 5);
        let mut seen = Vec::new();
        for step in 0..4000 {
            water.flow(Duration::from_millis(62));
            if step >= 800 && step % 50 == 0 {
                seen.push(water.liveliness().sqrt());
            }
        }
        let (least, most) = seen
            .iter()
            .fold((f32::MAX, 0.0_f32), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(least > 0.03 && most < 0.4, "between {least} and {most}");
    }

    #[test]
    fn the_same_seed_gives_the_same_weather() {
        let after = |seed| {
            let mut water = Water::new(32, 32, 1.0, Climate::default(), seed);
            for _ in 0..5 {
                water.flow(STEP);
            }
            water.speeds
        };
        assert_eq!(after(3), after(3));
        assert_ne!(after(3), after(4));
    }
}

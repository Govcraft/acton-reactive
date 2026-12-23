//! A sea of Acton actors.
//!
//! Every speck in the water is an actor that knows where it is and how fast
//! it drifts, and nothing else. One actor is the water. It follows the
//! Navier-Stokes equations on a grid, and a grid actor tells every speck how
//! the water flows. No speck is ever added or lost, so the same number of
//! actors stays busy for as long as the sea is watched.
//!
//! [`water`], [`flow`] and [`speck`] are the rules, as plain functions.
//! [`engine`] is the actors. The page that draws them is built for a browser
//! only.

pub mod dice;
pub mod engine;
pub mod flow;
pub mod speck;
pub mod water;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod page;

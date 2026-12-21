//! A meadow of fireflies, each one a supervised Acton actor, running in a
//! browser tab.
//!
//! A firefly flashes when its own timer runs out or shortly after a
//! neighbour flashed, and tells its neighbours each time. That one rule
//! makes waves of light cross the meadow. Swatting a firefly stops its
//! actor, and the colony that supervises it starts a new one.
//!
//! The rules live in [`meadow`] and [`rhythm`] as plain functions. The
//! actors in [`engine`] run on any target. Only the last module needs a
//! JavaScript host.

pub mod engine;
pub mod meadow;
pub mod rhythm;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod page;

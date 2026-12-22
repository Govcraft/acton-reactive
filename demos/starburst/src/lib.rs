//! A night sky of supervised Acton actors.
//!
//! Every star is an actor that owns its place and its velocity. Its pull,
//! its light, its wind and the shock of its supernova are messages to the
//! stars around it. The sky supervises the stars, and where enough of them
//! have fallen together, a cluster that supervises them from then on.
//!
//! [`dice`], [`matter`], [`stellar`] and [`space`] are the rules, as plain
//! functions. [`engine`] is the actors. The page that draws them is built
//! for a browser only.

pub mod dice;
pub mod engine;
pub mod flight;
pub mod marks;
pub mod matter;
pub mod patch;
pub mod space;
pub mod stellar;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod page;

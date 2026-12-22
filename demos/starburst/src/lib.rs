//! Three galaxies of supervised Acton actors.
//!
//! Every star is an actor. Its light, its wind and the shock of its
//! supernova are messages to the stars around it. A cluster supervises its
//! stars and a galaxy core supervises its clusters.
//!
//! [`dice`], [`matter`], [`stellar`] and [`space`] are the rules, as plain
//! functions. [`engine`] is the actors. The page that draws them is built
//! for a browser only.

pub mod dice;
pub mod engine;
pub mod matter;
pub mod space;
pub mod stellar;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod page;

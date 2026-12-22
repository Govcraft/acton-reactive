//! A night sky of supervised Acton actors.
//!
//! Every star is an actor that owns its place and its velocity. It lays out
//! the way it will take as its mark in the sky. The sky adds up all marks
//! to the field that every star feels, and tells two stars whose ways cross
//! that they meet. It supervises the stars, and where enough of them have
//! fallen together, a cluster supervises them from then on.
//!
//! Several hosts, such as the workers of a web page, can share one sky. Each
//! looks after a patch of it, and hands over the stars that leave it.
//!
//! [`dice`], [`matter`], [`stellar`], [`space`], [`flight`], [`marks`] and
//! [`patch`] are the rules, as plain functions. [`engine`] is the actors. The page that draws them is built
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

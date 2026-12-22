//! Three living tissues, each under a supervisor of its own.
//!
//! Every cell is an actor and every tissue supervises eight of them. A cell
//! that is hurt stops, and its tissue starts others by its strategy. The
//! three tissues need different ones, because their cells depend on each
//! other in different ways: not at all, all on all, or each on the one
//! before it.
//!
//! [`growth`] is how the cells depend on each other, as plain functions, and
//! [`tissue`] is the actors. The page that draws them is built for a browser
//! only.

pub mod growth;
pub mod tissue;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod page;

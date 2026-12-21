#![no_std]
#![forbid(unsafe_code)]

//! The same sensor, threshold and indicator run on the board and in the host test.

mod actors;
mod link;
mod thermostat;

pub use actors::{Tick, drive};
pub use link::{Backlog, Decision, Incoming, Observation, Packet, Response, Transport};
pub use thermostat::{Check, THERMOSTAT};

pub const CAPACITY: usize = 32;
pub const NORMAL: u8 = 30;
pub const ADJUSTED: u8 = 28;

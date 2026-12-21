#![no_std]
#![forbid(unsafe_code)]

//! The same sensor, threshold and indicator run on the board and in the host test.

mod actors;
mod link;
mod radio_calls;
mod thermostat;

pub use actors::{Execution, Tick, drive, drive_routed};
pub use link::{Backlog, Decision, Incoming, Observation, Packet, Response, Transport};
pub use radio_calls::RadioCalls;
pub use thermostat::{Check, THERMOSTAT};

pub const CAPACITY: usize = 32;
pub const NORMAL: u8 = 30;
pub const ADJUSTED: u8 = 28;

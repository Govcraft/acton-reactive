//! Bounded frames on an application-provided, trusted device link.
//!
//! The gateway resolves public addresses, authorizes operations and provisions
//! routes. The device only sees an opaque alias within a session. Use a fresh,
//! increasing session after each reconnect, including across device resets.
//! Neither framing nor correlation authenticates traffic.

use core::fmt;

mod binding;
#[cfg(feature = "secure-link")]
pub mod datagram;
mod frame;
pub use binding::Binding;
pub use frame::{frame_len, Frame, Kind, HEADER_LEN, MAX_FRAME_LEN, MAX_PAYLOAD_LEN, VERSION};

/// One exported actor registration. All three numbers are nonzero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    session: u32,
    alias: u8,
    generation: u16,
}

impl Route {
    /// Use the registration negotiated by the application.
    pub const fn new(session: u32, alias: u8, generation: u16) -> Result<Self, Error> {
        if session == 0 || alias == 0 || generation == 0 {
            return Err(Error::InvalidId);
        }
        Ok(Self {
            session,
            alias,
            generation,
        })
    }

    /// The connection that owns this alias.
    pub const fn session(self) -> u32 {
        self.session
    }

    /// A compact identifier chosen by the gateway.
    pub const fn alias(self) -> u8 {
        self.alias
    }

    /// The current incarnation of the export within its session.
    pub const fn generation(self) -> u16 {
        self.generation
    }

    /// Re-register an alias. Retire it for this session on exhaustion.
    pub const fn next_generation(self) -> Result<Self, Error> {
        match self.generation.checked_add(1) {
            Some(generation) => Ok(Self { generation, ..self }),
            None => Err(Error::Exhausted),
        }
    }

    /// Assign an alias on the next connection, starting at generation one.
    pub const fn next_session(self, alias: u8) -> Result<Self, Error> {
        match self.session.checked_add(1) {
            Some(session) => Self::new(session, alias, 1),
            None => Err(Error::Exhausted),
        }
    }
}

/// A malformed packet, stale registration or failed local delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The peer speaks another wire version.
    Version,
    /// Unknown packet kind or invalid operation for this kind.
    Kind,
    /// Zero is reserved for all identifiers.
    InvalidId,
    /// The declared or supplied payload exceeds the protocol bound.
    TooLarge,
    /// Truncated or trailing input, or insufficient output storage.
    Length,
    /// The payload is invalid for its kind or application decoder.
    Payload,
    /// The route does not match the active registration.
    Stale,
    /// The actor no longer accepts messages.
    Closed,
    /// A one-way message could not be admitted immediately.
    Full,
    /// The reply slot already has an active caller.
    Busy,
    /// The actor dropped its responder without answering.
    NoReply,
    /// Reuse would repeat an old generation or session.
    Exhausted,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Version => "unsupported device link version",
            Self::Kind => "unexpected frame kind",
            Self::InvalidId => "device link identifiers must be nonzero",
            Self::TooLarge => "device payload too large",
            Self::Length => "incorrect frame length or short output buffer",
            Self::Payload => "invalid frame payload",
            Self::Stale => "inactive device route",
            Self::Closed => "actor mailbox closed",
            Self::Full => "actor mailbox full",
            Self::Busy => "reply slot in use",
            Self::NoReply => "actor dropped its responder",
            Self::Exhausted => "device link counter exhausted",
        })
    }
}

impl core::error::Error for Error {}

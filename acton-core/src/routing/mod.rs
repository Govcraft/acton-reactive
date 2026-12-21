//! Typed, allocation-free requests to a local mailbox or an authorized gateway.
//!
//! A [`Rpc`] gives an operation a stable name and a pair of payload codecs.
//! Routing uses the existing [device frames](crate::link). Authenticate each
//! direction before accepting a frame. A route or sequence is never a credential.
//! Keep one client and one gateway per authenticated device session.

mod client;
mod durable;
mod payload;
mod reference;
pub mod wire;

use core::fmt;

pub use client::{Client, Exchange};
pub use durable::{DurableRef, QueueError, Receipt};
pub use payload::{Payload, Rpc};
pub use reference::ActorRef;

/// Failure of a portable operation or its transport.
///
/// A lost answer says nothing about whether the actor ran. Retry mutations
/// only if they are idempotent or use a durable request with the same identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Error {
    /// The address, wire operation, message or reply was malformed.
    Invalid,
    /// The operation cannot fit the negotiated storage.
    TooLarge,
    /// The actor, mailbox or route cannot currently serve the call.
    Unavailable,
    /// The device has no grant for this operation.
    Denied,
    /// The channel, mailbox, or reply slot is in use.
    Busy,
    /// An application deadline elapsed. The outcome may be unknown.
    Timeout,
    /// The transport stopped. The outcome may be unknown.
    Disconnected,
    /// A late packet or revoked registration is no longer valid.
    Stale,
    /// A message with the same identity has different content.
    Conflict,
    /// A preceding operation or fragment is missing.
    OutOfOrder,
    /// A session, alias, or correlation counter cannot advance.
    Exhausted,
    /// Work may have completed but no answer is available.
    Uncertain,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid actor address, operation or payload",
            Self::TooLarge => "operation exceeds the configured capacity",
            Self::Unavailable => "actor unavailable",
            Self::Denied => "operation outside device grants",
            Self::Busy => "device link or mailbox busy",
            Self::Timeout => "device exchange deadline elapsed",
            Self::Disconnected => "device link disconnected",
            Self::Stale => "stale device route or response",
            Self::Conflict => "operation identity already bound to other content",
            Self::OutOfOrder => "missing operation or fragment",
            Self::Exhausted => "device link counter exhausted",
            Self::Uncertain => "operation may have run but its answer is unavailable",
        })
    }
}

impl core::error::Error for Error {}

impl From<crate::link::Error> for Error {
    fn from(error: crate::link::Error) -> Self {
        use crate::link::Error as Link;
        match error {
            Link::TooLarge => Self::TooLarge,
            Link::Stale => Self::Stale,
            Link::Exhausted => Self::Exhausted,
            Link::Closed => Self::Unavailable,
            Link::NoReply => Self::Uncertain,
            Link::Full | Link::Busy => Self::Busy,
            Link::Version | Link::Kind | Link::InvalidId | Link::Length | Link::Payload => {
                Self::Invalid
            }
        }
    }
}

impl From<crate::AskError> for Error {
    fn from(error: crate::AskError) -> Self {
        match error {
            crate::AskError::Busy => Self::Busy,
            crate::AskError::Closed => Self::Unavailable,
            crate::AskError::NoReply => Self::Uncertain,
            crate::AskError::Exhausted => Self::Exhausted,
        }
    }
}

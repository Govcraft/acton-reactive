use core::{error::Error, fmt};

/// A mailbox cannot currently start another actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// The previous receiver still exists, including during its stop hooks.
    Busy,
    /// All generations have been used. Replace the storage.
    Exhausted,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Busy => "mailbox already has a receiver",
            Self::Exhausted => "mailbox generation exhausted",
        })
    }
}

impl Error for OpenError {}

/// A closed mailbox rejected the enclosed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendError<M>(pub M);

impl<M> fmt::Display for SendError<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("actor mailbox is closed")
    }
}

impl<M: fmt::Debug> Error for SendError<M> {}

/// A nonblocking send failed. The producer retains ownership of the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrySendError<M> {
    /// All slots are occupied. A later send can succeed.
    Full(M),
    /// This actor has stopped accepting messages.
    Closed(M),
}

impl<M> fmt::Display for TrySendError<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Full(_) => "actor mailbox is full",
            Self::Closed(_) => "actor mailbox is closed",
        })
    }
}

impl<M: fmt::Debug> Error for TrySendError<M> {}

/// Failure to admit a request or receive its response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskError {
    /// The mailbox closed before it accepted the request.
    Closed,
    /// The actor dropped the request or its responder without replying.
    NoReply,
    /// Another caller is already using the supplied reply slot.
    Busy,
    /// The reply slot cannot be reused without repeating an old generation.
    Exhausted,
}

impl fmt::Display for AskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "actor mailbox closed before accepting the request",
            Self::NoReply => "actor dropped the responder without replying",
            Self::Busy => "reply slot already has a caller",
            Self::Exhausted => "reply slot generation exhausted",
        })
    }
}

impl Error for AskError {}

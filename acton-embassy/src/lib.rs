#![no_std]
#![forbid(unsafe_code, missing_docs)]
#![doc = include_str!("../README.md")]

use core::task::{Context, Poll};

use acton_executor::Inbox;
use embassy_sync::{blocking_mutex::raw::RawMutex, channel::Receiver};

/// A borrowed Embassy channel receiver for [`acton_executor::run_mailbox`].
///
/// The channel stays open while it exists. Send an explicit stop message
/// to finish the actor. Unread messages remain in the original channel.
pub struct EmbassyInbox<'ch, M: RawMutex, T, const N: usize>(Receiver<'ch, M, T, N>);

impl<'ch, M: RawMutex, T, const N: usize> EmbassyInbox<'ch, M, T, N> {
    /// Wrap an existing receiver without allocating or copying messages.
    pub const fn new(receiver: Receiver<'ch, M, T, N>) -> Self {
        Self(receiver)
    }

    /// Recover the receiver for continued use with Embassy.
    pub const fn into_inner(self) -> Receiver<'ch, M, T, N> {
        self.0
    }
}

impl<'ch, M: RawMutex, T, const N: usize> From<Receiver<'ch, M, T, N>>
    for EmbassyInbox<'ch, M, T, N>
{
    fn from(receiver: Receiver<'ch, M, T, N>) -> Self {
        Self::new(receiver)
    }
}

impl<M: RawMutex, T, const N: usize> Inbox for EmbassyInbox<'_, M, T, N> {
    type Message = T;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.0.poll_receive(cx).map(Some)
    }
}

#![forbid(unsafe_code, missing_docs)]
#![doc = include_str!("../README.md")]

use std::future::Future;
use std::task::{Context, Poll};

use acton_executor::{
    runtime::{ContextGuard, ThreadContext},
    Inbox,
};
use tokio::{runtime::Handle, sync::mpsc::Receiver};

/// A bounded Tokio MPSC receiver for [`acton_executor::run_mailbox`].
///
/// Accepted messages drain in FIFO order before a disconnect. After a full
/// turn budget, the actor yields through [`tokio::task::yield_now`].
pub struct TokioInbox<T>(Receiver<T>);

impl<T> TokioInbox<T> {
    /// Take ownership of an existing receiver without allocating another queue.
    pub const fn new(receiver: Receiver<T>) -> Self {
        Self(receiver)
    }

    /// Recover the receiver, including any unread messages.
    pub fn into_inner(self) -> Receiver<T> {
        self.0
    }
}

impl<T> From<Receiver<T>> for TokioInbox<T> {
    fn from(receiver: Receiver<T>) -> Self {
        Self::new(receiver)
    }
}

impl<T> Inbox for TokioInbox<T> {
    type Message = T;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.0.poll_recv(cx)
    }

    fn yield_now(&mut self) -> impl Future<Output = ()> {
        tokio::task::yield_now()
    }
}

/// Enter an application's Tokio runtime on Acton workers and root poll loops.
///
/// Install this with [`acton_executor::runtime::Builder::thread_context`].
/// Acton schedules its own futures. Tokio drives its enabled I/O and timer
/// services. Keep the Tokio runtime running until shutdown of the Acton
/// runtime completes. A current-thread Tokio runtime needs a separate thread
/// driving its event loop.
#[derive(Clone, Debug)]
pub struct TokioContext(Handle);

impl TokioContext {
    /// Use the supplied Tokio handle on every thread that polls Acton tasks.
    pub const fn new(handle: Handle) -> Self {
        Self(handle)
    }
}

impl ThreadContext for TokioContext {
    fn enter(&self) -> Box<dyn ContextGuard + '_> {
        Box::new(self.0.enter())
    }
}

//! Runtime-independent FIFO mailboxes. Each channel has one consumer.
//!
//! Closing admission keeps already accepted messages available to drain.
//! Discarding the receiver releases them even when a message contains a
//! clone of its own return address.

use async_channel::{Receiver as Queue, Sender as Producer};
use core::future::Future;

/// Delivery errors preserve ownership of an unsent message.
pub mod error {
    pub use async_channel::{SendError, TryRecvError, TrySendError};
}

use error::{SendError, TryRecvError, TrySendError};

/// Opens a bounded mailbox. Capacity must be positive.
pub fn channel<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    let (sender, receiver) = async_channel::bounded(capacity);
    (Sender(sender), Receiver(receiver))
}

/// Opens a channel without producer backpressure.
pub fn unbounded_channel<T>() -> (UnboundedSender<T>, UnboundedReceiver<T>) {
    let (sender, receiver) = async_channel::unbounded();
    (UnboundedSender(sender), Receiver(receiver))
}

/// A cloneable producer for a bounded mailbox.
#[derive(Debug)]
pub struct Sender<T>(Producer<T>);

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Sender<T> {
    /// Waits for room. Dropping this future cancels a pending send.
    pub fn send(&self, value: T) -> impl Future<Output = Result<(), SendError<T>>> + '_ {
        self.0.send(value)
    }

    /// Attempts immediate admission.
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        self.0.try_send(value)
    }

    /// Rejects new messages and wakes blocked senders. A receiver may still
    /// drain messages that were accepted before this call.
    pub fn close(&self) -> bool {
        self.0.close()
    }

    /// Whether admission has stopped.
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }

    /// Completes once new sends are impossible.
    pub fn closed(&self) -> impl Future<Output = ()> + '_ {
        self.0.closed()
    }

    /// The channel's initial capacity.
    pub fn max_capacity(&self) -> usize {
        self.0.capacity().unwrap_or(usize::MAX)
    }

    /// A snapshot of the available message slots.
    pub fn capacity(&self) -> usize {
        self.max_capacity().saturating_sub(self.0.len())
    }

    /// Whether both handles target the same mailbox.
    pub fn same_channel(&self, other: &Self) -> bool {
        self.0.same_channel(&other.0)
    }
}

/// The sole consumer. An empty, closed channel yields `None`.
#[derive(Debug)]
pub struct Receiver<T>(Queue<T>);

impl<T> Receiver<T> {
    /// Waits for one accepted message or a drained, closed channel.
    pub async fn recv(&mut self) -> Option<T> {
        self.0.recv().await.ok()
    }

    /// Retrieves a message without waiting.
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        self.0.try_recv()
    }

    /// Rejects further sends while preserving the backlog.
    pub fn close(&mut self) {
        self.0.close();
    }

    /// Whether further messages are rejected.
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }

    /// The number of queued messages.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether no messages are queued.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.close();
        while self.0.try_recv().is_ok() {}
    }
}

/// A cloneable producer that can queue messages without waiting.
#[derive(Debug)]
pub struct UnboundedSender<T>(Producer<T>);

impl<T> Clone for UnboundedSender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> UnboundedSender<T> {
    /// Enqueues the message or returns it if the receiver is closed.
    pub fn send(&self, value: T) -> Result<(), SendError<T>> {
        self.0
            .try_send(value)
            .map_err(|error| SendError(error.into_inner()))
    }

    /// Whether admission has stopped.
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}

/// The sole consumer of an unbounded channel.
pub type UnboundedReceiver<T> = Receiver<T>;

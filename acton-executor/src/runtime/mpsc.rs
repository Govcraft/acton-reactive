//! Runtime-independent FIFO mailboxes. Each channel has one consumer.
//!
//! Closing admission keeps already accepted messages available to drain.
//! Discarding the receiver releases them even when a message contains a
//! clone of its own return address.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use event_listener::Event;
use parking_lot::{Mutex, MutexGuard};
use std::collections::VecDeque;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

mod admission;
/// Delivery errors preserve ownership of an unsent message.
pub mod error;

use admission::Admission;
use error::{SendError, TryRecvError, TrySendError};

struct State<T> {
    messages: VecDeque<T>,
    reader: Option<Waker>,
    admission: Admission,
    next_writer: u64,
}

struct Mailbox<T> {
    capacity: usize,
    producers: AtomicUsize,
    // No caller receives a guard. Every operation restores the queue's
    // invariants and unlocks before calling foreign wakers or dropping mail.
    // As with the former poison-recovering lock, the mailbox remains usable
    // after a handler unwinds.
    queue: AssertUnwindSafe<Mutex<State<T>>>,
    closed: Event,
}

impl<T> fmt::Debug for Mailbox<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mailbox")
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

impl<T> Mailbox<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.queue.lock()
    }

    #[inline]
    fn push(&self, value: T) -> Result<(), TrySendError<T>> {
        let mut queue = self.lock();
        if queue.admission.is_closed() {
            return Err(TrySendError::Closed(value));
        }
        if queue.messages.len() == self.capacity {
            return Err(TrySendError::Full(value));
        }
        if queue.messages.capacity() == 0 {
            // Many mailboxes only ever hold one message at a time.
            queue.messages.reserve_exact(1);
        }
        queue.messages.push_back(value);
        let reader = queue.reader.take();
        drop(queue);
        if let Some(wake) = reader {
            if self.capacity == 1 {
                super::hint_handoff();
            }
            wake.wake();
        }
        Ok(())
    }

    #[inline]
    fn pop(mut queue: MutexGuard<'_, State<T>>) -> Result<T, TryRecvError> {
        if let Some(message) = queue.messages.pop_front() {
            if matches!(queue.admission, Admission::Open(None) | Admission::Closed) {
                return Ok(message);
            }
            let writer = queue.admission.pop();
            drop(queue);
            if let Some(wake) = writer {
                wake.wake();
            }
            Ok(message)
        } else if queue.admission.is_closed() {
            Err(TryRecvError::Closed)
        } else {
            Err(TryRecvError::Empty)
        }
    }

    fn close(&self) -> bool {
        let mut queue = self.lock();
        if queue.admission.is_closed() {
            return false;
        }
        let reader = queue.reader.take();
        let writers = core::mem::replace(&mut queue.admission, Admission::Closed);
        drop(queue);
        if self.closed.total_listeners() > 0 {
            self.closed.notify(usize::MAX);
        }
        writers.wake_all();
        if let Some(wake) = reader {
            wake.wake();
        }
        true
    }
}

// Writers wait in registration order. A read wakes one writer. It must
// still retry admission because a concurrent try_send may fill that slot.
struct Space<'a, T> {
    mailbox: &'a Mailbox<T>,
    ticket: Option<u64>,
}

impl<T> Future for Space<'_, T> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mailbox = self.mailbox;
        let wake = cx.waker().clone();
        let mut queue = mailbox.lock();
        if queue.admission.is_closed() || queue.messages.len() < mailbox.capacity {
            let old = self
                .ticket
                .take()
                .and_then(|key| queue.admission.remove(key));
            drop(queue);
            drop(old);
            return Poll::Ready(());
        }
        let key = *self.ticket.get_or_insert_with(|| {
            let key = queue.next_writer;
            queue.next_writer = key.checked_add(1).expect("mailbox ticket overflow");
            key
        });
        let old = queue.admission.register(key, wake);
        drop(queue);
        drop(old);
        Poll::Pending
    }
}

impl<T> Drop for Space<'_, T> {
    fn drop(&mut self) {
        let Some(key) = self.ticket else {
            return;
        };
        let mut queue = self.mailbox.lock();
        let old = queue.admission.remove(key);
        // If the reader already selected this writer, cancellation must
        // transfer the unused notification to another blocked producer.
        let next = if old.is_none() && queue.messages.len() < self.mailbox.capacity {
            queue.admission.pop()
        } else {
            None
        };
        drop(queue);
        drop(old);
        if let Some(wake) = next {
            wake.wake();
        }
    }
}

// The receiver keeps the mailbox alive while it drains. Count producers
// separately so that the last one closes admission without a second Arc.
#[derive(Debug)]
struct Producer<T> {
    mailbox: Arc<Mailbox<T>>,
}

impl<T> Clone for Producer<T> {
    fn clone(&self) -> Self {
        let mailbox = self.mailbox.clone();
        mailbox.producers.fetch_add(1, Ordering::Relaxed);
        Self { mailbox }
    }
}

impl<T> Drop for Producer<T> {
    fn drop(&mut self) {
        if self.mailbox.producers.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.mailbox.close();
        }
    }
}

fn pair<T>(capacity: usize) -> (Producer<T>, Receiver<T>) {
    let mailbox = Arc::new(Mailbox {
        capacity,
        producers: AtomicUsize::new(1),
        queue: AssertUnwindSafe(Mutex::new(State {
            messages: VecDeque::new(),
            reader: None,
            admission: Admission::Open(None),
            next_writer: 0,
        })),
        closed: Event::new(),
    });
    (
        Producer {
            mailbox: mailbox.clone(),
        },
        Receiver(mailbox),
    )
}

/// Opens a bounded mailbox. Capacity must be positive.
pub fn channel<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    assert!(capacity > 0, "a mailbox needs at least one slot");
    let (producer, receiver) = pair(capacity);
    (Sender(producer), receiver)
}

/// Opens a channel without producer backpressure.
pub fn unbounded_channel<T>() -> (UnboundedSender<T>, UnboundedReceiver<T>) {
    let (producer, receiver) = pair(usize::MAX);
    (UnboundedSender(producer), receiver)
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
        // Store the value just once across repeated attempts. A writer
        // already queued must keep its ticket even on a spurious poll.
        let mut value = Some(value);
        let mut space = Space {
            mailbox: &self.0.mailbox,
            ticket: None,
        };
        let mut waiting = false;
        core::future::poll_fn(move |cx| loop {
            if waiting {
                core::task::ready!(Pin::new(&mut space).poll(cx));
            }
            let item = value.take().expect("polled a completed send");
            match space.mailbox.push(item) {
                Ok(()) => return Poll::Ready(Ok(())),
                Err(TrySendError::Closed(item)) => return Poll::Ready(Err(SendError(item))),
                Err(TrySendError::Full(item)) => {
                    value = Some(item);
                    waiting = true;
                }
            }
        })
    }

    /// Attempts immediate admission.
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        self.0.mailbox.push(value)
    }

    /// Rejects new messages and wakes blocked senders. A receiver may still
    /// drain messages that were accepted before this call.
    pub fn close(&self) -> bool {
        self.0.mailbox.close()
    }

    /// Whether admission has stopped.
    pub fn is_closed(&self) -> bool {
        self.0.mailbox.lock().admission.is_closed()
    }

    /// Completes once new sends are impossible.
    pub async fn closed(&self) {
        if self.is_closed() {
            return;
        }
        let closed = self.0.mailbox.closed.listen();
        if !self.is_closed() {
            closed.await;
        }
    }

    /// The channel's initial capacity.
    pub fn max_capacity(&self) -> usize {
        self.0.mailbox.capacity
    }

    /// A snapshot of the available message slots.
    pub fn capacity(&self) -> usize {
        self.max_capacity() - self.0.mailbox.lock().messages.len()
    }

    /// Whether both handles target the same mailbox.
    pub fn same_channel(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.mailbox, &other.0.mailbox)
    }
}

/// The sole consumer. An empty, closed channel yields `None`.
#[derive(Debug)]
pub struct Receiver<T>(Arc<Mailbox<T>>);

impl<T> Receiver<T> {
    /// Waits for one accepted message or a drained, closed channel.
    pub fn recv(&mut self) -> impl Future<Output = Option<T>> + '_ {
        Receive {
            mailbox: &self.0,
            registered: false,
        }
    }

    /// Retrieves a message without waiting.
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        Mailbox::pop(self.0.lock())
    }

    /// Rejects further sends while preserving the backlog.
    pub fn close(&mut self) {
        self.0.close();
    }

    /// Whether further messages are rejected.
    pub fn is_closed(&self) -> bool {
        self.0.lock().admission.is_closed()
    }

    /// The number of queued messages.
    pub fn len(&self) -> usize {
        self.0.lock().messages.len()
    }

    /// Whether no messages are queued.
    pub fn is_empty(&self) -> bool {
        self.0.lock().messages.is_empty()
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.close();
        // Drop values outside the lock. They can contain their own sender.
        let backlog = core::mem::take(&mut self.0.lock().messages);
        drop(backlog);
    }
}

// Only one receive can be outstanding. Replace its waker on every pending
// poll and remove it when a select branch abandons this future.
struct Receive<'a, T> {
    mailbox: &'a Mailbox<T>,
    registered: bool,
}

impl<T> Future for Receive<'_, T> {
    type Output = Option<T>;

    #[inline]
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mailbox = self.mailbox;
        let queue = mailbox.lock();
        if !queue.messages.is_empty() || queue.admission.is_closed() {
            self.registered = false;
            return Poll::Ready(Mailbox::pop(queue).ok());
        }
        if self.registered
            && queue
                .reader
                .as_ref()
                .is_some_and(|w| w.will_wake(cx.waker()))
        {
            return Poll::Pending;
        }
        // Cloning a foreign waker can reenter this mailbox. Recheck the
        // queue after cloning so that a concurrent delivery is never lost.
        drop(queue);
        let wake = cx.waker().clone();
        let mut queue = mailbox.lock();
        if queue.messages.is_empty() && !queue.admission.is_closed() {
            self.registered = true;
            let previous = queue.reader.replace(wake);
            drop(queue);
            drop(previous);
            if mailbox.capacity == 1 {
                super::hint_handoff();
            }
            Poll::Pending
        } else {
            self.registered = false;
            Poll::Ready(Mailbox::pop(queue).ok())
        }
    }
}

impl<T> Drop for Receive<'_, T> {
    fn drop(&mut self) {
        if self.registered {
            let previous = self.mailbox.lock().reader.take();
            drop(previous);
        }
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
            .mailbox
            .push(value)
            .map_err(|error| SendError(error.into_inner()))
    }

    /// Whether admission has stopped.
    pub fn is_closed(&self) -> bool {
        self.0.mailbox.lock().admission.is_closed()
    }
}

/// The sole consumer of an unbounded channel.
pub type UnboundedReceiver<T> = Receiver<T>;

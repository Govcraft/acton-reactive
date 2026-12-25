//! Runtime-independent FIFO mailboxes. Each channel has one consumer.
//!
//! Closing admission keeps already accepted messages available to drain.
//! Discarding the receiver releases them even when a message contains a
//! clone of its own return address.
//!
//! The receiver takes a whole backlog under one lock and then reads it
//! privately. Those messages keep their slots until each one is received,
//! so batching changes neither the capacity nor when a blocked sender is
//! woken. While the reader holds more mail, that wake is a patient one.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use event_listener::Event;
use parking_lot::{Mutex, MutexGuard};
use std::collections::VecDeque;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

/// Delivery errors preserve ownership of an unsent message.
pub mod error;

use super::waiters::{Ticket, Waiters};
use error::{SendError, TryRecvError, TrySendError};

struct State<T> {
    messages: VecDeque<T>,
    reader: Option<Waker>,
    admission: Waiters,
    // Size of the backlog last handed to the receiver.
    taken: usize,
}

/// The receiver touches this for every message. Give it a cache line of its
/// own, away from the lock and the fields that producers use.
///
/// A writer sets `blocked` and then reads `received`. The receiver advances
/// `received` and then reads `blocked`. Sequential consistency lets at least
/// one of them see the other, so a freed slot is never missed.
#[derive(Default)]
#[repr(align(64))]
struct Progress {
    // How many of the taken messages were received. The receiver advances
    // this without the lock and resets it under the lock.
    received: AtomicUsize,
    // Whether writers may be registered. It changes only under the lock.
    blocked: AtomicBool,
}

struct Mailbox<T> {
    capacity: usize,
    producers: AtomicUsize,
    progress: Progress,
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

    /// Occupied slots, including messages the receiver took but has not
    /// received yet.
    fn occupied(&self, queue: &State<T>) -> usize {
        queue.messages.len() + queue.taken - self.progress.received.load(Ordering::SeqCst)
    }

    /// Producers only need the receiver's progress once the queue looks full.
    #[inline]
    fn is_full(&self, queue: &State<T>) -> bool {
        queue.messages.len().saturating_add(queue.taken) >= self.capacity
            && self.occupied(queue) >= self.capacity
    }

    /// Selects the next writer after a slot was freed.
    fn next_writer(&self, queue: &mut State<T>) -> Option<Waker> {
        let writer = queue.admission.pop();
        if queue.admission.is_empty() {
            self.progress.blocked.store(false, Ordering::SeqCst);
        }
        writer
    }

    #[inline]
    fn push(&self, value: T) -> Result<(), TrySendError<T>> {
        let mut queue = self.lock();
        if queue.admission.is_closed() {
            return Err(TrySendError::Closed(value));
        }
        if self.is_full(&queue) {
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

    /// Receives from the shared queue once the private backlog is empty.
    #[inline]
    fn pop(
        &self,
        mut queue: MutexGuard<'_, State<T>>,
        backlog: &mut VecDeque<T>,
    ) -> Result<T, TryRecvError> {
        debug_assert!(backlog.is_empty());
        let Some(message) = queue.messages.pop_front() else {
            return Err(if queue.admission.is_closed() {
                TryRecvError::Closed
            } else {
                TryRecvError::Empty
            });
        };
        // A lone message needs no second buffer.
        if queue.messages.is_empty() {
            if queue.taken > 0 {
                queue.taken = 0;
                self.progress.received.store(0, Ordering::SeqCst);
            }
        } else {
            core::mem::swap(&mut queue.messages, backlog);
            queue.taken = backlog.len();
            self.progress.received.store(0, Ordering::SeqCst);
        }
        if !queue.admission.is_empty() {
            let writer = self.next_writer(&mut queue);
            drop(queue);
            if let Some(wake) = writer {
                // A reader with nothing else in hand may be about to wait.
                if backlog.is_empty() {
                    wake.wake();
                } else {
                    super::wake_patiently(wake);
                }
            }
        }
        Ok(message)
    }

    /// Frees the slot of a message received from the private backlog.
    #[inline]
    fn release(&self, more: bool) {
        // Only the receiver writes this counter.
        let received = self.progress.received.load(Ordering::Relaxed) + 1;
        self.progress.received.store(received, Ordering::SeqCst);
        if self.progress.blocked.load(Ordering::SeqCst) {
            let writer = self.next_writer(&mut self.lock());
            match writer {
                Some(wake) if more => super::wake_patiently(wake),
                Some(wake) => wake.wake(),
                None => {}
            }
        }
    }

    fn close(&self) -> bool {
        let mut queue = self.lock();
        if queue.admission.is_closed() {
            return false;
        }
        let reader = queue.reader.take();
        let writers = queue.admission.close();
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
    ticket: Option<Ticket>,
}

impl<T> Future for Space<'_, T> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mailbox = self.mailbox;
        let wake = cx.waker().clone();
        let mut queue = mailbox.lock();
        // Announce the wait before reading the receiver's progress.
        mailbox.progress.blocked.store(true, Ordering::SeqCst);
        if queue.admission.is_closed() || !mailbox.is_full(&queue) {
            let old = self
                .ticket
                .take()
                .and_then(|key| queue.admission.remove(key));
            if queue.admission.is_empty() {
                mailbox.progress.blocked.store(false, Ordering::SeqCst);
            }
            drop(queue);
            drop(old);
            return Poll::Ready(());
        }
        let old = queue.admission.register(&mut self.ticket, wake);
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
        let next = if old.is_none() && !self.mailbox.is_full(&queue) {
            queue.admission.pop()
        } else {
            None
        };
        if queue.admission.is_empty() {
            self.mailbox.progress.blocked.store(false, Ordering::SeqCst);
        }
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
        progress: Progress::default(),
        queue: AssertUnwindSafe(Mutex::new(State {
            messages: VecDeque::new(),
            reader: None,
            admission: Waiters::new(),
            taken: 0,
        })),
        closed: Event::new(),
    });
    (
        Producer {
            mailbox: mailbox.clone(),
        },
        Receiver {
            mailbox,
            backlog: AssertUnwindSafe(Mutex::default()),
        },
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
        let mailbox = &self.0.mailbox;
        mailbox.capacity - mailbox.occupied(&mailbox.lock())
    }

    /// Whether both handles target the same mailbox.
    pub fn same_channel(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.mailbox, &other.0.mailbox)
    }
}

/// The sole consumer. An empty, closed channel yields `None`.
pub struct Receiver<T> {
    mailbox: Arc<Mailbox<T>>,
    // Only reached through `&mut self`, so this is never actually locked. A
    // plain queue would make sharing a receiver require `T: Sync`.
    backlog: AssertUnwindSafe<Mutex<VecDeque<T>>>,
}

impl<T> fmt::Debug for Receiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Receiver").field(&self.mailbox).finish()
    }
}

impl<T> Receiver<T> {
    /// Waits for one accepted message or a drained, closed channel.
    pub fn recv(&mut self) -> impl Future<Output = Option<T>> + '_ {
        Receive {
            receiver: self,
            registered: false,
        }
    }

    /// Retrieves a message without waiting.
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        if let Some(message) = self.next_taken() {
            return Ok(message);
        }
        self.mailbox
            .pop(self.mailbox.lock(), self.backlog.get_mut())
    }

    /// Receives from the backlog taken earlier, without the shared lock.
    #[inline]
    fn next_taken(&mut self) -> Option<T> {
        let backlog = self.backlog.get_mut();
        let message = backlog.pop_front()?;
        self.mailbox.release(!backlog.is_empty());
        Some(message)
    }

    /// Rejects further sends while preserving the backlog.
    pub fn close(&mut self) {
        self.mailbox.close();
    }

    /// Whether further messages are rejected.
    pub fn is_closed(&self) -> bool {
        self.mailbox.lock().admission.is_closed()
    }

    /// The number of queued messages.
    pub fn len(&self) -> usize {
        self.mailbox.occupied(&self.mailbox.lock())
    }

    /// Whether no messages are queued.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.close();
        // Drop values outside the lock. They can contain their own sender.
        // The private backlog is older, so it goes first.
        drop(core::mem::take(self.backlog.get_mut()));
        let backlog = core::mem::take(&mut self.mailbox.lock().messages);
        drop(backlog);
    }
}

// Only one receive can be outstanding. Replace its waker on every pending
// poll and remove it when a select branch abandons this future.
struct Receive<'a, T> {
    receiver: &'a mut Receiver<T>,
    registered: bool,
}

impl<T> Future for Receive<'_, T> {
    type Output = Option<T>;

    #[inline]
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        // A pending receive found the backlog empty, and only it refills it.
        if let Some(message) = this.receiver.next_taken() {
            return Poll::Ready(Some(message));
        }
        let mailbox = &*this.receiver.mailbox;
        let backlog = this.receiver.backlog.get_mut();
        let queue = mailbox.lock();
        if !queue.messages.is_empty() || queue.admission.is_closed() {
            this.registered = false;
            return Poll::Ready(mailbox.pop(queue, backlog).ok());
        }
        if this.registered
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
            this.registered = true;
            let previous = queue.reader.replace(wake);
            drop(queue);
            drop(previous);
            if mailbox.capacity == 1 {
                super::hint_handoff();
            }
            Poll::Pending
        } else {
            this.registered = false;
            Poll::Ready(mailbox.pop(queue, backlog).ok())
        }
    }
}

impl<T> Drop for Receive<'_, T> {
    fn drop(&mut self) {
        if self.registered {
            let previous = self.receiver.mailbox.lock().reader.take();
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

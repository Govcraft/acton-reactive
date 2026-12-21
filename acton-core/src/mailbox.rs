use core::fmt;

use heapless::Deque;
use maitake_sync::{blocking::Mutex, WaitQueue};

use crate::shared::{Generation, Shared};
use crate::{OpenError, SendError, TrySendError, TurnBudget};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Open,
    Closing,
}

struct State<M, const N: usize> {
    messages: Deque<M, N>,
    generation: Generation,
    phase: Phase,
    senders: usize,
}

impl<M, const N: usize> State<M, N> {
    const fn accepts(&self, generation: Generation) -> bool {
        matches!(self.phase, Phase::Open) && self.generation.matches(generation)
    }

    fn take(&mut self, draining: bool) -> Option<Event<M>> {
        if !draining && self.phase == Phase::Closing {
            return Some(Event::Drain);
        }
        let was_full = self.messages.is_full();
        self.messages
            .pop_front()
            .map(|message| Event::Message(message, was_full))
            .or_else(|| draining.then_some(Event::Closed))
    }
}

pub enum Event<M> {
    Message(M, bool),
    Drain,
    Closed,
}

/// Storage for a bounded, single-consumer FIFO. The capacity must be positive.
///
/// A mailbox can live on the stack or in static storage. Call [`Self::open`]
/// to create a new actor instance. Reusing storage invalidates old handles.
pub struct Mailbox<M, const N: usize> {
    state: Mutex<State<M, N>>,
    readable: WaitQueue,
    changed: WaitQueue,
}

impl<M, const N: usize> Mailbox<M, N> {
    /// Creates an empty mailbox without allocating.
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                messages: Deque::new(),
                generation: Generation::INITIAL,
                phase: Phase::Idle,
                senders: 0,
            }),
            readable: WaitQueue::new(),
            changed: WaitQueue::new(),
        }
    }

    /// Claims the only receiver and creates a handle for this instance.
    ///
    /// Messages can be sent before the receiver starts. Filling the mailbox
    /// before starting the receiver will block further asynchronous sends.
    pub fn open(&self) -> Result<(ActorHandle<'_, M, N>, Inbox<'_, M, N>), OpenError> {
        let generation = self.state.with_lock(|state| {
            if state.phase != Phase::Idle {
                return Err(OpenError::Busy);
            }
            let next = state.generation.next().ok_or(OpenError::Exhausted)?;
            state.generation = next;
            state.phase = Phase::Open;
            state.senders = 1;
            Ok(next)
        })?;
        Ok(endpoints(Shared::Borrowed(self), generation))
    }

    // Closing and enqueueing use the same lock. Never wake a task or run
    // a message destructor while holding it.
    fn close(&self, generation: Generation, dropping: bool) -> bool {
        let closed = self.state.with_lock(|state| {
            if !state.accepts(generation) {
                return false;
            }
            if dropping {
                state.senders -= 1;
                if state.senders != 0 {
                    return false;
                }
            }
            state.phase = Phase::Closing;
            true
        });
        if closed {
            self.readable.wake_all();
            self.changed.wake_all();
        }
        closed
    }
}

impl<M, const N: usize> Default for Mailbox<M, N> {
    fn default() -> Self {
        Self::new()
    }
}

fn endpoints<M, const N: usize>(
    mailbox: Shared<'_, Mailbox<M, N>>,
    generation: Generation,
) -> (ActorHandle<'_, M, N>, Inbox<'_, M, N>) {
    let handle = ActorHandle {
        mailbox: mailbox.clone(),
        generation,
    };
    let inbox = Inbox {
        mailbox,
        generation,
        budget: TurnBudget::DEFAULT,
    };
    (handle, inbox)
}

/// Allocates a bounded mailbox once. Cloning a handle shares that allocation.
///
/// For statically reserved memory use [`Mailbox::open`].
#[cfg(feature = "alloc")]
pub fn channel<M: 'static, const N: usize>() -> (ActorHandle<'static, M, N>, Inbox<'static, M, N>) {
    let mailbox = Shared::owned(Mailbox::new());
    mailbox.state.with_lock(|state| {
        state.generation = Generation::FIRST;
        state.phase = Phase::Open;
        state.senders = 1;
    });
    endpoints(mailbox, Generation::FIRST)
}

/// Cloneable producer for one actor instance. Dropping the last handle
/// requests graceful shutdown. Cloning does not require [`Clone`] on messages.
pub struct ActorHandle<'a, M, const N: usize> {
    mailbox: Shared<'a, Mailbox<M, N>>,
    generation: Generation,
}

impl<M, const N: usize> ActorHandle<'_, M, N> {
    /// Sends without blocking. The error carries the original message.
    pub fn try_send(&self, message: M) -> Result<(), TrySendError<M>> {
        let result = self.mailbox.state.with_lock(|state| {
            if !state.accepts(self.generation) {
                return Err(TrySendError::Closed(message));
            }
            state
                .messages
                .push_back(message)
                .map_err(TrySendError::Full)
        });
        if result.is_ok() {
            self.mailbox.readable.wake();
        }
        result
    }

    /// Waits for capacity, returning the message if admission closes first.
    ///
    /// Cancelling while blocked does not enqueue the message. Only a completed
    /// send has transferred ownership to the mailbox.
    pub async fn send(&self, mut message: M) -> Result<(), SendError<M>> {
        loop {
            match self.try_send(message) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Closed(rejected)) => return Err(SendError(rejected)),
                Err(TrySendError::Full(rejected)) => message = rejected,
            }
            // Register before rechecking capacity so a concurrent pop or
            // close cannot be missed, even with more producers than slots.
            let space = self.mailbox.changed.wait_for(|| {
                self.mailbox
                    .state
                    .with_lock(|state| !state.accepts(self.generation) || !state.messages.is_full())
            });
            if space.await.is_err() {
                return Err(SendError(message));
            }
        }
    }

    /// Returns true once this handle can no longer send.
    pub fn is_closed(&self) -> bool {
        self.mailbox
            .state
            .with_lock(|state| !state.accepts(self.generation))
    }

    /// Rejects further sends and requests a drain. Only the first close returns true.
    pub fn close(&self) -> bool {
        self.mailbox.close(self.generation, false)
    }

    /// Closes admission and waits for the inbox to be released, including
    /// asynchronous shutdown hooks. Inside this actor use [`crate::Control::Drain`]
    /// instead. An actor cannot wait for its own task to finish.
    pub async fn stop(&self) {
        self.close();
        let _ = self
            .mailbox
            .changed
            .wait_for(|| {
                self.mailbox.state.with_lock(|state| {
                    state.generation != self.generation || state.phase == Phase::Idle
                })
            })
            .await;
    }
}

impl<M, const N: usize> Clone for ActorHandle<'_, M, N> {
    fn clone(&self) -> Self {
        self.mailbox.state.with_lock(|state| {
            if state.accepts(self.generation) {
                // Fail before overflow even if callers repeatedly forget handles.
                assert!(state.senders < usize::MAX, "too many actor handles");
                state.senders += 1;
            }
        });
        Self {
            mailbox: self.mailbox.clone(),
            generation: self.generation,
        }
    }
}

impl<M, const N: usize> Drop for ActorHandle<'_, M, N> {
    fn drop(&mut self) {
        self.mailbox.close(self.generation, true);
    }
}

impl<M, const N: usize> fmt::Debug for ActorHandle<'_, M, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActorHandle")
            .field("capacity", &N)
            .finish_non_exhaustive()
    }
}

/// Exclusive receiver for one actor task. Dropping it aborts delivery,
/// releases queued requests, and makes the storage available for reuse.
#[must_use = "dropping the inbox closes the actor"]
pub struct Inbox<'a, M, const N: usize> {
    mailbox: Shared<'a, Mailbox<M, N>>,
    generation: Generation,
    pub(super) budget: TurnBudget,
}

impl<M, const N: usize> Inbox<'_, M, N> {
    /// Sets the maximum number of ready turns before yielding to the host.
    pub const fn with_turn_budget(mut self, budget: TurnBudget) -> Self {
        self.budget = budget;
        self
    }

    pub(super) async fn next(&self, draining: bool) -> Event<M> {
        let take = || self.mailbox.state.with_lock(|state| state.take(draining));
        let event = if let Some(event) = take() {
            event
        } else {
            self.mailbox
                .readable
                .wait_for_value(take)
                .await
                .unwrap_or(Event::Closed)
        };
        if matches!(event, Event::Message(_, true)) {
            self.mailbox.changed.wake_all();
        }
        event
    }

    pub(super) fn close(&self) {
        self.mailbox.close(self.generation, false);
    }

    pub(super) fn discard(&self) {
        // A queued responder can wake another actor on drop.
        while let Some(message) = self
            .mailbox
            .state
            .with_lock(|state| state.messages.pop_front())
        {
            drop(message);
        }
    }
}

impl<M, const N: usize> Drop for Inbox<'_, M, N> {
    fn drop(&mut self) {
        self.close();
        self.discard();
        self.mailbox
            .state
            .with_lock(|state| state.phase = Phase::Idle);
        self.mailbox.changed.wake_all();
    }
}

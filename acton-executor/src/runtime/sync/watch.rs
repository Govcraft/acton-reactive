//! Latest-value broadcasts for clocks, actor status and progress.
//!
//! Each receiver tracks its own position. A slow receiver observes the
//! newest value and skips intermediate revisions. A snapshot stays valid
//! across an await without blocking publishers.

use std::{
    error::Error,
    fmt,
    ops::Deref,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, Weak,
    },
};

use event_listener::Event;

/// Starts a channel whose initial value is already seen by its receiver.
pub fn channel<T>(value: T) -> (Sender<T>, Receiver<T>) {
    let sender = Sender::new(value);
    let receiver = sender.subscribe();
    (sender, receiver)
}

/// A read-only snapshot. Replacing the channel value leaves this view intact.
#[derive(Debug)]
pub struct Ref<T>(Arc<T>);

impl<T> Deref for Ref<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

/// A write failed because there were no receivers. The caller keeps the value.
#[derive(Debug, PartialEq, Eq)]
pub struct SendError<T>(pub T);

impl<T> fmt::Display for SendError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the watch channel has no receivers")
    }
}

impl<T: fmt::Debug> Error for SendError<T> {}

/// The last sender has been dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecvError;

impl fmt::Display for RecvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the watch channel has no senders")
    }
}

impl Error for RecvError {}

#[derive(Debug)]
struct State<T> {
    revision: u64,
    value: Arc<T>,
}

#[derive(Debug)]
struct Shared<T> {
    state: Mutex<State<T>>,
    changed: Event,
    senders: AtomicUsize,
    receivers: AtomicUsize,
}

impl<T> Shared<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn replace(&self, value: T) -> Arc<T> {
        let mut state = self.state();
        let previous = std::mem::replace(&mut state.value, Arc::new(value));
        state.revision = state.revision.wrapping_add(1);
        drop(state);
        self.announce();
        previous
    }

    /// Wakes whoever waits for a revision. Call it after releasing the state.
    ///
    /// The event allocates on its first use, so it is left alone when nobody
    /// listens. A receiver registers before it reads the revision under the
    /// lock, so one that this misses has yet to read, and finds the new one.
    fn announce(&self) {
        if self.changed.total_listeners() > 0 {
            self.changed.notify(usize::MAX);
        }
    }
}

/// A publisher that retains the most recent value even without subscribers.
#[derive(Debug)]
pub struct Sender<T> {
    shared: Arc<Shared<T>>,
}

impl<T> Sender<T> {
    /// Creates a publisher without any receivers.
    pub fn new(value: T) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    revision: 0,
                    value: Arc::new(value),
                }),
                changed: Event::new(),
                senders: AtomicUsize::new(1),
                receivers: AtomicUsize::new(0),
            }),
        }
    }

    /// Subscribes to subsequent changes. The current value is already seen.
    pub fn subscribe(&self) -> Receiver<T> {
        let seen = self.shared.state().revision;
        self.shared.receivers.fetch_add(1, Ordering::Relaxed);
        Receiver {
            shared: Arc::clone(&self.shared),
            seen,
        }
    }

    /// Returns the current number of live receivers, including clones.
    pub fn receiver_count(&self) -> usize {
        self.shared.receivers.load(Ordering::Acquire)
    }

    /// Keeps the channel open for existing receivers without retaining its
    /// snapshot once the last receiver and ordinary sender are gone.
    ///
    /// Use this when the publisher has no reason to keep an unobserved value.
    /// Dropping the returned handle still signals closure to waiting receivers.
    #[must_use]
    pub fn into_observed(self) -> ObservedSender<T> {
        // Reserve the new publisher's place before dropping this sender.
        // Receivers must never observe a transient sender count of zero.
        self.shared.senders.fetch_add(1, Ordering::Relaxed);
        ObservedSender(Arc::downgrade(&self.shared))
    }

    /// Captures the latest value without affecting any receiver.
    pub fn borrow(&self) -> Ref<T> {
        Ref(Arc::clone(&self.shared.state().value))
    }

    /// Publishes a new value if a receiver is present.
    ///
    /// On failure the previous value remains current.
    pub fn send(&self, value: T) -> Result<(), SendError<T>> {
        if self.receiver_count() == 0 {
            return Err(SendError(value));
        }
        self.shared.replace(value);
        Ok(())
    }
}

impl<T: Clone> Sender<T> {
    /// Publishes even without subscribers and returns the previous value.
    pub fn send_replace(&self, value: T) -> T {
        Arc::unwrap_or_clone(self.shared.replace(value))
    }

    /// Updates the latest value and wakes receivers, even for an equal value.
    /// The update is serialized with other writers and must not reenter the channel.
    pub fn send_modify(&self, update: impl FnOnce(&mut T)) {
        self.send_if_modified(|value| {
            update(value);
            true
        });
    }

    /// Updates the latest value and wakes receivers only if `update` returns
    /// true. The closure must leave the value unchanged when returning false.
    /// It runs under the channel lock and must not reenter the channel.
    ///
    /// If another task holds a snapshot, the update operates on a private copy.
    pub fn send_if_modified(&self, update: impl FnOnce(&mut T) -> bool) -> bool {
        let mut state = self.shared.state();
        if !update(Arc::make_mut(&mut state.value)) {
            return false;
        }
        state.revision = state.revision.wrapping_add(1);
        drop(state);
        self.shared.announce();
        true
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.shared.senders.fetch_add(1, Ordering::Relaxed);
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        if self.shared.senders.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.shared.changed.notify(usize::MAX);
        }
    }
}

/// A publisher that holds its channel open without owning the last snapshot.
/// Created by [`Sender::into_observed`].
#[derive(Debug)]
pub struct ObservedSender<T>(Weak<Shared<T>>);

impl<T> ObservedSender<T> {
    /// Gets a temporary publisher if the channel still has a receiver.
    /// Receivers can depart at any point after this check.
    pub fn upgrade(&self) -> Option<Sender<T>> {
        let shared = self.0.upgrade()?;
        if shared.receivers.load(Ordering::Acquire) == 0 {
            return None;
        }
        shared.senders.fetch_add(1, Ordering::Relaxed);
        Some(Sender { shared })
    }
}

impl<T> Drop for ObservedSender<T> {
    fn drop(&mut self) {
        if let Some(shared) = self.0.upgrade() {
            // Release the reserved sender count and wake receivers on close.
            drop(Sender { shared });
        }
    }
}

/// A subscriber with an independent last-seen revision. Clones inherit
/// the original's position and advance independently thereafter.
#[derive(Debug)]
pub struct Receiver<T> {
    shared: Arc<Shared<T>>,
    seen: u64,
}

impl<T> Receiver<T> {
    /// Captures the current value without marking it seen.
    pub fn borrow(&self) -> Ref<T> {
        Ref(Arc::clone(&self.shared.state().value))
    }

    /// Captures the current value and marks exactly that revision seen.
    pub fn borrow_and_update(&mut self) -> Ref<T> {
        let state = self.shared.state();
        self.seen = state.revision;
        Ref(Arc::clone(&state.value))
    }

    /// Checks for an unseen revision without consuming it. Reports closure
    /// immediately, even if a final value remains unseen.
    pub fn has_changed(&self) -> Result<bool, RecvError> {
        if self.shared.senders.load(Ordering::Acquire) == 0 {
            return Err(RecvError);
        }
        Ok(self.shared.state().revision != self.seen)
    }
}

impl<T: Send + Sync> Receiver<T> {
    /// Waits for an unseen revision and marks it seen. A final unseen
    /// publication is delivered before closure. Dropping a pending wait
    /// leaves this receiver's position intact.
    pub async fn changed(&mut self) -> Result<(), RecvError> {
        loop {
            let listener = self.shared.changed.listen();
            // Check closure before reading the revision, so the last send
            // cannot race between a stale read and a decision to return Err.
            let closed = self.shared.senders.load(Ordering::Acquire) == 0;
            let revision = self.shared.state().revision;
            if revision != self.seen {
                self.seen = revision;
                return Ok(());
            }
            if closed {
                return Err(RecvError);
            }
            listener.await;
        }
    }

    /// Evaluates the current value first, then observes revisions until
    /// one matches or the channel closes. The predicate runs outside the lock.
    pub async fn wait_for(
        &mut self,
        mut predicate: impl FnMut(&T) -> bool + Send,
    ) -> Result<Ref<T>, RecvError> {
        loop {
            let snapshot = self.borrow_and_update();
            if predicate(&snapshot) {
                return Ok(snapshot);
            }
            drop(snapshot);
            self.changed().await?;
        }
    }
}

impl<T> Clone for Receiver<T> {
    fn clone(&self) -> Self {
        self.shared.receivers.fetch_add(1, Ordering::Relaxed);
        Self {
            shared: Arc::clone(&self.shared),
            seen: self.seen,
        }
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.shared.receivers.fetch_sub(1, Ordering::Release);
    }
}

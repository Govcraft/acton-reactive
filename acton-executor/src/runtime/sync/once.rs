use std::sync::OnceLock;

use event_listener::Event;

/// Shares a single result with every waiter, including late arrivals.
///
/// Dropping a pending [`wait`](Self::wait) removes just that waiter. It
/// cannot consume the value or stop another task from observing it.
#[derive(Debug)]
pub struct SetOnce<T> {
    value: OnceLock<T>,
    published: Event,
}

impl<T> SetOnce<T> {
    /// Creates an empty cell.
    pub const fn new() -> Self {
        Self {
            value: OnceLock::new(),
            published: Event::new(),
        }
    }

    /// Returns the stored value immediately, or `None` while still empty.
    pub fn get(&self) -> Option<&T> {
        self.value.get()
    }

    /// Publishes a result and wakes all registered waiters.
    ///
    /// A concurrent or repeated attempt returns the rejected value.
    pub fn set(&self, value: T) -> Result<(), T> {
        self.value.set(value)?;
        self.published.notify(usize::MAX);
        Ok(())
    }

    /// Waits for the first successful publication and borrows its value.
    pub async fn wait(&self) -> &T
    where
        T: Send + Sync,
    {
        loop {
            if let Some(value) = self.get() {
                return value;
            }
            // Register before the second read so a racing set cannot be missed.
            let listener = self.published.listen();
            if let Some(value) = self.get() {
                return value;
            }
            listener.await;
        }
    }
}

impl<T> Default for SetOnce<T> {
    fn default() -> Self {
        Self::new()
    }
}

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use event_listener::Event;

use super::{task::JoinHandle, Handle};

#[derive(Default, Debug)]
struct State {
    closed: bool,
    count: usize,
}

#[derive(Default, Debug)]
struct Group {
    state: Mutex<State>,
    complete: Event,
}

impl Group {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, update: impl FnOnce(&mut State) -> bool) -> bool {
        let mut state = self.lock();
        let changed = update(&mut state);
        let done = state.closed && state.count == 0;
        drop(state);
        if done {
            self.complete.notify(usize::MAX);
        }
        changed
    }
}

struct Completion(Arc<Group>);

impl Drop for Completion {
    fn drop(&mut self) {
        self.0.change(|state| {
            state.count -= 1;
            true
        });
    }
}

/// A future whose group counts it until it is dropped.
///
/// An `async` block around the future would hold it twice, once as captured
/// and once as awaited, for as long as the task lives.
struct Tracked<F> {
    // Dropped first, so a group is empty only when its futures are gone.
    future: Pin<Box<F>>,
    _completion: Completion,
}

impl<F: Future> Future for Tracked<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.future.as_mut().poll(cx)
    }
}

/// Tracks the lifetime of a group of owned tasks.
///
/// Closing makes the next empty group observable. A wait completes only
/// when the group is both closed and empty. Closing never cancels work.
#[derive(Debug, Default, Clone)]
pub struct TaskTracker(Arc<Group>);

impl TaskTracker {
    /// Creates an open group with no registered tasks.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers work before submitting it to the calling runtime.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawn_on(future, &Handle::current())
    }

    /// Registers work on a specific runtime, including from another thread.
    pub fn spawn_on<F>(&self, future: F, handle: &Handle) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.0.lock().count += 1;
        self.submit(future, handle)
    }

    /// Registers work only while the group is open.
    ///
    /// Registration and [`Self::close`] use the same lock. If closing wins,
    /// this returns `None` and drops the future without polling it. Otherwise
    /// [`Self::wait`] includes the task even if submission is still in progress.
    pub fn try_spawn_on<F>(&self, future: F, handle: &Handle) -> Option<JoinHandle<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        {
            let mut state = self.0.lock();
            if state.closed {
                return None;
            }
            state.count += 1;
        }
        Some(self.submit(future, handle))
    }

    fn submit<F>(&self, future: F, handle: &Handle) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        // Capture the guard before submission so even an unpolled cancellation counts.
        handle.spawn(Tracked {
            future: Box::pin(future),
            _completion: Completion(self.0.clone()),
        })
    }

    /// Returns true if this call changed the group from open to closed.
    pub fn close(&self) -> bool {
        self.0
            .change(|state| !core::mem::replace(&mut state.closed, true))
    }

    /// Whether the group has been closed.
    pub fn is_closed(&self) -> bool {
        self.0.lock().closed
    }

    /// The number of unfinished tasks.
    pub fn len(&self) -> usize {
        self.0.lock().count
    }

    /// Whether the group has no unfinished tasks.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Waits for all tasks to have left a closed group.
    pub async fn wait(&self) {
        loop {
            let listener = self.0.complete.listen();
            {
                let state = self.0.lock();
                if state.closed && state.count == 0 {
                    return;
                }
            }
            listener.await;
        }
    }
}

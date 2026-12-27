use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use pin_project_lite::pin_project;

use super::waiters::{Ticket, Waiters};
use super::{task::JoinHandle, Handle};

#[derive(Default, Debug)]
struct State {
    closed: bool,
    count: usize,
    // A running actor usually has no one waiting for it to stop. Keep
    // the first waker and its ticket together when a caller does wait.
    waiters: Option<Box<Waiters>>,
}

#[derive(Default, Debug)]
struct Group {
    state: Mutex<State>,
}

impl Group {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, update: impl FnOnce(&mut State) -> bool) -> bool {
        let mut state = self.lock();
        let changed = update(&mut state);
        if state.closed && state.count == 0 {
            if let Some(waiters) = state.waiters.as_deref_mut() {
                let ready = waiters.drain();
                drop(state);
                ready.wake_all();
            }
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

pin_project! {
    /// A group counts the task until the executor drops its pinned future.
    struct Tracked<F> {
        // This field must drop before the completion guard.
        #[pin]
        future: F,
        _completion: Completion,
    }
}

impl<F: Future> Future for Tracked<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.project().future.poll(cx)
    }
}

/// Tracks the lifetime of a group of owned tasks.
///
/// Closing makes the next empty group observable. A wait completes only
/// when the group is both closed and empty. Closing never cancels work.
#[derive(Debug, Default, Clone)]
pub struct TaskTracker {
    group: Arc<Group>,
    /// Where [`Self::spawn`] submits work, whoever calls it.
    home: Option<Handle>,
}

impl TaskTracker {
    /// Creates an open group with no registered tasks.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an open group whose work runs on `runtime`.
    ///
    /// Use this when the group is handed to callers that may be on another
    /// runtime or on none. Without it their work would run wherever they are,
    /// without the thread context that `runtime` gives its tasks.
    pub fn on(runtime: Handle) -> Self {
        Self {
            group: Arc::default(),
            home: Some(runtime),
        }
    }

    /// Returns the runtime that [`Self::spawn`] submits work to: the group's
    /// own, or the calling one for a group that has none.
    pub fn runtime(&self) -> Handle {
        self.home.clone().unwrap_or_else(Handle::current)
    }

    /// Registers work before submitting it to [the group's runtime](Self::runtime).
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawn_on(future, &self.runtime())
    }

    /// Registers work on a specific runtime, including from another thread.
    pub fn spawn_on<F>(&self, future: F, handle: &Handle) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.group.lock().count += 1;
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
            let mut state = self.group.lock();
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
            future,
            _completion: Completion(Arc::clone(&self.group)),
        })
    }

    /// Returns true if this call changed the group from open to closed.
    pub fn close(&self) -> bool {
        self.group
            .change(|state| !core::mem::replace(&mut state.closed, true))
    }

    /// Whether the group has been closed.
    pub fn is_closed(&self) -> bool {
        self.group.lock().closed
    }

    /// The number of unfinished tasks.
    pub fn len(&self) -> usize {
        self.group.lock().count
    }

    /// Whether the group has no unfinished tasks.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Waits for all tasks to have left a closed group.
    pub async fn wait(&self) {
        Wait {
            group: &self.group,
            ticket: None,
        }
        .await;
    }
}

struct Wait<'a> {
    group: &'a Group,
    ticket: Option<Ticket>,
}

impl Future for Wait<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let Self { group, ticket } = self.get_mut();
        // Check and register under the same lock as the final completion.
        // Foreign waker callbacks, including clone and drop, stay outside.
        let wake = cx.waker().clone();
        let mut state = group.lock();
        if state.closed && state.count == 0 {
            *ticket = None;
            return Poll::Ready(());
        }
        let waiters = state
            .waiters
            .get_or_insert_with(|| Box::new(Waiters::new()));
        let old = waiters.register(ticket, wake);
        drop(state);
        drop(old);
        Poll::Pending
    }
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket {
            let old = self
                .group
                .lock()
                .waiters
                .as_mut()
                .and_then(|w| w.remove(ticket));
            drop(old);
        }
    }
}

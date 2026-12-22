use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, Weak,
    },
    task::{Context, Poll},
};

use super::super::waiters::{Ticket, Waiters};

// Registration keys are private to a parent. The weak reference keeps its
// allocation's address unique until the entry is removed.
type Children = BTreeMap<usize, Weak<Node>>;

struct Node {
    cancelled: AtomicBool,
    waiters: Mutex<Waiters>,
    children: Mutex<Children>,
    propagation: Mutex<()>,
    // Keep the path to the root alive even when an intermediate handle is
    // dropped. The reverse edges are weak so descendants can leave at once.
    parent: Option<Arc<Self>>,
}

impl Node {
    const fn new(parent: Option<Arc<Self>>, cancelled: bool) -> Self {
        Self {
            cancelled: AtomicBool::new(cancelled),
            waiters: Mutex::new(Waiters::new()),
            children: Mutex::new(BTreeMap::new()),
            propagation: Mutex::new(()),
            parent,
        }
    }

    fn children(&self) -> MutexGuard<'_, Children> {
        self.children.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn waiters(&self) -> MutexGuard<'_, Waiters> {
        self.waiters.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wakes everybody who waits. The signal is already set, and a waiter
    /// checks it under the same lock before it registers, so none is missed.
    fn announce(&self) {
        let waiters = self.waiters().close();
        waiters.wake_all();
    }

    fn mark(&self) -> Children {
        let mut children = self.children();
        self.cancelled.store(true, Ordering::Release);
        std::mem::take(&mut *children)
    }

    fn mark_subtree(&self) -> Option<Vec<Arc<Self>>> {
        // Serialize overlapping traversals. A concurrent cancel must not
        // return just because it saw the parent's flag before the leaves
        // were reached. Only the root's propagation lock is ever used.
        let mut root = self;
        while let Some(parent) = &root.parent {
            root = parent;
        }
        let _propagation = root
            .propagation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.cancelled.load(Ordering::Acquire) {
            return None;
        }
        // Iterate rather than recurse through deep supervision trees.
        let mut pending = self
            .mark()
            .into_values()
            .filter_map(|child| child.upgrade())
            .collect::<Vec<_>>();
        let mut cursor = 0;
        while cursor < pending.len() {
            let children = pending[cursor].mark();
            pending.extend(children.into_values().filter_map(|child| child.upgrade()));
            cursor += 1;
        }
        Some(pending)
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        // A deep chain may lose its final strong reference at the leaf.
        // Unlink one edge at a time without recursing or nesting locks.
        let mut key = std::ptr::from_ref(self).addr();
        let mut ancestor = self.parent.take();
        while let Some(parent) = ancestor {
            parent.children().remove(&key);
            key = Arc::as_ptr(&parent).addr();
            ancestor = Arc::into_inner(parent).and_then(|mut node| node.parent.take());
        }
    }
}

/// A clonable cancellation signal. Clones share one signal, while
/// [children](Self::child_token) can be cancelled independently.
///
/// Dropping a token does not cancel it. Cancellation is permanent.
#[derive(Clone)]
pub struct CancellationToken(Option<Arc<Node>>);

impl Default for CancellationToken {
    fn default() -> Self {
        Self(Some(Arc::new(Node::new(None, false))))
    }
}

impl CancellationToken {
    /// Creates a fresh, independent signal.
    pub fn new() -> Self {
        Self::default()
    }

    /// A token that nothing can cancel. It allocates nothing, and
    /// [`cancel`](Self::cancel) has no effect on it.
    ///
    /// Hand it to an operation that takes a token when there is nothing that
    /// should interrupt it.
    #[must_use]
    pub const fn never() -> Self {
        Self(None)
    }

    /// Creates a child that inherits this token's cancellation, including
    /// cancellation that happened before this call.
    #[must_use]
    pub fn child_token(&self) -> Self {
        let Some(parent) = &self.0 else {
            return Self::new();
        };
        // Linearize registration with the parent's detach in Node::mark.
        let mut children = parent.children();
        if self.is_cancelled() {
            drop(children);
            return Self(Some(Arc::new(Node::new(None, true))));
        }

        let node = Arc::new(Node::new(Some(Arc::clone(parent)), false));
        children.insert(Arc::as_ptr(&node).addr(), Arc::downgrade(&node));
        drop(children);
        Self(Some(node))
    }

    /// Returns whether this token has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|node| node.cancelled.load(Ordering::Acquire))
    }

    /// Signals this token and its descendants. Peers and parents are unchanged.
    pub fn cancel(&self) {
        let Some(node) = &self.0 else {
            return;
        };
        let Some(pending) = node.mark_subtree() else {
            return;
        };
        // Wakers may synchronously inspect or cancel the same tree.
        node.announce();
        for node in pending {
            node.announce();
        }
    }

    /// Waits for cancellation without consuming the signal. A dropped
    /// future unregisters its waker.
    pub async fn cancelled(&self) {
        self.clone().cancelled_owned().await;
    }

    /// Waits for cancellation, keeping the token alive inside the future.
    pub const fn cancelled_owned(self) -> WaitForCancellationFutureOwned {
        WaitForCancellationFutureOwned {
            token: self,
            key: None,
        }
    }
}

impl fmt::Debug for CancellationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationToken")
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

/// The owned future returned by [`CancellationToken::cancelled_owned`].
#[must_use = "poll or await this future to observe cancellation"]
pub struct WaitForCancellationFutureOwned {
    token: CancellationToken,
    // Where its waker is registered, from the first poll that has to wait.
    key: Option<Ticket>,
}

impl Future for WaitForCancellationFutureOwned {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let Self { token, key } = self.get_mut();
        let Some(node) = &token.0 else {
            return Poll::Pending;
        };
        if let Some(id) = *key {
            let waiters = node.waiters();
            if token.is_cancelled() {
                return Poll::Ready(());
            }
            if waiters.will_wake(id, cx.waker()) {
                return Poll::Pending;
            }
        } else if token.is_cancelled() {
            return Poll::Ready(());
        }
        // A foreign waker's clone or drop may reenter this token. Neither
        // runs under its lock, including on the early return below.
        let wake = cx.waker().clone();
        let mut waiters = node.waiters();
        // Checked under the lock that announce takes after setting the signal.
        if token.is_cancelled() {
            return Poll::Ready(());
        }
        let old = waiters.register(key, wake);
        drop(waiters);
        drop(old);
        Poll::Pending
    }
}

impl Drop for WaitForCancellationFutureOwned {
    fn drop(&mut self) {
        if let (Some(node), Some(key)) = (&self.token.0, self.key) {
            let old = node.waiters().remove(key);
            drop(old);
        }
    }
}

use std::{
    collections::BTreeMap,
    fmt,
    future::{poll_fn, Future},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, Weak,
    },
    task::{Context, Poll},
};

use event_listener::{Event, EventListener};

// Registration keys are private to a parent. The weak reference keeps its
// allocation's address unique until the entry is removed.
type Children = BTreeMap<usize, Weak<Node>>;

#[derive(Default)]
struct Node {
    cancelled: AtomicBool,
    event: Event,
    children: Mutex<Children>,
    propagation: Mutex<()>,
    // Keep the path to the root alive even when an intermediate handle is
    // dropped. The reverse edges are weak so descendants can leave at once.
    parent: Option<Arc<Self>>,
}

impl Node {
    fn children(&self) -> MutexGuard<'_, Children> {
        self.children.lock().unwrap_or_else(PoisonError::into_inner)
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
#[derive(Clone, Default)]
pub struct CancellationToken(Arc<Node>);

impl CancellationToken {
    /// Creates a fresh, independent signal.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a child that inherits this token's cancellation, including
    /// cancellation that happened before this call.
    #[must_use]
    pub fn child_token(&self) -> Self {
        // Linearize registration with the parent's detach in Node::mark.
        let mut children = self.0.children();
        if self.is_cancelled() {
            drop(children);
            let child = Self::new();
            child.0.cancelled.store(true, Ordering::Release);
            return child;
        }

        let node = Arc::new(Node {
            parent: Some(Arc::clone(&self.0)),
            event: Event::new(),
            cancelled: AtomicBool::new(false),
            children: Mutex::new(BTreeMap::new()),
            propagation: Mutex::new(()),
        });
        children.insert(Arc::as_ptr(&node).addr(), Arc::downgrade(&node));
        drop(children);
        Self(node)
    }

    /// Returns whether this token has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    /// Signals this token and its descendants. Peers and parents are unchanged.
    pub fn cancel(&self) {
        let Some(pending) = self.0.mark_subtree() else {
            return;
        };
        // Wakers may synchronously inspect or cancel the same tree.
        self.0.event.notify(usize::MAX);
        for node in pending {
            node.event.notify(usize::MAX);
        }
    }

    /// Waits for cancellation without consuming the signal. A dropped
    /// future unregisters its waker.
    pub async fn cancelled(&self) {
        let mut listener = None;
        poll_fn(|cx| self.poll_cancelled(&mut listener, cx)).await;
    }

    /// Waits for cancellation, keeping the token alive inside the future.
    pub const fn cancelled_owned(self) -> WaitForCancellationFutureOwned {
        WaitForCancellationFutureOwned {
            token: self,
            listener: None,
        }
    }

    fn poll_cancelled(
        &self,
        listener: &mut Option<EventListener>,
        cx: &mut Context<'_>,
    ) -> Poll<()> {
        if !self.is_cancelled() {
            let waiting = listener.get_or_insert_with(|| self.0.event.listen());
            // Registration must precede the final check for cancellation.
            if !self.is_cancelled() {
                return Pin::new(waiting).poll(cx);
            }
        }
        *listener = None;
        Poll::Ready(())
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
    listener: Option<EventListener>,
}

impl Future for WaitForCancellationFutureOwned {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        this.token.poll_cancelled(&mut this.listener, cx)
    }
}

use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    panic::AssertUnwindSafe,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, Weak,
    },
    task::{Context, Poll},
};

use super::super::waiters::{Observers, Ticket};

// Registration keys are private to a parent. The weak reference keeps its
// allocation's address unique until the entry is removed.
#[derive(Default)]
enum Children {
    #[default]
    Empty,
    One(Weak<Node>),
    Branch(Box<Siblings>),
}

// Keep a handful of siblings in one allocation. A busy root also needs
// efficient removal in any order as actors stop and are replaced.
#[derive(Default)]
struct Siblings {
    first: [Option<Weak<Node>>; 4],
    overflow: BTreeMap<usize, Weak<Node>>,
}

impl Siblings {
    fn insert(&mut self, child: Weak<Node>) {
        if let Some(slot) = self.first.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(child);
        } else {
            self.overflow.insert(child.as_ptr().addr(), child);
        }
    }

    fn remove(&mut self, key: usize) {
        for slot in &mut self.first {
            if slot.as_ref().is_some_and(|c| c.as_ptr().addr() == key) {
                *slot = None;
                return;
            }
        }
        self.overflow.remove(&key);
        if self.overflow.is_empty() {
            // BTreeMap retains its last node after removal.
            self.overflow = BTreeMap::new();
        }
    }

    fn is_empty(&self) -> bool {
        self.overflow.is_empty() && self.first.iter().all(Option::is_none)
    }
}

impl Children {
    fn insert(&mut self, node: &Arc<Node>) {
        let child = Arc::downgrade(node);
        match self {
            Self::Empty => *self = Self::One(child),
            Self::One(first) => {
                let mut branch = Box::<Siblings>::default();
                branch.first[0] = Some(std::mem::take(first));
                branch.first[1] = Some(child);
                *self = Self::Branch(branch);
            }
            Self::Branch(index) => index.insert(child),
        }
    }

    fn remove(&mut self, key: usize) {
        match self {
            Self::One(child) if child.as_ptr().addr() == key => *self = Self::Empty,
            Self::Branch(index) => {
                index.remove(key);
                if index.is_empty() {
                    *self = Self::Empty;
                }
            }
            Self::Empty | Self::One(_) => {}
        }
    }

    fn append_live(self, pending: &mut Vec<Arc<Node>>) {
        match self {
            Self::Empty => {}
            Self::One(child) => {
                if let Some(node) = child.upgrade() {
                    pending.push(node);
                }
            }
            Self::Branch(index) => {
                let Siblings { first, overflow } = *index;
                pending.reserve(overflow.len() + first.iter().flatten().count());
                let all = first.into_iter().flatten().chain(overflow.into_values());
                pending.extend(all.filter_map(|child| child.upgrade()));
            }
        }
    }
}

struct State {
    waiters: Observers,
    children: Children,
}

struct Node {
    cancelled: AtomicBool,
    state: Mutex<State>,
    // This gate serializes tree walks. It protects no user data, and no
    // waker runs until the walk has released it.
    propagation: AssertUnwindSafe<parking_lot::Mutex<()>>,
    // Keep the path to the root alive even when an intermediate handle is
    // dropped. The reverse edges are weak so descendants can leave at once.
    parent: Option<Arc<Self>>,
}

impl Node {
    fn new(parent: Option<Arc<Self>>, cancelled: bool) -> Self {
        Self {
            cancelled: AtomicBool::new(cancelled),
            state: Mutex::new(State {
                waiters: Observers::default(),
                children: Children::Empty,
            }),
            propagation: AssertUnwindSafe(parking_lot::Mutex::new(())),
            parent,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wakes everybody who waits. The signal is already set, and a waiter
    /// checks it under the same lock before it registers, so none is missed.
    fn announce(&self) {
        let waiters = std::mem::take(&mut self.lock().waiters);
        waiters.wake_all();
    }

    fn mark(&self) -> Children {
        let mut state = self.lock();
        self.cancelled.store(true, Ordering::Release);
        std::mem::take(&mut state.children)
    }

    fn mark_subtree(&self) -> Option<Vec<Arc<Self>>> {
        // Serialize overlapping traversals. A concurrent cancel must not
        // return just because it saw the parent's flag before the leaves
        // were reached. Only the root's propagation lock is ever used.
        let mut root = self;
        while let Some(parent) = &root.parent {
            root = parent;
        }
        let _propagation = root.propagation.lock();
        if self.cancelled.load(Ordering::Acquire) {
            return None;
        }
        // Iterate rather than recurse through deep supervision trees.
        let mut pending = Vec::new();
        self.mark().append_live(&mut pending);
        let mut cursor = 0;
        while cursor < pending.len() {
            pending[cursor].mark().append_live(&mut pending);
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
            parent.lock().children.remove(key);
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
        let mut state = parent.lock();
        if self.is_cancelled() {
            drop(state);
            return Self(Some(Arc::new(Node::new(None, true))));
        }

        let node = Arc::new(Node::new(Some(Arc::clone(parent)), false));
        state.children.insert(&node);
        drop(state);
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
            let state = node.lock();
            if token.is_cancelled() {
                return Poll::Ready(());
            }
            if state.waiters.will_wake(id, cx.waker()) {
                return Poll::Pending;
            }
        } else if token.is_cancelled() {
            return Poll::Ready(());
        }
        // A foreign waker's clone or drop may reenter this token. Neither
        // runs under its lock, including on the early return below.
        let wake = cx.waker().clone();
        let mut state = node.lock();
        // Checked under the lock that announce takes after setting the signal.
        if token.is_cancelled() {
            return Poll::Ready(());
        }
        let old = state.waiters.register(key, wake);
        drop(state);
        drop(old);
        Poll::Pending
    }
}

impl Drop for WaitForCancellationFutureOwned {
    fn drop(&mut self) {
        if let (Some(node), Some(key)) = (&self.token.0, self.key) {
            let old = node.lock().waiters.remove(key);
            drop(old);
        }
    }
}

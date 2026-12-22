//! A root registration lives with the builder and then its running task.
//! Handles can stop it early, but never prolong its ownership.

use super::{broker::SubscriptionTable, ActorHandle, ActorRuntime};
use crate::actor::{ActorRole, Idle, ManagedActor};
use crate::runtime::sync::CancellationToken;
#[cfg(feature = "ipc")]
use dashmap::DashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

// Actors created on the same thread usually reuse the same slots. Allocate
// storage on the first actor created in a shard of this runtime. Multiple
// threads may share a shard and any thread can retire a registration.
const SHARDS: usize = 16;

#[derive(Default, Debug)]
pub(super) struct Roots([OnceLock<Arc<Shard>>; SHARDS]);

#[derive(Debug)]
struct Shard {
    entries: Mutex<Vec<ActorHandle>>,
    // Keep concurrent builders from all inserting and unlinking children
    // under the same runtime token. The runtime still cancels this branch.
    cancellation: CancellationToken,
}

impl Shard {
    fn entries(&self) -> MutexGuard<'_, Vec<ActorHandle>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn retire(&self, slot: &Slot) {
        let mut entries = self.entries();
        // This lock serializes both accesses to the index, including
        // when the actor moving into the gap is also retiring.
        let index = slot.index.load(Ordering::Relaxed);
        let retired = entries.swap_remove(index);
        if let Some(moved) = entries.get(index) {
            moved
                .root()
                .expect("registered root")
                .index
                .store(index, Ordering::Relaxed);
        }
        // Keep small populations warm and bound spare capacity even if
        // a long-lived actor was created at the very end of a burst.
        let capacity = entries.capacity();
        if (capacity > 64 && entries.is_empty())
            || (capacity > 512 && entries.len() <= capacity / 4)
        {
            entries.shrink_to_fit();
        }
        drop(entries);
        drop(retired);
    }
}

impl Roots {
    fn local(&self) -> &OnceLock<Arc<Shard>> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        thread_local! {
            static INDEX: usize = NEXT.fetch_add(1, Ordering::Relaxed) % SHARDS;
        }
        INDEX.with(|&index| &self.0[index])
    }

    pub(super) fn len(&self) -> usize {
        self.0
            .iter()
            .filter_map(OnceLock::get)
            .map(|s| s.entries().len())
            .sum()
    }

    /// Snapshot just the handles. A stop can retire its own slot, so the
    /// caller must not poll any stop future while holding a shard lock.
    pub(super) fn handles(&self) -> Vec<ActorHandle> {
        let mut handles = Vec::new();
        for shard in self.0.iter().filter_map(OnceLock::get) {
            handles.extend_from_slice(&shard.entries());
        }
        handles
    }
}

#[cfg(feature = "ipc")]
type Registry = DashMap<String, ActorHandle>;

#[derive(Debug, Default)]
struct Links {
    brokers: Vec<Weak<SubscriptionTable>>,
    #[cfg(feature = "ipc")]
    names: Vec<(Weak<Registry>, String)>,
}

#[derive(Debug)]
pub(super) struct Slot {
    registry: Weak<Shard>,
    // Read and written only under the owning shard's lock.
    index: AtomicUsize,
    links: Mutex<Option<Links>>,
    #[cfg(feature = "ipc")]
    owns_names: bool,
}

/// Non-cloneable lifetime guard carried across the idle/started transition.
pub struct RootRegistration(Arc<Slot>);

impl Drop for RootRegistration {
    fn drop(&mut self) {
        self.0.retire();
    }
}

impl ActorRuntime {
    fn shard(&self) -> &Arc<Shard> {
        self.0.roots.local().get_or_init(|| {
            Arc::new(Shard {
                entries: Mutex::default(),
                cancellation: self.0.cancellation_token.child_token(),
            })
        })
    }

    pub(crate) fn actor_token(&self) -> CancellationToken {
        self.shard().cancellation.child_token()
    }

    pub(super) fn register_root<S: Default + Send + std::fmt::Debug + 'static, R: ActorRole>(
        &self,
        mut actor: ManagedActor<Idle, S, R>,
    ) -> ManagedActor<Idle, S, R> {
        let shard = self.shard();
        let mut entries = shard.entries();
        let slot = Arc::new(Slot {
            registry: Arc::downgrade(shard),
            index: AtomicUsize::new(entries.len()),
            // Supervisors own child name retention across restarts.
            #[cfg(feature = "ipc")]
            owns_names: actor.parent.is_none(),
            links: Mutex::new(Some(Links::default())),
        });
        actor.handle.set_root(slot.clone());
        entries.push(actor.handle.clone());
        drop(entries);
        actor.registration = Some(RootRegistration(slot));
        actor
    }
}

impl Slot {
    fn links(&self) -> MutexGuard<'_, Option<Links>> {
        self.links.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn subscribe(&self, table: &Arc<SubscriptionTable>) -> bool {
        let mut current = self.links();
        let Some(links) = current.as_mut() else {
            return false;
        };
        let target = Arc::downgrade(table);
        if !links.brokers.iter().any(|old| old.ptr_eq(&target)) {
            links.brokers.push(target);
        }
        drop(current);
        true
    }

    pub(super) fn retire(&self) {
        // Only the winner can return this index to the shard. Old handles
        // can never retire the next actor to occupy the same slot.
        let links = self.links().take();
        let Some(links) = links else {
            return;
        };
        if let Some(shard) = self.registry.upgrade() {
            shard.retire(self);
        }
        for broker in links.brokers {
            if let Some(table) = broker.upgrade() {
                table.retain(|_, set| {
                    set.retain(|(_, handle)| !self.owns(handle));
                    !set.is_empty()
                });
            }
        }
        #[cfg(feature = "ipc")]
        for (weak, name) in links.names {
            if let Some(registry) = weak.upgrade() {
                self.remove_alias(&registry, &name);
            }
        }
    }

    fn owns(&self, handle: &ActorHandle) -> bool {
        handle
            .root()
            .is_some_and(|entry| std::ptr::eq(self, entry.as_ref()))
    }

    #[cfg(feature = "ipc")]
    fn remove_alias(&self, registry: &Registry, name: &str) {
        registry.remove_if(name, |_, handle| self.owns(handle));
    }

    #[cfg(feature = "ipc")]
    // Called while holding the vacant name entry. Retirement takes the
    // names in a short critical section before acquiring any map lock.
    pub(super) fn track(&self, registry: &Arc<Registry>, name: &str) -> bool {
        if !self.owns_names {
            return true;
        }
        let mut current = self.links();
        let Some(links) = current.as_mut() else {
            return false;
        };
        links
            .names
            .push((Arc::downgrade(registry), name.to_owned()));
        drop(current);
        true
    }

    #[cfg(feature = "ipc")]
    pub(super) fn untrack(&self, registry: &Arc<Registry>, name: &str) {
        if let Some(links) = self.links().as_mut() {
            let target = Arc::downgrade(registry);
            links.names.retain(|(r, n)| n != name || !r.ptr_eq(&target));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_one_actor_leaves_its_sibling_and_runtime_active() {
        let mut app = ActorRuntime::default();
        let first = app.new_actor::<()>();
        let second = app.new_actor::<()>();
        let token = second.cancellation_token.as_ref().unwrap();
        first.cancellation_token.as_ref().unwrap().cancel();
        assert!(!token.is_cancelled());
        assert!(!app.0.cancellation_token.is_cancelled());
        app.0.cancellation_token.cancel();
        assert!(token.is_cancelled());
        assert!(app.actor_token().is_cancelled());
    }

    #[test]
    fn retiring_an_old_incarnation_cannot_remove_a_reused_slot() {
        let mut app = ActorRuntime::default();
        let original = app.new_actor::<()>();
        let old = original.handle().root().unwrap().clone();
        old.retire();
        let replacement = app.new_actor::<()>();
        let current = replacement.handle().root().unwrap();
        let entries = app.shard().entries();
        assert_eq!(
            current.index.load(Ordering::Relaxed),
            old.index.load(Ordering::Relaxed)
        );
        drop(entries);
        assert!(old.registry.ptr_eq(&current.registry));
        drop(original);
        old.retire();
        let live = app.0.roots.handles();
        assert_eq!(live.len(), 1);
        assert!(Arc::ptr_eq(live[0].root().unwrap(), current));
        drop(replacement);
        assert_eq!(app.actor_count(), 0);
    }

    #[test]
    fn a_late_survivor_does_not_pin_the_storage_of_a_large_burst() {
        let mut app = ActorRuntime::default();
        let actors: Vec<_> = (0..1023).map(|_| app.new_actor::<()>()).collect();
        let survivor = app.new_actor::<()>();
        let shard = app.shard();
        assert_eq!(shard.entries().len(), actors.len() + 1);
        drop(actors);
        assert!(shard.entries().capacity() <= 512);
        assert_eq!(app.actor_count(), 1);
        drop(survivor);
        assert_eq!(shard.entries().capacity(), 0);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn roots_can_outlive_the_registering_thread_and_retire_elsewhere() {
        let app = ActorRuntime::default();
        let builders = std::thread::scope(|scope| {
            // Launch every registration before joining any thread.
            let joins: [_; SHARDS + 1] = std::array::from_fn(|_| {
                let mut app = app.clone();
                scope.spawn(move || app.new_actor::<()>())
            });
            joins.map(|join| join.join().unwrap())
        });
        assert_eq!(app.actor_count(), builders.len());
        // The workers are gone, but every branch must still observe a
        // forced shutdown, including actors sharing the same shard.
        app.0.cancellation_token.cancel();
        for actor in &builders {
            assert!(actor.cancellation_token.as_ref().unwrap().is_cancelled());
        }
        let late = std::thread::scope(|scope| scope.spawn(|| app.actor_token()).join().unwrap());
        assert!(late.is_cancelled());
        let snapshot = app.0.roots.handles();
        assert_eq!(snapshot.len(), builders.len());
        for handle in snapshot {
            handle.root().unwrap().retire();
        }
        assert_eq!(app.actor_count(), 0);
        drop(builders);
    }
}

//! A root registration lives with the builder and then its running task.
//! Handles can stop it early, but never prolong its ownership.

use super::{broker::SubscriptionTable, ActorHandle, ActorRuntime};
use crate::actor::{ActorRole, Idle, ManagedActor};
use dashmap::DashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

pub(super) type Roots = DashMap<usize, ActorHandle>;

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
    registry: Weak<Roots>,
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
    pub(super) fn register_root<S: Default + Send + std::fmt::Debug + 'static, R: ActorRole>(
        &self,
        mut actor: ManagedActor<Idle, S, R>,
    ) -> ManagedActor<Idle, S, R> {
        let slot = Arc::new(Slot {
            registry: Arc::downgrade(&self.0.roots),
            // Supervisors own child name retention across restarts.
            #[cfg(feature = "ipc")]
            owns_names: actor.parent.is_none(),
            links: Mutex::new(Some(Links::default())),
        });
        actor.handle.set_root(slot.clone());
        self.0.roots.insert(slot.key(), actor.handle.clone());
        actor.registration = Some(RootRegistration(slot));
        actor
    }
}

impl Slot {
    // Two incarnations can overlap with the same ERN. An Arc address is
    // unique until every handle that could retire this slot is gone.
    fn key(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }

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
        // Detach once. Never wait for a registry shard with this lock held.
        let links = self.links().take();
        let Some(links) = links else {
            return;
        };
        if let Some(roots) = self.registry.upgrade() {
            roots.remove(&self.key());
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

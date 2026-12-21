//! A root registration lives with the builder and then its running task.
//! Handles can stop it early, but never prolong its ownership.

use super::{ActorHandle, ActorRuntime};
use crate::actor::{Idle, ManagedActor};
use dashmap::DashMap;
use std::sync::{Arc, Weak};

pub(super) type Roots = DashMap<usize, ActorHandle>;

#[cfg(feature = "ipc")]
type Registry = DashMap<String, ActorHandle>;

#[cfg(feature = "ipc")]
#[derive(Debug, Default)]
struct Aliases {
    retired: bool,
    names: Vec<(Weak<Registry>, String)>,
}

#[derive(Debug)]
pub(super) struct Slot {
    registry: Weak<Roots>,
    #[cfg(feature = "ipc")]
    aliases: Option<parking_lot::Mutex<Aliases>>,
}

/// Non-cloneable lifetime guard carried across the idle/started transition.
pub struct RootRegistration(Arc<Slot>);

impl Drop for RootRegistration {
    fn drop(&mut self) {
        self.0.retire();
    }
}

impl ActorRuntime {
    pub(super) fn register_root<S: Default + Send + std::fmt::Debug + 'static>(
        &self,
        mut actor: ManagedActor<Idle, S>,
    ) -> ManagedActor<Idle, S> {
        let slot = Arc::new(Slot {
            registry: Arc::downgrade(&self.0.roots),
            // Supervisors own child name retention across restarts.
            #[cfg(feature = "ipc")]
            aliases: actor.parent.is_none().then(Default::default),
        });
        actor.handle.root = Some(slot.clone());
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

    pub(super) fn retire(&self) {
        if let Some(roots) = self.registry.upgrade() {
            roots.remove(&self.key());
        }
        #[cfg(feature = "ipc")]
        if let Some(aliases) = &self.aliases {
            let names = {
                let mut current = aliases.lock();
                current.retired = true;
                std::mem::take(&mut current.names)
            };
            for (weak, name) in names {
                if let Some(registry) = weak.upgrade() {
                    self.remove_alias(&registry, &name);
                }
            }
        }
    }

    #[cfg(feature = "ipc")]
    fn remove_alias(&self, registry: &Registry, name: &str) {
        registry.remove_if(name, |_, handle| {
            handle
                .root
                .as_ref()
                .is_some_and(|slot| std::ptr::eq(self, slot.as_ref()))
        });
    }

    #[cfg(feature = "ipc")]
    // Called while holding the vacant name entry. Retirement takes the
    // names in a short critical section before acquiring any map lock.
    pub(super) fn track(&self, registry: &Arc<Registry>, name: &str) -> bool {
        let Some(aliases) = &self.aliases else {
            return true;
        };
        let mut current = aliases.lock();
        if current.retired {
            return false;
        }
        current
            .names
            .push((Arc::downgrade(registry), name.to_owned()));
        true
    }

    #[cfg(feature = "ipc")]
    pub(super) fn untrack(&self, registry: &Arc<Registry>, name: &str) {
        if let Some(aliases) = &self.aliases {
            let target = Arc::downgrade(registry);
            aliases
                .lock()
                .names
                .retain(|(r, n)| n != name || !r.ptr_eq(&target));
        }
    }
}

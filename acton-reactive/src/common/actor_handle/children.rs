//! A small family needs only the handles it has adopted. The public
//! `children()` API promises a live `&DashMap`, so the first request for
//! that view, overflow or concurrent access moves them into a permanent map.

use std::borrow::Cow;
use std::io::Write;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use super::{ActorHandle, DashMap, Ern};

type Slots = [Option<ActorHandle>; 8];
type Index = DashMap<String, ActorHandle>;

// The public map uses the ERN's Display spelling. Format common keys once
// into the caller's storage. Deep identifiers can still use the full string.
const KEY_BYTES: usize = 128;

fn key<'a>(id: &Ern, buffer: &'a mut [u8; KEY_BYTES]) -> Cow<'a, str> {
    let mut remaining = buffer.as_mut_slice();
    if write!(remaining, "{id}").is_err() {
        return Cow::Owned(id.to_string());
    }
    let unused = remaining.len();
    let written = &buffer[..buffer.len() - unused];
    Cow::Borrowed(std::str::from_utf8(written).expect("Display writes UTF-8"))
}

fn owned_key(child: &ActorHandle) -> String {
    key(child.0.address.id(), &mut [0; KEY_BYTES]).into_owned()
}

#[derive(Debug, Default)]
pub(super) struct Children {
    slots: Mutex<Slots>,
    index: OnceLock<Index>,
}

impl Children {
    pub(super) fn index(&self) -> &Index {
        if let Some(index) = self.index.get() {
            return index;
        }
        // Hold the write lock until publication. A concurrent adoption must
        // either be copied into the index here or insert directly into it.
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        self.index.get_or_init(|| {
            let index = Index::new();
            for child in slots.iter_mut().filter_map(Option::take) {
                index.insert(owned_key(&child), child);
            }
            index
        })
    }

    pub(super) fn insert(&self, child: ActorHandle) {
        if let Some(mut slots) = self.compact() {
            let id = child.0.address.id();
            // Slots fill in order and never have holes before publication.
            let available = slots
                .iter_mut()
                .find(|slot| slot.as_ref().is_none_or(|prior| prior.0.address.id() == id));
            if let Some(slot) = available {
                let prior = slot.replace(child);
                drop(slots);
                drop(prior);
                return;
            }
        }
        self.index().insert(owned_key(&child), child);
    }

    fn compact(&self) -> Option<MutexGuard<'_, Slots>> {
        if self.index.get().is_some() {
            return None;
        }
        // Once callers overlap, use the sharded map to avoid serializing
        // lookups. Check again under the lock in case publication just won.
        let slots = self.slots.try_lock().ok()?;
        self.index.get().is_none().then_some(slots)
    }

    pub(super) fn find(&self, id: &Ern) -> Option<ActorHandle> {
        if let Some(slots) = self.compact() {
            return slots
                .iter()
                .flatten()
                .find(|child| child.0.address.id() == id)
                .cloned();
        }
        let mut buffer = [0; KEY_BYTES];
        self.index()
            .get(key(id, &mut buffer).as_ref())
            .map(|entry| entry.value().clone())
    }

    pub(super) fn visit(&self, mut record: impl FnMut(&ActorHandle)) {
        if let Some(slots) = self.compact() {
            for child in slots.iter().flatten() {
                record(child);
            }
        } else {
            for entry in self.index() {
                record(entry.value());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::handle;
    use super::ActorHandle;
    use crate::common::ManualClock;
    use crate::runtime::mpsc;
    use crate::traits::ActorHandleInterface;
    use std::sync::{Arc, Barrier};

    #[test]
    fn find_and_shutdown_keep_the_small_family_compact() {
        let parent = handle("parent");
        let timed = parent.with_clock(Arc::new(ManualClock::new()));
        let original = handle("child");
        let id = original.id();
        assert!(timed.find_child(&id).is_none());
        parent.visit_children(|_| panic!("no children yet"));
        assert!(parent.family().get().is_none());

        // The same identifier can be adopted with a different mailbox.
        timed.adopted().insert(original);
        let replacement = ActorHandle::new(id.clone(), mpsc::channel(1).0);
        parent.adopted().insert(replacement.clone());
        let found = timed.find_child(&id).unwrap();
        assert!(Arc::ptr_eq(&replacement.0, &found.0));
        let mut visited = Vec::new();
        parent.visit_children(|child| visited.push(child.id()));
        assert_eq!(visited, std::slice::from_ref(&id));
        assert!(parent.adopted().index.get().is_none());

        // An exposed map becomes authoritative, including arbitrary removals.
        assert_eq!(timed.children().len(), 1);
        parent.children().remove(&id.to_string()).unwrap();
        assert!(timed.find_child(&id).is_none());
        parent.visit_children(|_| panic!("removed through a clone"));
    }

    #[test]
    fn a_long_identifier_is_never_truncated_to_the_inline_buffer() {
        let parent = handle("parent");
        let prefix = parent
            .id()
            .add_part("a".repeat(60))
            .unwrap()
            .add_part("b".repeat(60))
            .unwrap();
        let _ = parent.children();
        for name in ["first", "second"] {
            let id = prefix.add_part(name).unwrap();
            assert!(id.to_string().len() > 128);
            let child = ActorHandle::new(id.clone(), mpsc::channel(1).0);
            parent.adopted().insert(child.clone());
            assert!(parent.children().contains_key(&id.to_string()));
            assert_eq!(parent.find_child(&id), Some(child));
        }
        assert_eq!(parent.children().len(), 2);
    }

    #[test]
    fn overflowing_the_slots_transfers_the_original_handles() {
        let parent = handle("parent");
        let children: Vec<_> = (0..20).map(|i| handle(&format!("worker{i}"))).collect();
        for child in &children {
            parent.adopted().insert(child.clone());
        }
        assert!(parent.adopted().index.get().is_some());
        for child in children {
            let found = parent.find_child(&child.id()).unwrap();
            assert!(Arc::ptr_eq(&found.0, &child.0));
        }
    }

    #[test]
    fn concurrent_adoption_and_map_access_preserve_every_child() {
        let parent = handle("parent");
        let children: Vec<_> = (0..256).map(|i| handle(&format!("worker{i}"))).collect();
        let groups = children.chunks(64);
        let start = Barrier::new(groups.len() + 1);
        std::thread::scope(|threads| {
            for group in groups {
                let (start, parent) = (&start, &parent);
                threads.spawn(move || {
                    start.wait();
                    for child in group {
                        parent.adopted().insert(child.clone());
                        assert!(parent.find_child(&child.id()).is_some());
                    }
                });
            }
            start.wait();
            let _ = parent.children();
        });
        assert_eq!(parent.children().len(), children.len());
        for child in children {
            assert_eq!(parent.find_child(&child.id()), Some(child));
        }
    }
}

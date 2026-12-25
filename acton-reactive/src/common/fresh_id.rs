//! Fresh identifiers for actors, built without a system call for each one.
//!
//! [`Ern::with_root`] first tries the name as a complete identifier, then
//! rewrites it into a legal prefix, then asks the operating system for random
//! bytes. A name that is already a legal prefix needs none of the first two,
//! and the bytes can come from a generator the thread seeds once.

use acton_ern::prelude::{Account, Category, Domain, EntityRoot, Ern, ErnError, Parts};

/// The longest prefix a `TypeID` allows.
const MAX_PREFIX: usize = 63;

/// An [`Ern`] with a new root named `name` and defaults everywhere else.
///
/// The result has the same form as [`Ern::with_root`] gives: a complete
/// identifier is kept, and a bare name gets a new `UUIDv7` suffix.
pub fn root_ern(name: String) -> Result<Ern, ErnError> {
    if let Some(root) = plain_root(&name) {
        return Ok(Ern::new(
            Domain::default(),
            Category::default(),
            Account::default(),
            root,
            Parts::default(),
        ));
    }
    Ern::with_root(name)
}

/// A new root for a name that needs no rewriting, or `None` to take the
/// general path.
fn plain_root(name: &str) -> Option<EntityRoot> {
    if !is_plain_prefix(name) {
        return None;
    }
    let (millis, entropy) = stamp()?;
    EntityRoot::new_v7(name, millis, &entropy).ok()
}

/// Whether `name` is already a legal prefix: lowercase letters with single or
/// repeated underscores inside. Such a name is never a complete identifier,
/// whose suffix starts with a digit.
fn is_plain_prefix(name: &str) -> bool {
    let bytes = name.as_bytes();
    let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else {
        return false;
    };
    bytes.len() <= MAX_PREFIX
        && first.is_ascii_lowercase()
        && last.is_ascii_lowercase()
        && bytes.iter().all(|b| b.is_ascii_lowercase() || *b == b'_')
}

/// The wall clock in milliseconds and ten bytes that no other identifier
/// made in this millisecond is likely to share.
///
/// The bytes are the output of a keyed hash over a counter. Each thread takes
/// its key from the operating system once, so they are as hard to guess and
/// as unlikely to repeat as bytes read from the system for each identifier. A
/// process that forks without `exec` shares its key with the child. `None`
/// where the target has no system clock, as on `wasm32-unknown-unknown`.
#[cfg(not(target_arch = "wasm32"))]
fn stamp() -> Option<(u64, [u8; 10])> {
    use std::cell::Cell;
    use std::hash::{BuildHasher, RandomState};
    use std::time::SystemTime;

    thread_local! {
        static KEY: RandomState = RandomState::new();
        static NEXT: Cell<u64> = const { Cell::new(0) };
    }

    let elapsed = SystemTime::UNIX_EPOCH.elapsed().ok()?;
    let millis = u64::try_from(elapsed.as_millis()).ok()?;
    let count = NEXT.replace(NEXT.get().wrapping_add(2));
    let (high, low) = KEY.with(|key| (key.hash_one(count), key.hash_one(count.wrapping_add(1))));
    let mut entropy = [0; 10];
    entropy[..8].copy_from_slice(&high.to_le_bytes());
    entropy[8..].copy_from_slice(&low.to_le_bytes()[..2]);
    Some((millis, entropy))
}

#[cfg(target_arch = "wasm32")]
const fn stamp() -> Option<(u64, [u8; 10])> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn a_plain_name_gets_the_same_form_as_the_general_path() {
        let fast = root_ern("worker_pool".to_owned()).unwrap();
        let general = Ern::with_root("worker_pool").unwrap();

        assert!(plain_root("worker_pool").is_some());
        assert_eq!(fast.name(), general.name());
        assert_eq!(fast.domain(), general.domain());
        assert_eq!(fast.category(), general.category());
        assert_eq!(fast.account(), general.account());
        assert_eq!(fast.parts(), general.parts());
        assert_eq!(fast.root().as_str().len(), general.root().as_str().len());
        // A reader of the text gets the same identity back.
        assert_eq!(fast, fast.to_string().parse::<Ern>().unwrap());
    }

    #[test]
    fn every_identifier_is_new_on_one_thread_and_across_threads() {
        let made: Vec<String> = std::thread::scope(|scope| {
            let threads: [_; 4] = std::array::from_fn(|_| {
                scope.spawn(|| {
                    (0..20_000)
                        .map(|_| root_ern("actor".to_owned()).unwrap().to_string())
                        .collect::<Vec<_>>()
                })
            });
            threads
                .into_iter()
                .flat_map(|thread| thread.join().unwrap())
                .collect()
        });

        let distinct: HashSet<&String> = made.iter().collect();
        assert_eq!(distinct.len(), made.len());
    }

    #[test]
    fn a_later_identifier_never_sorts_a_millisecond_or_more_earlier() {
        let earlier = root_ern("actor".to_owned()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
        let later = root_ern("actor".to_owned()).unwrap();
        assert!(earlier.root() < later.root());
    }

    #[test]
    fn names_that_need_rewriting_take_the_general_path() {
        for name in ["Worker", "worker-1", "_worker", "worker_", "wörker", ""] {
            assert!(plain_root(name).is_none(), "{name:?}");
        }
        assert!(plain_root(&"a".repeat(MAX_PREFIX)).is_some());
        assert!(plain_root(&"a".repeat(MAX_PREFIX + 1)).is_none());

        assert_eq!(root_ern("Worker-1".to_owned()).unwrap().name(), "worker");
        assert!(root_ern(String::new()).is_err());
    }

    #[test]
    fn a_complete_identifier_is_kept() {
        let stored = "pool_01h455vb4pex5vsknk084sn02q";
        assert!(plain_root(stored).is_none());
        assert_eq!(root_ern(stored.to_owned()).unwrap().root().as_str(), stored);
    }
}

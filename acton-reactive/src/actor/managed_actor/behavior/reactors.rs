//! A small layer can dispatch by comparing type IDs directly. Larger
//! layers use one hash lookup, independent of registration order.

use std::any::TypeId;
use std::collections::HashMap;

pub(super) enum Reactors<R> {
    Inline([Option<(TypeId, R)>; 2]),
    Indexed(HashMap<TypeId, R>),
}

impl<R> Default for Reactors<R> {
    fn default() -> Self {
        Self::Inline([None, None])
    }
}

impl<R> Reactors<R> {
    #[inline]
    pub(super) fn get(&self, key: TypeId) -> Option<&R> {
        match self {
            Self::Inline(slots) => slots
                .iter()
                .flatten()
                .find_map(|(id, item)| (*id == key).then_some(item)),
            Self::Indexed(table) => table.get(&key),
        }
    }

    pub(super) fn insert(&mut self, key: TypeId, item: R) {
        match self {
            Self::Inline(slots) => {
                // Layers only grow. All occupied entries precede any empty one.
                for slot in &mut *slots {
                    if slot.as_ref().is_none_or(|(id, _)| *id == key) {
                        *slot = Some((key, item));
                        return;
                    }
                }
                let mut table = HashMap::with_capacity(slots.len() + 1);
                table.extend(slots.iter_mut().filter_map(Option::take));
                table.insert(key, item);
                *self = Self::Indexed(table);
            }
            Self::Indexed(table) => {
                table.insert(key, item);
            }
        }
    }

    pub(super) fn any(&self, mut check: impl FnMut(&R) -> bool) -> bool {
        match self {
            Self::Inline(slots) => slots.iter().flatten().any(|(_, item)| check(item)),
            Self::Indexed(table) => table.values().any(check),
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Inline(slots) => slots.iter().flatten().count(),
            Self::Indexed(table) => table.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotion_keeps_prior_registrations_and_replacements() {
        let keys = [
            TypeId::of::<u8>(),
            TypeId::of::<i8>(),
            TypeId::of::<u16>(),
            TypeId::of::<i16>(),
            TypeId::of::<i32>(),
        ];
        let mut table = Reactors::default();
        for (i, key) in keys.into_iter().enumerate() {
            assert!(table.get(key).is_none());
            table.insert(key, 100);
            assert!(table.any(|n| *n == 100));
            table.insert(key, i);
            assert_eq!(table.len(), i + 1);
            assert_eq!(matches!(table, Reactors::Inline(_)), i < 2);
            assert!(!table.any(|n| *n == 100));
            for (n, other) in keys[..=i].iter().enumerate() {
                assert_eq!(table.get(*other), Some(&n));
            }
        }
        table.insert(keys[0], 200);
        assert_eq!(table.get(keys[0]), Some(&200));
        assert_eq!(table.len(), keys.len());
    }
}

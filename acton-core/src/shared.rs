//! Shared ownership is optional. Static and scoped storage use a plain reference.

use core::ops::Deref;

#[cfg(feature = "alloc")]
use portable_atomic_util::Arc;

pub enum Shared<'a, T> {
    Borrowed(&'a T),
    #[cfg(feature = "alloc")]
    Owned(Arc<T>),
}

impl<T> Shared<'_, T> {
    #[cfg(feature = "alloc")]
    pub(crate) fn owned(value: T) -> Self {
        Self::Owned(Arc::new(value))
    }
}

impl<T> Clone for Shared<'_, T> {
    fn clone(&self) -> Self {
        match self {
            Self::Borrowed(value) => Self::Borrowed(value),
            #[cfg(feature = "alloc")]
            Self::Owned(value) => Self::Owned(value.clone()),
        }
    }
}

impl<T> Deref for Shared<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(value) => value,
            #[cfg(feature = "alloc")]
            Self::Owned(value) => value,
        }
    }
}

// Never wrap back to a generation that an old sender could still hold.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Generation(u64);

impl Generation {
    pub(crate) const INITIAL: Self = Self(0);
    #[cfg(feature = "alloc")]
    pub(crate) const FIRST: Self = Self(1);

    pub(crate) const fn matches(self, other: Self) -> bool {
        self.0 == other.0
    }

    pub(crate) const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }
}

use serde::{Deserialize, Serialize};

/// A stable member identity, independent of its rank in the roster.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ReplicaId(pub u8);

impl ReplicaId {
    /// Sentinel value excluded from a configured cluster.
    pub const RESERVED: Self = Self(u8::MAX);
}

impl core::fmt::Display for ReplicaId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "r{}", self.0)
    }
}

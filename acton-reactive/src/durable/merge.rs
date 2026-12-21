//! Actor state that can advance independently on each member.

use std::{path::PathBuf, time::Duration};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::{
    distributed::{AgentUri, DeliveryError, PeerId},
    prelude::ActonMessage,
};

/// A state-based conflict-free replicated data type (CRDT).
///
/// `merge` must be associative, commutative and idempotent. A successful
/// local update must only advance state under this merge order. Apply no
/// external side effects in either method.
pub trait MergeActor:
    Default + Clone + Eq + Serialize + DeserializeOwned + Send + Sync + 'static
{
    /// A stable versioned description of the replicated state.
    const SCHEMA: &'static str;
    /// A local operation. Only the resulting state crosses the network.
    type Command: ActonMessage;
    /// Advance this node's copy. The runtime supplies its authenticated ID.
    fn apply(&mut self, local: PeerId, command: Self::Command) -> Result<(), DeliveryError>;
    /// Combine a possibly older, duplicated or concurrently updated copy.
    fn merge(&mut self, other: &Self);
    /// Check application invariants against the sorted member roster.
    fn valid(&self, members: &[PeerId]) -> bool;
}

/// Membership and storage for an actor supporting offline writes.
#[derive(Clone, Debug)]
pub struct MergeConfig {
    /// Public logical identity of this actor.
    pub address: AgentUri,
    /// Fixed identities allowed to exchange state.
    pub members: Vec<PeerId>,
    /// Private local journal in an application-owned directory.
    pub path: PathBuf,
    /// How often peers compare digests even when no local writes occur.
    pub interval: Duration,
}

impl MergeConfig {
    /// Register two or more peers, with a local journal per participant.
    pub fn new(
        address: AgentUri,
        members: impl IntoIterator<Item = PeerId>,
        path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            address,
            members: members.into_iter().collect(),
            path: path.into(),
            interval: Duration::from_millis(500),
        }
    }

    /// Choose an interval for repairing lost updates or reconnecting peers.
    #[must_use]
    pub const fn with_interval(mut self, interval: Duration) -> Self {
        self.interval = interval;
        self
    }
}

/// Acknowledgement of one durable local state. Other nodes may still lag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCommit<A> {
    /// Monotonic position in this node's own journal.
    pub revision: u64,
    /// Local state at this revision.
    pub state: A,
}

/// A grow-only counter. Each node advances its own component. Merging
/// takes the maximum for each component so repeats never double-count.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GrowOnlyCounter(Vec<(PeerId, u64)>);

impl GrowOnlyCounter {
    /// Sum of all increments this replica has observed.
    pub fn total(&self) -> u128 {
        self.0.iter().map(|(_, count)| u128::from(*count)).sum()
    }

    /// This replica's latest observed contribution from one member.
    pub fn contribution(&self, peer: PeerId) -> u64 {
        self.0
            .binary_search_by_key(&peer, |pair| pair.0)
            .map_or(0, |index| self.0[index].1)
    }

    fn raise(&mut self, member: PeerId, amount: u64) {
        match self.0.binary_search_by_key(&member, |pair| pair.0) {
            Ok(index) => self.0[index].1 = self.0[index].1.max(amount),
            Err(index) if amount > 0 => self.0.insert(index, (member, amount)),
            Err(_) => (),
        }
    }
}

impl MergeActor for GrowOnlyCounter {
    const SCHEMA: &'static str = "acton.counter.grow-only.v1";
    type Command = u64;

    fn apply(&mut self, local: PeerId, command: Self::Command) -> Result<(), DeliveryError> {
        let next = self
            .contribution(local)
            .checked_add(command)
            .ok_or(DeliveryError::TooLarge)?;
        self.raise(local, next);
        Ok(())
    }

    fn merge(&mut self, other: &Self) {
        for &(peer, amount) in &other.0 {
            self.raise(peer, amount);
        }
    }

    fn valid(&self, members: &[PeerId]) -> bool {
        self.0.len() <= members.len()
            && self.0.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && self
                .0
                .iter()
                .all(|(peer, amount)| *amount > 0 && members.binary_search(peer).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn increments_are_local_and_merge_forms_a_join() {
        let members = [PeerId::from_bytes([1; 32]), PeerId::from_bytes([2; 32])];
        let mut a = GrowOnlyCounter::default();
        let mut b = a.clone();
        a.apply(members[0], 4).unwrap();
        b.apply(members[1], u64::MAX).unwrap();
        let mut c = a.clone();
        c.apply(members[0], 2).unwrap();
        assert_eq!(b.apply(members[1], 1), Err(DeliveryError::TooLarge));
        assert!(!b.valid(&members[..1]));
        let join = |mut left: GrowOnlyCounter, right: &GrowOnlyCounter| {
            left.merge(right);
            left
        };
        assert_eq!(join(a.clone(), &a), a);
        assert_eq!(join(a.clone(), &b), join(b.clone(), &a));
        let union = join(join(a.clone(), &b), &c);
        assert_eq!(union, join(a, &join(b, &c)));
        assert_eq!(union.total(), u128::from(u64::MAX) + 6);
        assert!(union.valid(&members));
    }
}

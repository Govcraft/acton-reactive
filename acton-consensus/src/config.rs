use crate::error::ConfigError;
use crate::id::ReplicaId;
use crate::roster::Roster;

/// Fixed membership and timing thresholds measured in logical pulses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterConfig {
    members: Roster,
    heartbeat_pulses: u32,
    primary_timeout_pulses: u32,
    view_change_timeout_cap_pulses: u32,
}

impl ClusterConfig {
    /// Use consecutive identities from zero up to the replica count.
    pub fn new(
        replicas: u8,
        heartbeat_pulses: u32,
        primary_timeout_pulses: u32,
    ) -> Result<Self, ConfigError> {
        Self::with_members(
            Roster::contiguous(replicas),
            heartbeat_pulses,
            primary_timeout_pulses,
        )
    }

    /// Use an explicit odd roster of at least three distinct members.
    pub fn with_members(
        members: Roster,
        heartbeat_pulses: u32,
        primary_timeout_pulses: u32,
    ) -> Result<Self, ConfigError> {
        let replicas = members.len();
        if replicas < 3 {
            return Err(ConfigError::TooFewReplicas { replicas });
        }
        if replicas.is_multiple_of(2) {
            return Err(ConfigError::EvenReplicas { replicas });
        }
        if members.contains(ReplicaId::RESERVED) {
            return Err(ConfigError::ReservedReplicaId);
        }
        if heartbeat_pulses == 0 {
            return Err(ConfigError::ZeroHeartbeat);
        }
        if primary_timeout_pulses == 0 {
            return Err(ConfigError::ZeroTimeout);
        }
        if primary_timeout_pulses <= heartbeat_pulses {
            return Err(ConfigError::TimeoutNotAfterHeartbeat {
                heartbeat: heartbeat_pulses,
                timeout: primary_timeout_pulses,
            });
        }
        Ok(Self {
            members,
            heartbeat_pulses,
            primary_timeout_pulses,
            view_change_timeout_cap_pulses: primary_timeout_pulses,
        })
    }

    /// Allow failed view changes to back off up to this many pulses.
    #[must_use]
    pub const fn with_view_change_timeout_cap_pulses(mut self, cap_pulses: u32) -> Self {
        self.view_change_timeout_cap_pulses = if cap_pulses > self.primary_timeout_pulses {
            cap_pulses
        } else {
            self.primary_timeout_pulses
        };
        self
    }

    /// Total number of configured members.
    #[must_use]
    pub fn replicas(&self) -> u8 {
        u8::try_from(self.members.len()).unwrap_or(u8::MAX)
    }

    /// Configured set of eligible identities.
    #[must_use]
    pub const fn roster(&self) -> Roster {
        self.members
    }

    /// Whether the identity belongs to this configuration.
    #[must_use]
    pub fn is_member(&self, id: ReplicaId) -> bool {
        self.members.contains(id)
    }

    /// Maximum idle interval between primary heartbeats.
    #[must_use]
    pub const fn heartbeat_pulses(&self) -> u32 {
        self.heartbeat_pulses
    }

    /// Primary silence required for a backup to initiate a view change.
    #[must_use]
    pub const fn primary_timeout_pulses(&self) -> u32 {
        self.primary_timeout_pulses
    }

    /// Maximum delay before another view change attempt.
    #[must_use]
    pub const fn view_change_timeout_cap_pulses(&self) -> u32 {
        self.view_change_timeout_cap_pulses
    }

    /// Number of simultaneous crash failures that leave a quorum.
    #[must_use]
    pub fn faults(&self) -> usize {
        self.members.len() / 2
    }

    /// Distinct members required to decide a log prefix or view.
    #[must_use]
    pub fn quorum(&self) -> usize {
        self.faults() + 1
    }

    /// Rotate leadership in ascending member order, skipping unused identities.
    #[must_use]
    pub fn primary_for(&self, view: u64) -> ReplicaId {
        let count = u64::from(self.replicas());
        let rank = usize::try_from(view % count).unwrap_or(0);
        self.members
            .nth(rank)
            .expect("a validated roster holds the rank of any view modulo its size")
    }

    /// Next representable view for an eligible successor.
    #[must_use]
    pub fn next_view_for(&self, view: u64, successor: ReplicaId) -> Option<u64> {
        let target = u64::try_from(self.members.position(successor)?).ok()?;
        let count = u64::from(self.replicas());
        let current = view % count;
        let ahead = (target + count - current) % count;

        let ahead = if ahead == 0 { count } else { ahead };
        view.checked_add(ahead)
    }

    /// Configured identities in ascending order.
    pub fn members(&self) -> impl Iterator<Item = ReplicaId> {
        self.members.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::{ClusterConfig, ConfigError, ReplicaId, Roster};

    #[test]
    fn a_membership_holding_the_reserved_id_is_refused() {
        let members = Roster::from_ids([ReplicaId(0), ReplicaId(1), ReplicaId::RESERVED]);
        assert_eq!(
            ClusterConfig::with_members(members, 1, 3),
            Err(ConfigError::ReservedReplicaId)
        );
        let message = ConfigError::ReservedReplicaId.to_string();
        assert!(message.contains("255"), "{message}");
    }

    #[test]
    fn every_other_id_is_admitted() {
        let members = Roster::from_ids([ReplicaId(0), ReplicaId(1), ReplicaId(254)]);
        assert!(ClusterConfig::with_members(members, 1, 3).is_ok());
    }
}

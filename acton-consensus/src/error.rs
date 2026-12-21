use core::fmt;

use crate::id::ReplicaId;
use crate::roster::Roster;

/// An invalid membership or timing policy.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigError {
    TooFewReplicas { replicas: usize },
    EvenReplicas { replicas: usize },
    ReservedReplicaId,
    ZeroHeartbeat,
    ZeroTimeout,
    TimeoutNotAfterHeartbeat { heartbeat: u32, timeout: u32 },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFewReplicas { replicas } => {
                write!(f, "need at least 3 replicas, got {replicas}")
            }
            Self::EvenReplicas { replicas } => {
                write!(f, "replica count must be odd (N = 2f+1), got {replicas}")
            }
            Self::ReservedReplicaId => {
                write!(f, "replica id {} is reserved", ReplicaId::RESERVED.0)
            }
            Self::ZeroHeartbeat => f.write_str("heartbeat_pulses must be non-zero"),
            Self::ZeroTimeout => f.write_str("primary_timeout_pulses must be non-zero"),
            Self::TimeoutNotAfterHeartbeat { heartbeat, timeout } => {
                write!(
                    f,
                    "primary_timeout_pulses ({timeout}) must exceed heartbeat_pulses ({heartbeat})"
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// A local transition rejected before changing the replica.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReplicaError {
    UnknownReplica {
        id: ReplicaId,
    },
    GenerationRegression {
        current: u64,
        requested: u64,
    },
    InvalidTrim {
        base: u64,
        boundary: u64,
        committed: u64,
    },
    InvalidLog,
    InvalidView {
        view: u64,
        last_normal_view: u64,
    },
    ViewExhausted,
}

impl fmt::Display for ReplicaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownReplica { id } => write!(f, "replica {id} is outside the cluster"),
            Self::GenerationRegression { current, requested } => {
                write!(
                    f,
                    "generation {requested} precedes current generation {current}"
                )
            }
            Self::InvalidTrim {
                base,
                boundary,
                committed,
            } => {
                write!(
                    f,
                    "trim boundary {boundary} lies outside {base}..={committed}"
                )
            }
            Self::InvalidLog => f.write_str("inconsistent log positions or commit point"),
            Self::InvalidView {
                view,
                last_normal_view,
            } => {
                write!(
                    f,
                    "last normal view {last_normal_view} exceeds current view {view}"
                )
            }
            Self::ViewExhausted => f.write_str("the view number space is exhausted"),
        }
    }
}

impl std::error::Error for ReplicaError {}

/// A proposal could not be appended to the local log.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProposeError {
    NotPrimary,
    NotNormal,
    LogExhausted,
}

impl fmt::Display for ProposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPrimary => f.write_str("only the primary may propose"),
            Self::NotNormal => f.write_str("cannot propose outside normal operation"),
            Self::LogExhausted => f.write_str("the operation number space is exhausted"),
        }
    }
}

impl std::error::Error for ProposeError {}

/// A primary could not start the requested leadership transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StepDownError {
    NotPrimary {
        primary: ReplicaId,
    },
    NotNormal,
    UnknownReplica {
        successor: ReplicaId,
        members: Roster,
    },
    SelfSuccessor,
    ViewExhausted,
}

impl fmt::Display for StepDownError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPrimary { primary } => {
                write!(f, "only the primary ({primary}) may step down")
            }
            Self::NotNormal => f.write_str("cannot step down outside normal operation"),
            Self::UnknownReplica { successor, members } => {
                let roster = members
                    .iter()
                    .map(|member| member.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    f,
                    "replica {successor} is missing from the roster ({roster})"
                )
            }
            Self::SelfSuccessor => f.write_str("a primary cannot hand off to itself"),
            Self::ViewExhausted => f.write_str("the view number space is exhausted"),
        }
    }
}

impl std::error::Error for StepDownError {}

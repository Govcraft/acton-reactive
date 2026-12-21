use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{ClusterConfig, ReplicaId, StateRoot};

/// A message between replicas. Authenticate the sender and bound payload sizes
/// before decoding and dispatching a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message<O> {
    /// Replicate one operation and piggyback the latest commit point.
    Prepare {
        view: u64,
        op_number: u64,
        op: O,
        commit_number: u64,
    },
    /// Replicate a contiguous sequence with one cumulative acknowledgement.
    PrepareBatch {
        view: u64,
        first_op_number: u64,
        ops: Vec<O>,
        commit_number: u64,
    },
    /// Acknowledge every operation through the given position in the view.
    PrepareOk { view: u64, op_number: u64 },
    /// Announce the primary's committed prefix, including idle heartbeats.
    Commit { view: u64, commit_number: u64 },
    /// Request a round of view change voting.
    StartViewChange { view: u64 },
    /// Submit a voting replica's retained log to the designated primary.
    DoViewChange {
        view: u64,
        log_start: u64,
        log: Vec<(u64, O)>,
        last_normal_view: u64,
        op_number: u64,
        commit_number: u64,
    },
    /// Install the log selected by a new primary from its quorum.
    StartView {
        view: u64,
        log_start: u64,
        log: Vec<(u64, O)>,
        op_number: u64,
        commit_number: u64,
    },
    /// Request recovery information with a fresh nonce for this attempt.
    Recovery { nonce: u64 },
    /// Report the current view. Only the primary includes the log and positions.
    RecoveryResponse {
        view: u64,
        nonce: u64,
        log_start: Option<u64>,
        log: Option<Vec<(u64, O)>>,
        op_number: Option<u64>,
        commit_number: Option<u64>,
    },
    /// Request the operations following the specified position.
    GetState { view: u64, op_number: u64 },
    /// Fill a missing suffix from the primary's retained log.
    NewState {
        view: u64,
        log_suffix: Vec<(u64, O)>,
        op_number: u64,
        commit_number: u64,
    },
    /// Restore a snapshot and its retained suffix. The host verifies the digest.
    NewStateSnapshot {
        view: u64,
        snapshot: Arc<[u8]>,
        state_root: StateRoot,
        boundary: u64,
        log_suffix: Arc<[(u64, O)]>,
        op_number: u64,
        commit_number: u64,
    },
}

impl<O> Message<O> {
    /// Stable name for diagnostics and metrics.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Prepare { .. } => "prepare",
            Self::PrepareBatch { .. } => "prepare_batch",
            Self::PrepareOk { .. } => "prepare_ok",
            Self::Commit { .. } => "commit",
            Self::StartViewChange { .. } => "start_view_change",
            Self::DoViewChange { .. } => "do_view_change",
            Self::StartView { .. } => "start_view",
            Self::Recovery { .. } => "recovery",
            Self::RecoveryResponse { .. } => "recovery_response",
            Self::GetState { .. } => "get_state",
            Self::NewState { .. } => "new_state",
            Self::NewStateSnapshot { .. } => "new_state_snapshot",
        }
    }

    /// The view for which this message can demonstrate primary liveness.
    /// The host must also check the authenticated sender and generation.
    #[must_use]
    pub const fn liveness_view(&self) -> Option<u64> {
        match self {
            Self::Prepare { view, .. }
            | Self::PrepareBatch { view, .. }
            | Self::Commit { view, .. } => Some(*view),
            Self::PrepareOk { .. }
            | Self::StartViewChange { .. }
            | Self::DoViewChange { .. }
            | Self::StartView { .. }
            | Self::Recovery { .. }
            | Self::RecoveryResponse { .. }
            | Self::GetState { .. }
            | Self::NewState { .. }
            | Self::NewStateSnapshot { .. } => None,
        }
    }

    /// Check membership, sender role and position consistency before admission.
    ///
    /// The host must authenticate the sender and verify snapshot bytes separately.
    #[must_use]
    pub fn valid_from(&self, from: ReplicaId, config: &ClusterConfig) -> bool {
        if !config.is_member(from) {
            return false;
        }
        let primary = |view| config.primary_for(view) == from;
        match self {
            Self::Prepare {
                view,
                op_number,
                commit_number,
                ..
            } => primary(*view) && *op_number > 0 && commit_number <= op_number,
            Self::PrepareBatch {
                view,
                first_op_number,
                ops,
                commit_number,
            } => {
                primary(*view)
                    && batch_end(*first_op_number, ops.len())
                        .is_some_and(|end| *commit_number <= end)
            }
            Self::PrepareOk { view, op_number } => !primary(*view) && *op_number > 0,
            Self::Commit { view, .. } => primary(*view),
            Self::StartViewChange { .. } | Self::Recovery { .. } | Self::GetState { .. } => true,
            Self::DoViewChange {
                view,
                log_start,
                log,
                last_normal_view,
                op_number,
                commit_number,
            } => last_normal_view <= view && valid_log(*log_start, log, *op_number, *commit_number),
            Self::StartView {
                view,
                log_start,
                log,
                op_number,
                commit_number,
            } => primary(*view) && valid_log(*log_start, log, *op_number, *commit_number),
            Self::RecoveryResponse {
                view,
                log_start,
                log,
                op_number,
                commit_number,
                ..
            } => match (log_start, log, op_number, commit_number) {
                (Some(base), Some(log), Some(end), Some(commit)) => {
                    primary(*view) && valid_log(*base, log, *end, *commit)
                }
                (None, None, None, None) => !primary(*view),
                _ => false,
            },
            Self::NewState {
                view,
                log_suffix,
                op_number,
                commit_number,
            } => {
                primary(*view)
                    && commit_number <= op_number
                    && suffix_start(*op_number, log_suffix.len())
                        .is_some_and(|base| log_head(base, log_suffix) == Some(*op_number))
            }
            Self::NewStateSnapshot {
                view,
                boundary,
                log_suffix,
                op_number,
                commit_number,
                ..
            } => primary(*view) && valid_log(*boundary, log_suffix, *op_number, *commit_number),
        }
    }
}

pub fn batch_end(first: u64, len: usize) -> Option<u64> {
    let offset = u64::try_from(len).ok()?.checked_sub(1)?;
    (first > 0).then_some(first)?.checked_add(offset)
}

pub fn suffix_start(head: u64, len: usize) -> Option<u64> {
    head.checked_sub(u64::try_from(len).ok()?)
}

pub fn log_head<O>(base: u64, log: &[(u64, O)]) -> Option<u64> {
    log.iter().try_fold(base, |previous, (number, _)| {
        previous.checked_add(1).filter(|next| next == number)
    })
}

fn valid_log<O>(base: u64, log: &[(u64, O)], head: u64, committed: u64) -> bool {
    (base..=head).contains(&committed) && log_head(base, log) == Some(head)
}

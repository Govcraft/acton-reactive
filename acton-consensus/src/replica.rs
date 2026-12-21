use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::config::ClusterConfig;
use crate::effect::{Effect, Effects};
use crate::error::{ProposeError, ReplicaError, StepDownError};
use crate::id::ReplicaId;
use crate::message::{batch_end, log_head, suffix_start, Message};

const MAX_TRACKED_VIEWS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StateRequest {
    view: u64,
    op_number: u64,
    pulses_left: u32,
}

#[derive(Debug)]
struct ServedSuffix<O> {
    base: u64,
    op_number: u64,
    log_epoch: u64,
    ops: Arc<[(u64, O)]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Normal,
    ViewChange,
    Recovering,
}

#[derive(Clone, Debug)]
struct DvcEntry<O> {
    log_start: u64,
    log: Vec<(u64, O)>,
    last_normal_view: u64,
    op_number: u64,
    commit_number: u64,
}

#[derive(Clone, Debug)]
struct RecoveryEntry<O> {
    view: u64,
    log_start: Option<u64>,
    log: Option<Vec<(u64, O)>>,
    commit_number: Option<u64>,
}

// Minimum positions attested by the primary of a recovery quorum. A delayed
// snapshot from before that response cannot complete the recovery.
#[derive(Clone, Copy, Debug)]
struct RecoverySnapshot {
    boundary: u64,
    head: u64,
    committed: u64,
}

impl RecoverySnapshot {
    const fn accepts(self, boundary: u64, head: u64, committed: u64) -> bool {
        boundary >= self.boundary && head >= self.head && committed >= self.committed
    }
}

/// A single deterministic replica of an ordered operation log.
///
/// Operations have absolute, one-based positions. The snapshot covers the
/// prefix through the base, and the retained log starts immediately after it.
/// A commit point always lies between the base and the log head, inclusive.
#[derive(Debug)]
pub struct Replica<O> {
    config: ClusterConfig,
    id: ReplicaId,
    status: Status,
    view: u64,
    base: u64,
    log: Vec<(u64, O)>,
    log_epoch: u64,
    commit_number: u64,
    last_normal_view: u64,
    // Each vote acknowledges a prefix. Keep at most one watermark per peer.
    prepare_ok: BTreeMap<ReplicaId, u64>,
    start_view_change: BTreeMap<u64, BTreeSet<ReplicaId>>,
    do_view_change_sent: BTreeSet<u64>,
    do_view_change: BTreeMap<u64, BTreeMap<ReplicaId, DvcEntry<O>>>,
    recovery_nonce: Option<u64>,
    recovery_snapshot: Option<RecoverySnapshot>,
    recovery_responses: BTreeMap<ReplicaId, RecoveryEntry<O>>,
    idle_pulses: u32,
    failed_view_changes: u32,
    normal_pulses: u32,
    normal_since_commit: u64,
    adopt_cooldown: u32,
    generation: u64,
    peer_generation: BTreeMap<ReplicaId, u64>,
    state_request: Option<StateRequest>,
    served_suffix: Option<ServedSuffix<O>>,
}

impl<O> Replica<O>
where
    O: Clone + PartialEq,
{
    /// Bootstrap a member of a new cluster at view zero.
    pub fn new(config: ClusterConfig, id: ReplicaId) -> Result<Self, ReplicaError> {
        if !config.is_member(id) {
            return Err(ReplicaError::UnknownReplica { id });
        }
        Ok(Self {
            config,
            id,
            status: Status::Normal,
            view: 0,
            base: 0,
            log: Vec::new(),
            log_epoch: 0,
            commit_number: 0,
            last_normal_view: 0,
            prepare_ok: BTreeMap::new(),
            start_view_change: BTreeMap::new(),
            do_view_change_sent: BTreeSet::new(),
            do_view_change: BTreeMap::new(),
            recovery_nonce: None,
            recovery_snapshot: None,
            recovery_responses: BTreeMap::new(),
            idle_pulses: 0,
            failed_view_changes: 0,
            normal_pulses: 0,
            normal_since_commit: 0,
            adopt_cooldown: 0,
            generation: 0,
            peer_generation: BTreeMap::new(),
            state_request: None,
            served_suffix: None,
        })
    }

    /// Current incarnation used by the host to tag outbound traffic.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Set the locally persisted incarnation used to tag outgoing messages.
    /// The host must increment this value durably before each restart.
    pub const fn set_generation(&mut self, generation: u64) -> Result<(), ReplicaError> {
        if generation < self.generation {
            return Err(ReplicaError::GenerationRegression {
                current: self.generation,
                requested: generation,
            });
        }
        self.generation = generation;
        Ok(())
    }

    /// Discard a committed prefix after durably storing its snapshot.
    pub fn trim_to(&mut self, boundary: u64) -> Result<(), ReplicaError> {
        if !(self.base..=self.commit_number).contains(&boundary) {
            return Err(ReplicaError::InvalidTrim {
                base: self.base,
                boundary,
                committed: self.commit_number,
            });
        }
        let count = usize::try_from(boundary - self.base).map_err(|_| ReplicaError::InvalidLog)?;
        if count != 0 {
            self.log.drain(..count);
            self.base = boundary;
            self.served_suffix = None;
        }
        Ok(())
    }

    /// Local member identity.
    #[must_use]
    pub const fn id(&self) -> ReplicaId {
        self.id
    }

    /// Current view, including any view change in progress.
    #[must_use]
    pub const fn view(&self) -> u64 {
        self.view
    }

    /// Highest operation known to be committed.
    #[must_use]
    pub const fn commit_number(&self) -> u64 {
        self.commit_number
    }

    /// Last retained operation number, or the snapshot boundary if empty.
    #[must_use]
    pub fn op_number(&self) -> u64 {
        self.log.last().map_or(self.base, |(number, _)| *number)
    }

    /// Last operation covered by the local snapshot. Zero means no snapshot.
    #[must_use]
    pub const fn base(&self) -> u64 {
        self.base
    }

    /// Whether this member is the designated primary in the current view.
    #[must_use]
    pub fn is_primary(&self) -> bool {
        self.config.primary_for(self.view) == self.id
    }

    /// Whether this member has installed the current view.
    #[must_use]
    pub fn is_normal(&self) -> bool {
        self.status == Status::Normal
    }

    /// Whether this member is awaiting a recovery quorum or its snapshot.
    #[must_use]
    pub fn is_recovering(&self) -> bool {
        self.status == Status::Recovering
    }

    /// Retained operations in order, including any uncommitted tail.
    #[must_use]
    pub fn log(&self) -> &[(u64, O)] {
        &self.log
    }

    /// Changes on local log replacement or truncation. Appends and trims preserve it.
    #[must_use]
    pub const fn log_epoch(&self) -> u64 {
        self.log_epoch
    }

    /// Most recent view in which this member operated normally.
    #[must_use]
    pub const fn last_normal_view(&self) -> u64 {
        self.last_normal_view
    }

    /// Number of peers with a recorded acknowledgement watermark, including self.
    #[must_use]
    pub fn tallied_ops(&self) -> usize {
        self.prepare_ok.len()
    }

    /// Cumulative votes for operations above the local commit point.
    #[must_use]
    pub fn acked_through(&self) -> BTreeMap<ReplicaId, u64> {
        self.prepare_ok
            .iter()
            .filter(|(_, through)| **through > self.commit_number)
            .map(|(id, through)| (*id, *through))
            .collect()
    }

    /// Pulses since the last local heartbeat or observed primary activity.
    #[must_use]
    pub const fn idle_pulses(&self) -> u32 {
        self.idle_pulses
    }

    /// Remaining delay before another peer can interrupt normal operation.
    #[must_use]
    pub const fn adopt_cooldown(&self) -> u32 {
        self.adopt_cooldown
    }

    /// View change attempts since the last period of stable progress.
    #[must_use]
    pub const fn failed_view_changes(&self) -> u32 {
        self.failed_view_changes
    }

    /// Effective timeout, including any backoff for repeated view changes.
    #[must_use]
    pub const fn view_change_timeout_pulses(&self) -> u32 {
        if matches!(self.status, Status::ViewChange) {
            self.backed_off_timeout_pulses()
        } else {
            self.config.primary_timeout_pulses()
        }
    }

    const fn backed_off_timeout_pulses(&self) -> u32 {
        let shift = if self.failed_view_changes < u32::BITS - 1 {
            self.failed_view_changes
        } else {
            u32::BITS - 1
        };
        let doubled = self
            .config
            .primary_timeout_pulses()
            .saturating_mul(1 << shift);
        let cap = self.config.view_change_timeout_cap_pulses();
        if doubled < cap {
            doubled
        } else {
            cap
        }
    }

    const fn settle_backoff(&mut self) {
        if !matches!(self.status, Status::Normal) || self.failed_view_changes == 0 {
            return;
        }
        self.normal_pulses = self.normal_pulses.saturating_add(1);
        if self.commit_number > self.normal_since_commit
            || self.normal_pulses >= self.config.view_change_timeout_cap_pulses()
        {
            self.failed_view_changes = 0;
        }
    }

    /// Number of distinct views with incoming votes retained.
    #[must_use]
    pub fn tracked_views(&self) -> usize {
        self.start_view_change
            .keys()
            .chain(self.do_view_change.keys())
            .collect::<BTreeSet<_>>()
            .len()
    }

    /// Recover a log for which only the snapshot boundary is known committed.
    pub fn cold_start_clean(
        config: ClusterConfig,
        id: ReplicaId,
        view: u64,
        base: u64,
        log: Vec<(u64, O)>,
        last_normal_view: u64,
    ) -> Result<(Self, Effects<O>), ReplicaError> {
        Self::cold_start_committed(config, id, view, base, log, last_normal_view, base)
    }

    /// Recover the persisted commit point before initiating a fresh view.
    /// Restore the application state through that commit before sending effects.
    pub fn cold_start_committed(
        config: ClusterConfig,
        id: ReplicaId,
        view: u64,
        base: u64,
        log: Vec<(u64, O)>,
        last_normal_view: u64,
        commit_number: u64,
    ) -> Result<(Self, Effects<O>), ReplicaError> {
        let mut replica = Self::new(config, id)?;
        if last_normal_view > view {
            return Err(ReplicaError::InvalidView {
                view,
                last_normal_view,
            });
        }
        let next = view.checked_add(1).ok_or(ReplicaError::ViewExhausted)?;
        let end = log_head(base, &log).ok_or(ReplicaError::InvalidLog)?;
        if !(base..=end).contains(&commit_number) {
            return Err(ReplicaError::InvalidLog);
        }
        replica.base = base;
        replica.commit_number = commit_number;
        replica.log = log;
        replica.log_epoch = 1;
        replica.last_normal_view = last_normal_view;
        let effects = replica.begin_view_change(next);
        Ok((replica, effects))
    }

    /// Recover with no trusted local state. Use a fresh nonce for each attempt.
    pub fn cold_start_corrupt(
        config: ClusterConfig,
        id: ReplicaId,
        nonce: u64,
    ) -> Result<(Self, Effects<O>), ReplicaError> {
        let mut replica = Self::new(config, id)?;
        let effects = replica.crash_recover(nonce);
        Ok((replica, effects))
    }

    /// Designated primary of the current view.
    #[must_use]
    pub fn primary(&self) -> ReplicaId {
        self.config.primary_for(self.view)
    }

    fn op_at(&self, op_number: u64) -> Option<&O> {
        let index = usize::try_from(op_number.checked_sub(self.base)?.checked_sub(1)?).ok()?;
        self.log.get(index).map(|(_, op)| op)
    }

    /// Append at the primary. Commit requires a quorum of acknowledgements.
    pub fn propose(&mut self, op: O) -> Result<Effects<O>, ProposeError> {
        if self.status != Status::Normal {
            return Err(ProposeError::NotNormal);
        }
        if !self.is_primary() {
            return Err(ProposeError::NotPrimary);
        }
        let op_number = self
            .op_number()
            .checked_add(1)
            .ok_or(ProposeError::LogExhausted)?;
        self.log.push((op_number, op.clone()));
        self.prepare_ok.insert(self.id, op_number);
        self.idle_pulses = 0;
        Ok(vec![Effect::Broadcast {
            message: Message::Prepare {
                view: self.view,
                op_number,
                op,
                commit_number: self.commit_number,
            },
        }])
    }

    /// Initiate a view change, optionally targeting a specific successor.
    pub fn step_down(&mut self, successor: Option<ReplicaId>) -> Result<Effects<O>, StepDownError> {
        if self.status != Status::Normal {
            return Err(StepDownError::NotNormal);
        }
        if !self.is_primary() {
            return Err(StepDownError::NotPrimary {
                primary: self.primary(),
            });
        }
        let view = match successor {
            None => self
                .view
                .checked_add(1)
                .ok_or(StepDownError::ViewExhausted)?,
            Some(successor) => {
                if !self.config.is_member(successor) {
                    return Err(StepDownError::UnknownReplica {
                        successor,
                        members: self.config.roster(),
                    });
                }
                if successor == self.id {
                    return Err(StepDownError::SelfSuccessor);
                }
                self.config
                    .next_view_for(self.view, successor)
                    .ok_or(StepDownError::ViewExhausted)?
            }
        };
        Ok(self.begin_view_change(view))
    }

    /// Deliver a generation-zero message, useful for fresh clusters.
    #[must_use]
    pub fn on_message(&mut self, from: ReplicaId, message: Message<O>) -> Effects<O> {
        self.on_message_from(from, 0, message)
    }

    /// Deliver a message from an authenticated peer. After observing a higher
    /// generation, discard earlier incarnations of that sender.
    #[must_use]
    pub fn on_message_from(
        &mut self,
        from: ReplicaId,
        generation: u64,
        message: Message<O>,
    ) -> Effects<O> {
        if from == self.id || !self.config.is_member(from) {
            return Vec::new();
        }
        let seen = self.peer_generation.get(&from).copied().unwrap_or(0);
        if generation < seen || !message.valid_from(from, &self.config) {
            return Vec::new();
        }
        if generation > seen {
            self.peer_generation.insert(from, generation);
        }
        self.dispatch(from, message)
    }

    fn dispatch(&mut self, from: ReplicaId, message: Message<O>) -> Effects<O> {
        match message {
            Message::Prepare {
                view,
                op_number,
                op,
                commit_number,
            } => self.on_prepare(from, view, op_number, std::iter::once(op), commit_number),
            Message::PrepareBatch {
                view,
                first_op_number,
                ops,
                commit_number,
            } => self.on_prepare(from, view, first_op_number, ops.into_iter(), commit_number),
            Message::PrepareOk { view, op_number } => self.on_prepare_ok(from, view, op_number),
            Message::Commit {
                view,
                commit_number,
            } => self.on_commit(from, view, commit_number),
            Message::StartViewChange { view } => self.on_start_view_change(from, view),
            Message::DoViewChange {
                view,
                log_start,
                log,
                last_normal_view,
                op_number,
                commit_number,
            } => self.on_do_view_change(
                from,
                view,
                DvcEntry {
                    log_start,
                    log,
                    last_normal_view,
                    op_number,
                    commit_number,
                },
            ),
            Message::StartView {
                view,
                log_start,
                log,
                op_number,
                commit_number,
            } => self.on_start_view(from, view, log_start, log, op_number, commit_number),
            Message::Recovery { nonce } => self.on_recovery(from, nonce),
            Message::RecoveryResponse {
                view,
                nonce,
                log_start,
                log,
                op_number: _,
                commit_number,
            } => self.on_recovery_response(
                from,
                nonce,
                RecoveryEntry {
                    view,
                    log_start,
                    log,
                    commit_number,
                },
            ),
            Message::GetState { view, op_number } => self.on_get_state(from, view, op_number),
            Message::NewState {
                view,
                log_suffix,
                op_number,
                commit_number,
            } => self.on_new_state(view, log_suffix, op_number, commit_number),
            Message::NewStateSnapshot {
                view,
                snapshot,
                state_root: _,
                boundary,
                log_suffix,
                op_number,
                commit_number,
            } => self.on_new_state_snapshot(
                view,
                snapshot,
                boundary,
                &log_suffix,
                op_number,
                commit_number,
            ),
        }
    }

    /// Advance the logical clock once and process timeouts.
    #[must_use]
    pub fn on_pulse(&mut self) -> Effects<O> {
        self.pulse(None)
    }

    /// Advance once using host-observed primary silence in pulses for a normal backup.
    #[must_use]
    pub fn on_pulse_heard(&mut self, silence_pulses: u32) -> Effects<O> {
        self.pulse(Some(silence_pulses))
    }

    fn pulse(&mut self, heard: Option<u32>) -> Effects<O> {
        self.adopt_cooldown = self.adopt_cooldown.saturating_sub(1);
        self.decay_state_request();
        self.settle_backoff();
        match self.status {
            Status::Recovering => {
                self.idle_pulses = self.idle_pulses.saturating_add(1);
                if self.idle_pulses >= self.config.primary_timeout_pulses() {
                    self.idle_pulses = 0;
                    if let Some(nonce) = self.recovery_nonce {
                        return vec![Effect::Broadcast {
                            message: Message::Recovery { nonce },
                        }];
                    }
                }
                Vec::new()
            }
            Status::Normal if self.is_primary() => {
                self.idle_pulses = self.idle_pulses.saturating_add(1);
                if self.idle_pulses >= self.config.heartbeat_pulses() {
                    self.idle_pulses = 0;

                    // Retransmit the oldest pending operation until a quorum acknowledges it.
                    let pending = self
                        .commit_number
                        .checked_add(1)
                        .and_then(|number| self.op_at(number).map(|op| (number, op)));
                    let message = match pending {
                        Some((op_number, op)) => Message::Prepare {
                            view: self.view,
                            op_number,
                            op: op.clone(),
                            commit_number: self.commit_number,
                        },
                        None => Message::Commit {
                            view: self.view,
                            commit_number: self.commit_number,
                        },
                    };
                    vec![Effect::Broadcast { message }]
                } else {
                    Vec::new()
                }
            }
            Status::Normal | Status::ViewChange => {
                self.idle_pulses = match (self.status, heard) {
                    (Status::Normal, Some(silence)) => silence,
                    _ => self.idle_pulses.saturating_add(1),
                };
                if self.idle_pulses >= self.view_change_timeout_pulses() {
                    self.view
                        .checked_add(1)
                        .map_or_else(Vec::new, |view| self.begin_view_change(view))
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// Discard untrusted state and solicit a quorum with a fresh recovery nonce.
    #[must_use]
    pub fn crash_recover(&mut self, nonce: u64) -> Effects<O> {
        self.status = Status::Recovering;
        self.view = 0;
        self.base = 0;
        self.log.clear();
        self.log_replaced();
        self.commit_number = 0;
        self.last_normal_view = 0;
        self.prepare_ok.clear();
        self.start_view_change.clear();
        self.do_view_change_sent.clear();
        self.do_view_change.clear();
        self.recovery_nonce = Some(nonce);
        self.recovery_snapshot = None;
        self.recovery_responses.clear();
        self.idle_pulses = 0;
        self.failed_view_changes = 0;
        self.normal_pulses = 0;
        self.normal_since_commit = 0;

        self.adopt_cooldown = 0;
        self.state_request = None;
        vec![Effect::Broadcast {
            message: Message::Recovery { nonce },
        }]
    }

    fn log_replaced(&mut self) {
        self.log_epoch = self.log_epoch.wrapping_add(1);
        self.served_suffix = None;
    }

    // A run can overlap a retransmission. Only append a contiguous extension,
    // and never vote for a second value at the same position in one view.
    fn on_prepare(
        &mut self,
        from: ReplicaId,
        view: u64,
        first: u64,
        ops: impl ExactSizeIterator<Item = O>,
        commit_number: u64,
    ) -> Effects<O> {
        let Some(last) = batch_end(first, ops.len()) else {
            return Vec::new();
        };
        if self.status == Status::Recovering || view < self.view {
            return Vec::new();
        }
        if view > self.view || self.status == Status::ViewChange {
            return self.catch_up(view, from);
        }
        let head = self.op_number();
        if first > head.saturating_add(1) {
            return self.ask_state(from, self.view, self.op_number());
        }
        for (number, op) in (first..=last).zip(ops) {
            if number > head {
                self.log.push((number, op));
            } else if self.op_at(number).is_some_and(|held| *held != op) {
                return Vec::new();
            }
        }
        self.idle_pulses = 0;
        let mut effects = vec![Effect::Send {
            to: from,
            message: Message::PrepareOk {
                view,
                op_number: last,
            },
        }];
        self.advance_commit(commit_number, &mut effects);
        effects
    }

    fn on_prepare_ok(&mut self, from: ReplicaId, view: u64, op_number: u64) -> Effects<O> {
        if self.status != Status::Normal || view != self.view || !self.is_primary() {
            return Vec::new();
        }

        if op_number <= self.commit_number || op_number > self.op_number() {
            return Vec::new();
        }

        let acked_through = self.prepare_ok.entry(from).or_insert(0);
        *acked_through = (*acked_through).max(op_number);
        let mut effects = Vec::new();

        while self.commit_number < self.op_number() {
            let next = self.commit_number + 1;
            let acked = self
                .prepare_ok
                .values()
                .filter(|through| **through >= next)
                .count();
            if acked < self.config.quorum() {
                break;
            }
            self.commit_number = next;
            let op = self
                .op_at(next)
                .expect("committed op is in the log")
                .clone();
            effects.push(Effect::Committed {
                op_number: next,
                op,
            });
        }
        effects
    }

    fn on_commit(&mut self, from: ReplicaId, view: u64, commit_number: u64) -> Effects<O> {
        if self.status == Status::Recovering || view < self.view {
            return Vec::new();
        }
        if view > self.view || self.status == Status::ViewChange {
            return self.catch_up(view, from);
        }
        self.idle_pulses = 0;
        if commit_number > self.op_number() {
            return self.ask_state(from, self.view, self.op_number());
        }
        let mut effects = Vec::new();
        self.advance_commit(commit_number, &mut effects);
        effects
    }

    fn ask_state(&mut self, to: ReplicaId, view: u64, op_number: u64) -> Effects<O> {
        if self
            .state_request
            .is_some_and(|asked| asked.view == view && asked.op_number == op_number)
        {
            return Vec::new();
        }
        self.state_request = Some(StateRequest {
            view,
            op_number,
            pulses_left: self.config.primary_timeout_pulses(),
        });
        vec![Effect::Send {
            to,
            message: Message::GetState { view, op_number },
        }]
    }

    fn served_suffix(&mut self) -> Arc<[(u64, O)]> {
        let (base, op_number, log_epoch) = (self.base, self.op_number(), self.log_epoch);
        if let Some(served) = self.served_suffix.as_ref().filter(|served| {
            served.base == base && served.op_number == op_number && served.log_epoch == log_epoch
        }) {
            return Arc::clone(&served.ops);
        }
        let ops: Arc<[(u64, O)]> = Arc::from(self.log.as_slice());
        self.served_suffix = Some(ServedSuffix {
            base,
            op_number,
            log_epoch,
            ops: Arc::clone(&ops),
        });
        ops
    }

    const fn decay_state_request(&mut self) {
        if let Some(asked) = self.state_request.as_mut() {
            asked.pulses_left = asked.pulses_left.saturating_sub(1);
            if asked.pulses_left == 0 {
                self.state_request = None;
            }
        }
    }

    fn on_get_state(&mut self, from: ReplicaId, view: u64, op_number: u64) -> Effects<O> {
        if self.status != Status::Normal || view != self.view || !self.is_primary() {
            return Vec::new();
        }

        if op_number < self.base {
            return vec![Effect::SendSnapshot {
                to: from,
                view: self.view,
                boundary: self.base,
                log_suffix: self.served_suffix(),
                op_number: self.op_number(),
                commit_number: self.commit_number,
            }];
        }

        let start = usize::try_from(op_number.saturating_sub(self.base))
            .unwrap_or(usize::MAX)
            .min(self.log.len());
        let log_suffix = self.log[start..].to_vec();
        vec![Effect::Send {
            to: from,
            message: Message::NewState {
                view: self.view,
                log_suffix,
                op_number: self.op_number(),
                commit_number: self.commit_number,
            },
        }]
    }

    fn on_new_state(
        &mut self,
        view: u64,
        log_suffix: Vec<(u64, O)>,
        op_number: u64,
        commit_number: u64,
    ) -> Effects<O> {
        if self.status == Status::Recovering || view < self.view || op_number < self.commit_number {
            return Vec::new();
        }
        let Some(start) = suffix_start(op_number, log_suffix.len()) else {
            return Vec::new();
        };
        // The current primary may extend a known log. A new primary must
        // replace the entire uncommitted tail, even with an empty suffix.
        let current = self.status == Status::Normal && self.view == view;
        let keep = if current {
            self.op_number()
        } else {
            self.commit_number
        };
        if start > keep || !self.matches_prefix(&log_suffix, keep) {
            return Vec::new();
        }
        if !current && self.op_number() > keep {
            self.log.retain(|(number, _)| *number <= keep);
            self.log_replaced();
        }
        self.log
            .extend(log_suffix.into_iter().filter(|(number, _)| *number > keep));
        self.finish_transfer(view, commit_number, Vec::new())
    }

    fn on_new_state_snapshot(
        &mut self,
        view: u64,
        snapshot: Arc<[u8]>,
        boundary: u64,
        log_suffix: &[(u64, O)],
        op_number: u64,
        commit_number: u64,
    ) -> Effects<O> {
        if view < self.view || boundary <= self.commit_number {
            return Vec::new();
        }
        if self.status == Status::Recovering {
            if view != self.view
                || self
                    .recovery_responses
                    .values()
                    .any(|entry| entry.view > view)
                || !self
                    .recovery_snapshot
                    .is_some_and(|expected| expected.accepts(boundary, op_number, commit_number))
            {
                return Vec::new();
            }
            self.recovery_nonce = None;
            self.recovery_snapshot = None;
            self.recovery_responses.clear();
        }
        if self.status == Status::Normal
            && view == self.view
            && (op_number < self.op_number() || !self.matches_prefix(log_suffix, self.op_number()))
        {
            return Vec::new();
        }

        // Install the baseline before applying or acknowledging its suffix.
        self.base = boundary;
        self.log = log_suffix.to_vec();
        self.log_replaced();
        self.commit_number = boundary;
        self.finish_transfer(
            view,
            commit_number,
            vec![Effect::InstallSnapshot { snapshot, boundary }],
        )
    }

    fn matches_prefix(&self, entries: &[(u64, O)], through: u64) -> bool {
        entries
            .iter()
            .take_while(|(number, _)| *number <= through)
            .all(|(number, op)| *number <= self.base || self.op_at(*number) == Some(op))
    }

    fn finish_transfer(
        &mut self,
        view: u64,
        commit_number: u64,
        mut effects: Effects<O>,
    ) -> Effects<O> {
        self.view = view;
        self.idle_pulses = 0;
        self.prepare_ok.clear();
        self.clear_view_change_state();
        self.enter_normal(view);
        self.advance_commit(commit_number, &mut effects);
        self.ack_suffix(commit_number, &mut effects);
        effects
    }

    // The primary might still need votes for entries we know are committed.
    fn ack_suffix(&self, primary_commit: u64, effects: &mut Effects<O>) {
        if let Some(first) = primary_commit.max(self.base).checked_add(1) {
            for op_number in first..=self.op_number() {
                effects.push(Effect::Send {
                    to: self.primary(),
                    message: Message::PrepareOk {
                        view: self.view,
                        op_number,
                    },
                });
            }
        }
    }

    fn catch_up(&mut self, view: u64, from: ReplicaId) -> Effects<O> {
        self.view = view;
        self.status = Status::ViewChange;
        self.idle_pulses = 0;
        self.prepare_ok.clear();
        self.clear_view_change_state();
        self.ask_state(from, view, self.commit_number)
    }

    fn begin_view_change(&mut self, view: u64) -> Effects<O> {
        if matches!(self.status, Status::ViewChange)
            && self.do_view_change_sent.contains(&self.view)
        {
            self.failed_view_changes = self.failed_view_changes.saturating_add(1);
        }
        self.view = view;
        self.status = Status::ViewChange;
        self.idle_pulses = 0;
        self.start_view_change
            .entry(view)
            .or_default()
            .insert(self.id);

        self.prune_stale_view_state();
        let mut effects = vec![Effect::Broadcast {
            message: Message::StartViewChange { view },
        }];
        self.maybe_send_do_view_change(view, &mut effects);
        effects
    }

    fn prune_stale_view_state(&mut self) {
        let view = self.view;
        self.start_view_change.retain(|tracked, _| *tracked >= view);
        self.do_view_change.retain(|tracked, _| *tracked >= view);
        self.do_view_change_sent.retain(|tracked| *tracked >= view);
    }

    fn bound_tracked_views(&mut self) {
        let current = self.view;
        Self::evict_lowest_above(&mut self.start_view_change, current);
        Self::evict_lowest_above(&mut self.do_view_change, current);
        while self.do_view_change_sent.len() > MAX_TRACKED_VIEWS {
            let Some(victim) = self
                .do_view_change_sent
                .iter()
                .find(|view| **view > current)
                .copied()
            else {
                break;
            };
            self.do_view_change_sent.remove(&victim);
        }
    }

    fn evict_lowest_above<V>(map: &mut BTreeMap<u64, V>, current: u64) {
        while map.len() > MAX_TRACKED_VIEWS {
            let Some(victim) = map.keys().find(|view| **view > current).copied() else {
                break;
            };
            map.remove(&victim);
        }
    }

    const fn may_leave_normal(&self) -> bool {
        self.adopt_cooldown == 0
    }

    const fn charge_adopt_cooldown(&mut self) {
        self.adopt_cooldown = self.config.heartbeat_pulses();
    }

    const fn enter_normal(&mut self, view: u64) {
        self.state_request = None;
        self.status = Status::Normal;
        self.last_normal_view = view;
        self.normal_pulses = 0;
        self.normal_since_commit = self.commit_number;
    }

    fn on_start_view_change(&mut self, from: ReplicaId, view: u64) -> Effects<O> {
        if self.status == Status::Recovering || view < self.view {
            return Vec::new();
        }

        if view == self.view && self.status != Status::ViewChange {
            return Vec::new();
        }

        self.start_view_change.entry(view).or_default().insert(from);

        self.bound_tracked_views();
        let mut effects = Vec::new();
        if view > self.view {
            let leaving_normal = self.status == Status::Normal;
            if leaving_normal && !self.may_leave_normal() {
                return Vec::new();
            }
            effects = self.begin_view_change(view);
            if leaving_normal {
                self.charge_adopt_cooldown();
            }
        }
        self.maybe_send_do_view_change(view, &mut effects);
        effects
    }

    fn maybe_send_do_view_change(&mut self, view: u64, effects: &mut Effects<O>) {
        if self.do_view_change_sent.contains(&view) {
            return;
        }
        let count = self.start_view_change.get(&view).map_or(0, BTreeSet::len);
        if count < self.config.quorum() {
            return;
        }
        self.do_view_change_sent.insert(view);
        let entry = DvcEntry {
            log_start: self.base,
            log: self.log.clone(),
            last_normal_view: self.last_normal_view,
            op_number: self.op_number(),
            commit_number: self.commit_number,
        };
        let new_primary = self.config.primary_for(view);
        if new_primary == self.id {
            self.do_view_change
                .entry(view)
                .or_default()
                .insert(self.id, entry);
            self.maybe_start_view(view, effects);
        } else {
            effects.push(Effect::Send {
                to: new_primary,
                message: Message::DoViewChange {
                    view,
                    log_start: entry.log_start,
                    log: entry.log,
                    last_normal_view: entry.last_normal_view,
                    op_number: entry.op_number,
                    commit_number: entry.commit_number,
                },
            });
        }
    }

    fn on_do_view_change(&mut self, from: ReplicaId, view: u64, entry: DvcEntry<O>) -> Effects<O> {
        if self.status == Status::Recovering || view < self.view {
            return Vec::new();
        }
        if self.config.primary_for(view) != self.id {
            return Vec::new();
        }
        let mut effects = Vec::new();

        let leaving_normal = self.status == Status::Normal;
        if view > self.view && (!leaving_normal || self.may_leave_normal()) {
            effects = self.begin_view_change(view);
            if leaving_normal {
                self.charge_adopt_cooldown();
            }
        }
        self.do_view_change
            .entry(view)
            .or_default()
            .insert(from, entry);

        self.bound_tracked_views();
        self.maybe_start_view(view, &mut effects);
        effects
    }

    fn maybe_start_view(&mut self, view: u64, effects: &mut Effects<O>) {
        if self.config.primary_for(view) != self.id
            || self.status == Status::Normal && self.view == view
        {
            return;
        }
        let entries = match self.do_view_change.get(&view) {
            Some(entries) if entries.len() >= self.config.quorum() => entries,
            _ => return,
        };

        // A longer tail from an older normal view may have been superseded.
        let best = entries
            .values()
            .max_by_key(|entry| (entry.last_normal_view, entry.op_number))
            .expect("a quorum contains a log");
        let commit_number = entries
            .values()
            .map(|entry| entry.commit_number)
            .max()
            .unwrap_or(0)
            .max(self.commit_number);

        // A replica missing any of the selected snapshot's committed prefix
        // cannot safely lead. Leave this view to time out and rotate.
        if best.log_start > self.commit_number
            || best.op_number < commit_number
            || !self.matches_prefix(&best.log, self.commit_number)
        {
            return;
        }
        self.install_view(view, best.log_start, best.log.clone(), commit_number);
        self.prepare_ok.insert(self.id, self.op_number());

        effects.push(Effect::Broadcast {
            message: Message::StartView {
                view,
                log_start: self.base,
                log: self.log.clone(),
                op_number: self.op_number(),
                commit_number: self.commit_number,
            },
        });
        self.emit_committed_prefix(effects);
    }

    fn on_start_view(
        &mut self,
        from: ReplicaId,
        view: u64,
        log_start: u64,
        log: Vec<(u64, O)>,
        op_number: u64,
        commit_number: u64,
    ) -> Effects<O> {
        if self.status == Status::Recovering
            || view < self.view
            || (view == self.view && self.status == Status::Normal)
        {
            return Vec::new();
        }

        if log_start > self.commit_number {
            return self.catch_up(view, from);
        }
        if op_number < self.commit_number || !self.matches_prefix(&log, self.commit_number) {
            return Vec::new();
        }

        self.install_view(view, log_start, log, commit_number);
        let mut effects = Vec::new();
        self.emit_committed_prefix(&mut effects);
        self.ack_suffix(commit_number, &mut effects);
        effects
    }

    fn install_view(&mut self, view: u64, log_start: u64, log: Vec<(u64, O)>, commit_number: u64) {
        self.log.retain(|(number, _)| *number <= log_start);
        self.log
            .extend(log.into_iter().filter(|(number, _)| *number > self.base));
        self.log_replaced();
        // A quorum may omit the peer that saw the previous primary's last
        // commit. Preserve every commit we have already applied ourselves.
        self.commit_number = self.commit_number.max(commit_number);
        self.view = view;
        self.enter_normal(view);
        self.idle_pulses = 0;
        self.prepare_ok.clear();
        self.clear_view_change_state();
    }

    fn clear_view_change_state(&mut self) {
        self.start_view_change.clear();
        self.do_view_change.clear();
        self.do_view_change_sent.clear();
    }

    fn on_recovery(&self, from: ReplicaId, nonce: u64) -> Effects<O> {
        if self.status != Status::Normal {
            return Vec::new();
        }
        let is_primary = self.is_primary();
        vec![Effect::Send {
            to: from,
            message: Message::RecoveryResponse {
                view: self.view,
                nonce,
                log_start: is_primary.then_some(self.base),
                log: is_primary.then(|| self.log.clone()),
                op_number: is_primary.then(|| self.op_number()),
                commit_number: is_primary.then_some(self.commit_number),
            },
        }]
    }

    fn on_recovery_response(
        &mut self,
        from: ReplicaId,
        nonce: u64,
        entry: RecoveryEntry<O>,
    ) -> Effects<O> {
        if self.status != Status::Recovering
            || self.recovery_nonce != Some(nonce)
            || entry.view < self.view
        {
            return Vec::new();
        }
        if self
            .recovery_responses
            .get(&from)
            .is_some_and(|seen| seen.view > entry.view)
        {
            return Vec::new();
        }
        self.recovery_responses.insert(from, entry);
        if self.recovery_responses.len() < self.config.quorum() {
            return Vec::new();
        }
        let latest_view = self
            .recovery_responses
            .values()
            .map(|entry| entry.view)
            .max()
            .unwrap_or(0);
        let primary_of_latest = self.config.primary_for(latest_view);
        let Some(primary_entry) = self.recovery_responses.get_mut(&primary_of_latest) else {
            return Vec::new();
        };
        if primary_entry.view != latest_view {
            return Vec::new();
        }
        let (Some(log_start), Some(log), Some(commit_number)) = (
            primary_entry.log_start,
            primary_entry.log.take(),
            primary_entry.commit_number,
        ) else {
            return Vec::new();
        };

        let head = log.last().map_or(log_start, |(number, _)| *number);
        if self.recovery_snapshot.is_some_and(|expected| {
            commit_number < expected.committed
                || latest_view == self.view && !expected.accepts(log_start, head, commit_number)
        }) {
            return Vec::new();
        }
        self.recovery_responses.clear();
        self.idle_pulses = 0;
        self.view = latest_view;

        if log_start > 0 {
            // Keep the nonce and stay non-voting. If this request is lost,
            // the recovery timer will solicit a fresh quorum.
            self.recovery_snapshot = Some(RecoverySnapshot {
                boundary: log_start,
                head,
                committed: commit_number,
            });
            return self.ask_state(primary_of_latest, latest_view, self.op_number());
        }

        self.recovery_nonce = None;
        self.recovery_snapshot = None;
        self.log = log;
        self.log_replaced();
        self.commit_number = commit_number;
        self.enter_normal(latest_view);

        let mut effects = Vec::new();
        self.emit_committed_prefix(&mut effects);
        effects
    }

    fn advance_commit(&mut self, target: u64, effects: &mut Effects<O>) {
        let target = target.min(self.op_number());
        while self.commit_number < target {
            self.commit_number += 1;
            let number = self.commit_number;
            let op = self
                .op_at(number)
                .expect("committed op is in the log")
                .clone();
            effects.push(Effect::Committed {
                op_number: number,
                op,
            });
        }
    }

    fn emit_committed_prefix(&self, effects: &mut Effects<O>) {
        for number in (self.base..self.commit_number).map(|previous| previous + 1) {
            let op = self
                .op_at(number)
                .expect("committed op is in the log")
                .clone();
            effects.push(Effect::Committed {
                op_number: number,
                op,
            });
        }
    }
}

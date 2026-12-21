//! Exercise protocol boundaries with explicit message orderings.
use std::sync::Arc;

use acton_consensus::{
    ClusterConfig, Effect, Message, ProposeError, Replica, ReplicaError, ReplicaId, Roster,
    StepDownError,
};

const A: ReplicaId = ReplicaId(0);
const B: ReplicaId = ReplicaId(1);
const C: ReplicaId = ReplicaId(2);

fn config() -> ClusterConfig {
    ClusterConfig::new(3, 2, 5).unwrap()
}

fn replica(id: ReplicaId) -> Replica<u8> {
    Replica::new(config(), id).unwrap()
}

fn prepare(first: u64, ops: &[u8]) -> Message<u8> {
    Message::PrepareBatch {
        view: 0,
        first_op_number: first,
        ops: ops.to_vec(),
        commit_number: 0,
    }
}

const fn ack(op_number: u64) -> Message<u8> {
    Message::PrepareOk { view: 0, op_number }
}

fn checkpoint(boundary: u64) -> Message<u8> {
    Message::NewStateSnapshot {
        view: 0,
        snapshot: Arc::from([1, 2]),
        state_root: [0; 32],
        boundary,
        log_suffix: Arc::from([(boundary + 1, 3), (boundary + 2, 4)]),
        op_number: boundary + 2,
        commit_number: boundary + 1,
    }
}

#[test]
fn only_configured_members_have_votes_or_leadership() {
    let other = ReplicaId(42);
    assert!(matches!(
        Replica::<u8>::new(config(), other),
        Err(ReplicaError::UnknownReplica { .. })
    ));
    let mut primary = replica(A);
    primary.propose(1).unwrap();
    for sender in [A, other, ReplicaId::RESERVED] {
        assert_eq!(primary.on_message(sender, ack(1)), []);
    }
    assert_eq!(primary.commit_number(), 0);
    assert_eq!(primary.tallied_ops(), 1);
    assert_eq!(
        primary.step_down(Some(A)),
        Err(StepDownError::SelfSuccessor)
    );
    assert!(matches!(
        primary.step_down(Some(other)),
        Err(StepDownError::UnknownReplica { .. })
    ));
    assert_eq!(primary.view(), 0);
    let sparse = ClusterConfig::with_members(Roster::from_ids([B, other, C]), 1, 4).unwrap();
    assert_eq!(sparse.primary_for(0), B);
    assert_eq!(sparse.next_view_for(0, other), Some(2));
    assert_eq!(sparse.next_view_for(u64::MAX, C), None);
}

#[test]
fn future_and_duplicate_votes_cannot_commit_a_missing_position() {
    let mut primary = replica(A);
    for op_number in 1..=1000 {
        assert_eq!(primary.on_message(B, ack(op_number)), []);
    }
    assert_eq!(primary.tallied_ops(), 0);
    primary.propose(11).unwrap();
    primary.propose(22).unwrap();
    assert_eq!(
        primary.on_message(B, ack(1)),
        [Effect::Committed {
            op_number: 1,
            op: 11
        }]
    );
    assert_eq!(primary.on_message(B, ack(1)), []);
    assert_eq!(primary.commit_number(), 1);
    assert_eq!(
        primary.on_message(B, ack(2)),
        [Effect::Committed {
            op_number: 2,
            op: 22
        }]
    );
}

#[test]
fn overlapping_batches_acknowledge_a_single_contiguous_prefix() {
    let mut backup = replica(C);
    let _ = backup.on_message(A, prepare(1, &[1, 2]));
    assert_eq!(backup.on_message(A, prepare(2, &[9, 3])), []);
    assert_eq!(backup.op_number(), 2);
    let reply = backup.on_message(A, prepare(2, &[2, 3]));
    assert_eq!(
        reply,
        [Effect::Send {
            to: A,
            message: ack(3)
        }]
    );
    assert_eq!(backup.on_message(A, prepare(1, &[1, 2, 3])), reply);
    assert_eq!(backup.log(), &[(1, 1), (2, 2), (3, 3)]);

    let mut primary = replica(A);
    for op in 1..=3 {
        primary.propose(op).unwrap();
    }
    assert_eq!(primary.on_message(C, ack(3)).len(), 3);
    assert_eq!(primary.commit_number(), 3);
}

#[test]
fn invalid_packets_do_not_advance_the_generation_or_log() {
    let mut backup = replica(C);
    for malformed in [
        prepare(0, &[1]),
        prepare(1, &[]),
        prepare(u64::MAX, &[1, 2]),
        Message::Prepare {
            view: 0,
            op_number: 1,
            op: 1,
            commit_number: 2,
        },
        Message::NewState {
            view: 0,
            log_suffix: vec![(1, 1), (3, 3)],
            op_number: 3,
            commit_number: 3,
        },
        Message::NewStateSnapshot {
            view: 0,
            snapshot: Arc::from([0]),
            state_root: [0; 32],
            boundary: 5,
            log_suffix: Arc::from([]),
            op_number: 5,
            commit_number: 4,
        },
    ] {
        assert_eq!(backup.on_message_from(A, u64::MAX, malformed), []);
    }
    assert_eq!(backup.on_message(B, prepare(1, &[9])), []);
    assert_eq!(backup.op_number(), 0);
    assert_eq!(backup.on_message_from(A, 1, prepare(1, &[1])).len(), 1);
    assert_eq!(backup.on_message(A, prepare(2, &[2])), []);
    assert_eq!(backup.log(), &[(1, 1)]);
}

#[test]
fn local_and_peer_restart_generations_never_move_backwards() {
    let mut backup = replica(C);
    backup.set_generation(7).unwrap();
    backup.set_generation(7).unwrap();
    assert_eq!(
        backup.set_generation(6),
        Err(ReplicaError::GenerationRegression {
            current: 7,
            requested: 6
        })
    );
    assert_eq!(backup.generation(), 7);
    let _ = backup.on_message_from(A, 9, prepare(1, &[1]));
    assert_eq!(backup.on_message_from(A, 8, prepare(2, &[2])), []);
    let _ = backup.on_message_from(A, 9, prepare(2, &[2]));
    assert_eq!(backup.op_number(), 2);
    let _ = backup.on_message_from(B, 1, Message::StartViewChange { view: 1 });
    assert_eq!(backup.view(), 1);
}

#[test]
fn a_trim_is_atomic_and_cannot_cross_the_commit_point() {
    let mut primary = replica(A);
    for op in 1..=3 {
        primary.propose(op).unwrap();
    }
    let _ = primary.on_message(B, ack(2));
    primary.trim_to(1).unwrap();
    primary.trim_to(1).unwrap();
    for boundary in [0, 3, u64::MAX] {
        assert!(matches!(
            primary.trim_to(boundary),
            Err(ReplicaError::InvalidTrim { .. })
        ));
        assert_eq!(primary.base(), 1);
        assert_eq!(primary.log(), &[(2, 2), (3, 3)]);
    }
    assert_eq!(
        primary.on_message(B, ack(3)),
        [Effect::Committed {
            op_number: 3,
            op: 3
        }]
    );
}

#[test]
fn missing_state_requests_are_coalesced_and_rearmed_after_timeout() {
    let mut backup = replica(C);
    let trigger = prepare(3, &[3]);
    let request = backup.on_message(A, trigger.clone());
    assert_eq!(
        request,
        [Effect::Send {
            to: A,
            message: Message::GetState {
                view: 0,
                op_number: 0
            }
        }]
    );
    for _ in 1..config().primary_timeout_pulses() {
        let _ = backup.on_pulse_heard(0);
        assert_eq!(backup.on_message(A, trigger.clone()), []);
    }
    let _ = backup.on_pulse_heard(0);
    assert_eq!(backup.on_message(A, trigger), request);
}

#[test]
fn snapshot_installation_precedes_replay_and_votes() {
    let mut backup = replica(C);
    let _ = backup.on_message_from(A, 5, prepare(1, &[1]));
    assert_eq!(backup.on_message_from(A, 4, checkpoint(2)), []);
    let effects = backup.on_message_from(A, 6, checkpoint(2));
    assert_eq!(
        effects,
        [
            Effect::InstallSnapshot {
                snapshot: Arc::from([1, 2]),
                boundary: 2
            },
            Effect::Committed {
                op_number: 3,
                op: 3
            },
            Effect::Send {
                to: A,
                message: ack(4)
            },
        ]
    );
    assert_eq!(backup.on_message_from(A, 6, checkpoint(2)), []);
    assert_eq!(backup.base(), 2);
    assert_eq!(backup.commit_number(), 3);
}

#[test]
fn simultaneous_snapshot_requests_share_the_retained_suffix() {
    let mut primary = replica(A);
    for op in 1..=3 {
        primary.propose(op).unwrap();
    }
    let _ = primary.on_message(B, ack(3));
    primary.trim_to(2).unwrap();
    let mut fetch = |id| {
        let effects = primary.on_message(
            id,
            Message::GetState {
                view: 0,
                op_number: 0,
            },
        );
        let [Effect::SendSnapshot {
            to,
            boundary: 2,
            log_suffix,
            ..
        }] = &effects[..]
        else {
            panic!("expected one targeted snapshot");
        };
        assert_eq!(*to, id);
        Arc::clone(log_suffix)
    };
    let first = fetch(B);
    let second = fetch(C);
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(&*first, &[(3, 3)]);
}

#[test]
fn a_clean_restart_cannot_publish_an_invalid_log_or_view() {
    let restart = |base, log, committed| {
        Replica::<u8>::cold_start_committed(config(), C, 3, base, log, 2, committed)
    };
    for invalid in [
        restart(2, vec![(4, 4)], 2),
        restart(2, vec![(3, 3)], 1),
        restart(2, vec![(3, 3)], 4),
        restart(u64::MAX, vec![(0, 0)], u64::MAX),
    ] {
        assert!(matches!(invalid, Err(ReplicaError::InvalidLog)));
    }
    assert!(matches!(
        Replica::<u8>::cold_start_clean(config(), C, 3, 0, vec![], 4),
        Err(ReplicaError::InvalidView { .. })
    ));
    assert!(matches!(
        Replica::<u8>::cold_start_clean(config(), C, u64::MAX, 0, vec![], 0),
        Err(ReplicaError::ViewExhausted)
    ));
}

#[test]
fn the_first_vote_after_restart_includes_the_durable_commit() {
    let log = vec![(3, 3), (4, 4)];
    let (mut backup, initial) =
        Replica::cold_start_committed(config(), C, 0, 2, log.clone(), 0, 3).unwrap();
    assert_eq!(
        initial,
        [Effect::Broadcast {
            message: Message::StartViewChange { view: 1 }
        }]
    );
    assert_eq!(backup.commit_number(), 3);
    assert_eq!(backup.propose(5), Err(ProposeError::NotNormal));
    let vote = backup.on_message(B, Message::StartViewChange { view: 1 });
    assert_eq!(
        vote,
        [Effect::Send {
            to: B,
            message: Message::DoViewChange {
                view: 1,
                log_start: 2,
                log: log.clone(),
                last_normal_view: 0,
                op_number: 4,
                commit_number: 3,
            }
        }]
    );
    let effects = backup.on_message(
        B,
        Message::StartView {
            view: 1,
            log_start: 2,
            log,
            op_number: 4,
            commit_number: 2,
        },
    );
    assert_eq!(backup.commit_number(), 3);
    assert_eq!(
        effects[0],
        Effect::Committed {
            op_number: 3,
            op: 3
        }
    );
    assert_eq!(
        effects[1],
        Effect::Send {
            to: B,
            message: Message::PrepareOk {
                view: 1,
                op_number: 3
            }
        }
    );
}

#[test]
fn a_view_quorum_cannot_roll_back_a_commit_it_did_not_see() {
    let (mut leader, _) =
        Replica::cold_start_committed(config(), B, 0, 0, vec![(1, 1), (2, 2)], 0, 2).unwrap();
    for peer in [A, C] {
        let _ = leader.on_message(
            peer,
            Message::DoViewChange {
                view: 1,
                log_start: 0,
                log: vec![(1, 1), (2, 2)],
                last_normal_view: 0,
                op_number: 2,
                commit_number: 1,
            },
        );
    }
    assert!(leader.is_primary() && leader.is_normal());
    assert_eq!(leader.commit_number(), 2);
    for (log, head) in [(vec![(1, 1)], 1), (vec![(1, 9), (2, 2)], 2)] {
        let invalid = Message::StartView {
            view: 2,
            log_start: 0,
            log,
            op_number: head,
            commit_number: 1,
        };
        assert_eq!(leader.on_message(C, invalid), []);
        assert_eq!(leader.commit_number(), 2);
        assert_eq!(leader.view(), 1);
    }
}

#[test]
fn a_fresher_normal_view_wins_over_a_longer_stale_log() {
    let mut leader = replica(C);
    for (sender, last_normal_view, log, op_number) in
        [(A, 1, vec![(1, 7)], 1), (B, 0, vec![(1, 1), (2, 2)], 2)]
    {
        let _ = leader.on_message(
            sender,
            Message::DoViewChange {
                view: 2,
                log_start: 0,
                log,
                last_normal_view,
                op_number,
                commit_number: 0,
            },
        );
    }
    assert!(leader.is_normal() && leader.is_primary());
    assert_eq!(leader.log(), &[(1, 7)]);
}

#[test]
fn a_leader_missing_the_selected_snapshot_cannot_serve_proposals() {
    let mut leader = replica(C);
    let _ = leader.on_message(A, prepare(1, &[99]));
    for peer in [A, B] {
        let _ = leader.on_message(
            peer,
            Message::DoViewChange {
                view: 2,
                log_start: 1,
                log: vec![(2, 2)],
                last_normal_view: 1,
                op_number: 2,
                commit_number: 2,
            },
        );
    }
    assert_eq!(leader.propose(3), Err(ProposeError::NotNormal));
    assert_eq!(leader.commit_number(), 0);
}

#[test]
fn recovery_requires_distinct_peers_and_the_latest_views_primary() {
    let five = ClusterConfig::new(5, 2, 5).unwrap();
    let (mut target, _) = Replica::<u8>::cold_start_corrupt(five, ReplicaId(4), 42).unwrap();
    let response = |view, nonce, primary: bool| Message::RecoveryResponse {
        view,
        nonce,
        log_start: primary.then_some(0),
        log: primary.then_some(vec![(1, 1)]),
        op_number: primary.then_some(1),
        commit_number: primary.then_some(1),
    };
    let _ = target.on_message(A, checkpoint(2));
    let _ = target.on_message(A, response(0, 42, true));
    let _ = target.on_message(A, response(0, 42, true));
    let _ = target.on_message(C, response(0, 42, false));
    let _ = target.on_message(B, response(0, 43, false));
    assert!(target.is_recovering());
    // A quorum has responded, but only view zero supplied a primary log.
    let _ = target.on_message(ReplicaId(3), response(1, 42, false));
    let _ = target.on_message(ReplicaId(3), response(0, 42, false));
    assert!(target.is_recovering());
    let _ = target.on_message(B, response(1, 42, true));
    assert!(target.is_normal());
    assert_eq!(target.view(), 1);
    assert_eq!(target.commit_number(), 1);
}

#[test]
fn operation_number_exhaustion_never_wraps_the_log_or_heartbeat() {
    let (mut leader, _) =
        Replica::<u8>::cold_start_committed(config(), A, 2, u64::MAX, vec![], 2, u64::MAX).unwrap();
    for peer in [B, C] {
        let _ = leader.on_message(
            peer,
            Message::DoViewChange {
                view: 3,
                log_start: u64::MAX,
                log: vec![],
                last_normal_view: 2,
                op_number: u64::MAX,
                commit_number: u64::MAX,
            },
        );
    }
    assert_eq!(leader.propose(0), Err(ProposeError::LogExhausted));
    let _ = leader.on_pulse();
    assert_eq!(
        leader.on_pulse(),
        [Effect::Broadcast {
            message: Message::Commit {
                view: 3,
                commit_number: u64::MAX
            }
        }]
    );
}

#[test]
fn a_lost_recovery_snapshot_must_not_let_an_empty_replica_vote() {
    let (mut target, _) = Replica::<u8>::cold_start_corrupt(config(), C, 42).unwrap();
    let report = |primary: bool| Message::RecoveryResponse {
        view: 0,
        nonce: 42,
        log_start: primary.then_some(2),
        log: primary.then_some(vec![(3, 3), (4, 4)]),
        op_number: primary.then_some(4),
        commit_number: primary.then_some(3),
    };
    let _ = target.on_message(B, report(false));
    let request = target.on_message(A, report(true));
    assert_eq!(
        request,
        [Effect::Send {
            to: A,
            message: Message::GetState {
                view: 0,
                op_number: 0
            }
        }]
    );

    // Lose the requested snapshot, receive a stale one, then time out.
    assert_eq!(
        target.on_message(B, Message::StartViewChange { view: 1 }),
        []
    );
    assert_eq!(target.on_message(A, checkpoint(1)), []);
    assert!(target.is_recovering());
    for _ in 1..config().primary_timeout_pulses() {
        assert_eq!(target.on_pulse(), []);
    }
    assert_eq!(
        target.on_pulse(),
        [Effect::Broadcast {
            message: Message::Recovery { nonce: 42 }
        }]
    );
    let _ = target.on_message(B, report(false));
    assert_eq!(target.on_message(A, report(true)), request);
    let _ = target.on_message(A, checkpoint(2));
    assert!(target.is_normal());
    assert_eq!(target.log(), &[(3, 3), (4, 4)]);
    assert_eq!(target.commit_number(), 3);
}

#[test]
fn a_new_recovery_quorum_supersedes_an_outstanding_snapshot() {
    let (mut target, _) = Replica::<u8>::cold_start_corrupt(config(), C, 42).unwrap();
    let backup = |view| Message::RecoveryResponse {
        view,
        nonce: 42,
        log_start: None,
        log: None,
        op_number: None,
        commit_number: None,
    };
    let _ = target.on_message(B, backup(0));
    let _ = target.on_message(
        A,
        Message::RecoveryResponse {
            view: 0,
            nonce: 42,
            log_start: Some(2),
            log: Some(vec![(3, 3)]),
            op_number: Some(3),
            commit_number: Some(3),
        },
    );
    let _ = target.on_message(A, backup(1));
    assert_eq!(target.on_message(A, checkpoint(2)), []);
    assert!(target.is_recovering());
    let _ = target.on_message(
        B,
        Message::RecoveryResponse {
            view: 1,
            nonce: 42,
            log_start: Some(0),
            log: Some(vec![(1, 1), (2, 2), (3, 3)]),
            op_number: Some(3),
            commit_number: Some(3),
        },
    );
    assert!(target.is_normal());
    assert_eq!(target.view(), 1);
    assert_eq!(target.commit_number(), 3);
}

#[test]
fn all_future_view_votes_share_one_bound_during_the_cooldown() {
    let mut backup = replica(C);
    let _ = backup.on_message(A, Message::StartViewChange { view: 1 });
    let _ = backup.on_message(
        B,
        Message::StartView {
            view: 1,
            log_start: 0,
            log: vec![],
            op_number: 0,
            commit_number: 0,
        },
    );
    assert!(backup.adopt_cooldown() > 0);
    for view in 2..100 {
        let message = if config().primary_for(view) == C {
            Message::DoViewChange {
                view,
                log_start: 0,
                log: vec![],
                last_normal_view: 1,
                op_number: 0,
                commit_number: 0,
            }
        } else {
            Message::StartViewChange { view }
        };
        let _ = backup.on_message(A, message);
    }
    assert!(
        backup.tracked_views() <= 8,
        "retained {} views",
        backup.tracked_views()
    );
    assert_eq!(backup.view(), 1);
    assert!(backup.is_normal());
}

#[test]
fn a_gap_does_not_make_the_backup_time_out_an_active_primary() {
    let mut backup = replica(C);
    let mut requests = 0;
    for _ in 0..(2 * config().primary_timeout_pulses()) {
        requests += backup.on_message(A, prepare(3, &[3])).len();
        assert_eq!(backup.on_pulse(), []);
    }
    assert_eq!(requests, 2);
    assert_eq!(backup.view(), 0);
}

//! Script the transport, clock and host together. No sleeps or random scheduling.
use std::collections::VecDeque;

use acton_consensus::{ClusterConfig, Effect, Effects, Message, Replica, ReplicaId};

const A: ReplicaId = ReplicaId(0);
const B: ReplicaId = ReplicaId(1);
const C: ReplicaId = ReplicaId(2);

struct Cluster {
    config: ClusterConfig,
    replicas: Vec<Replica<u8>>,
    applied: Vec<Vec<u8>>,
    packets: VecDeque<(ReplicaId, ReplicaId, Message<u8>)>,
    partition: Vec<ReplicaId>,
}

impl Cluster {
    fn new(count: u8) -> Self {
        let config = ClusterConfig::new(count, 2, 5).unwrap();
        Self {
            config,
            replicas: config
                .members()
                .map(|id| Replica::new(config, id).unwrap())
                .collect(),
            applied: vec![Vec::new(); usize::from(count)],
            packets: VecDeque::new(),
            partition: Vec::new(),
        }
    }

    fn member(&mut self, id: ReplicaId) -> &mut Replica<u8> {
        &mut self.replicas[usize::from(id.0)]
    }

    fn propose(&mut self, primary: ReplicaId, op: u8) {
        let effects = self.member(primary).propose(op).unwrap();
        self.route(primary, effects);
    }

    fn route(&mut self, from: ReplicaId, effects: Effects<u8>) {
        let applied = &mut self.applied[usize::from(from.0)];
        for effect in effects {
            match effect {
                Effect::Send { to, message } => self.packets.push_back((from, to, message)),
                Effect::Broadcast { message } => {
                    assert!(!matches!(message, Message::NewStateSnapshot { .. }));
                    for to in self.config.members().filter(|peer| *peer != from) {
                        self.packets.push_back((from, to, message.clone()));
                    }
                }
                Effect::Committed { op_number, op } => {
                    let index = usize::try_from(op_number - 1).unwrap();
                    if index == applied.len() {
                        applied.push(op);
                    } else {
                        assert_eq!(applied.get(index), Some(&op), "conflicting replay or gap");
                    }
                }
                Effect::SendSnapshot {
                    to,
                    view,
                    boundary,
                    log_suffix,
                    op_number,
                    commit_number,
                } => {
                    let prefix = &applied[..usize::try_from(boundary).unwrap()];
                    self.packets.push_back((
                        from,
                        to,
                        Message::NewStateSnapshot {
                            view,
                            snapshot: prefix.into(),
                            state_root: [0; 32],
                            boundary,
                            log_suffix,
                            op_number,
                            commit_number,
                        },
                    ));
                }
                Effect::InstallSnapshot { snapshot, boundary } => {
                    assert_eq!(snapshot.len(), usize::try_from(boundary).unwrap());
                    assert!(snapshot.starts_with(applied));
                    *applied = snapshot.to_vec();
                }
            }
        }
        // Every applied history must be a prefix of the longest one,
        // including when a partition prevents further progress.
        let longest = self
            .applied
            .iter()
            .max_by_key(|history| history.len())
            .unwrap();
        for (replica, history) in self.replicas.iter().zip(&self.applied) {
            assert!(longest.starts_with(history));
            assert_eq!(
                replica.commit_number(),
                u64::try_from(history.len()).unwrap()
            );
            assert!(replica.base() <= replica.commit_number());
            assert!(replica.commit_number() <= replica.op_number());
        }
    }

    fn deliver(&mut self) {
        self.deliver_except(|_, _| false);
    }

    fn deliver_except(&mut self, drop: impl Fn(ReplicaId, &Message<u8>) -> bool) {
        let mut remaining = 10_000;
        while let Some((from, to, message)) = self.packets.pop_front() {
            assert!(remaining > 0, "network failed to quiesce");
            remaining -= 1;
            if self.partition.contains(&from) != self.partition.contains(&to)
                || drop(from, &message)
            {
                continue;
            }
            let effects = self.member(to).on_message(from, message);
            self.route(to, effects);
        }
    }

    fn advance(&mut self, pulses: usize) {
        self.deliver();
        for _ in 0..pulses {
            let config = self.config;
            for id in config.members() {
                let effects = self.member(id).on_pulse();
                self.route(id, effects);
            }
            self.deliver();
        }
    }

    fn expect_history(&self, expected: &[u8]) {
        for (replica, history) in self.replicas.iter().zip(&self.applied) {
            assert!(replica.is_normal());
            assert_eq!(history, expected);
        }
    }
}

#[test]
fn consecutive_proposals_replicate_on_three_and_five_members() {
    for count in [3, 5] {
        let mut cluster = Cluster::new(count);
        for op in [11, 22, 33] {
            cluster.propose(A, op);
        }
        cluster.advance(2);
        cluster.expect_history(&[11, 22, 33]);
    }
}

#[test]
fn two_of_five_cannot_commit_and_a_lost_prepare_is_retried() {
    let mut cluster = Cluster::new(5);
    cluster.partition = vec![A, B];
    cluster.propose(A, 7);
    cluster.advance(2);
    cluster.expect_history(&[]);
    cluster.partition.clear();
    cluster.advance(4);
    cluster.expect_history(&[7]);
}

#[test]
fn a_gap_triggers_state_transfer_with_or_without_a_snapshot() {
    for boundary in [0, 2] {
        let mut cluster = Cluster::new(3);
        cluster.partition.push(C);
        for op in 1..=4 {
            cluster.propose(A, op);
        }
        cluster.advance(2);
        assert_eq!(cluster.applied[2], []);
        for id in [A, B] {
            cluster.member(id).trim_to(boundary).unwrap();
        }
        cluster.partition.clear();
        cluster.propose(A, 5);
        cluster.advance(2);
        cluster.expect_history(&[1, 2, 3, 4, 5]);
        assert_eq!(cluster.member(C).base(), boundary);
    }
}

#[test]
fn a_partitioned_primary_rejoins_with_its_divergent_tail_replaced() {
    let mut cluster = Cluster::new(3);
    cluster.propose(A, 1);
    cluster.advance(2);
    for id in [A, B, C] {
        cluster.member(id).trim_to(1).unwrap();
    }
    cluster.partition.push(A);
    cluster.propose(A, 99);
    cluster.advance(8);
    assert!(cluster.member(B).is_primary());
    cluster.propose(B, 2);
    cluster.advance(2);
    assert_eq!(cluster.applied[0], [1]);
    assert_eq!(cluster.applied[1], [1, 2]);
    cluster.partition.clear();
    cluster.advance(4);
    cluster.expect_history(&[1, 2]);
    assert_eq!(cluster.member(A).log(), &[(2, 2)]);
}

#[test]
fn the_successors_quorum_decides_an_interrupted_proposal() {
    // Only A saw the proposal. The new primary B may form a quorum with A or C.
    for (excluded, expected) in [(C, &[1, 2][..]), (A, &[1][..])] {
        let mut cluster = Cluster::new(3);
        cluster.propose(A, 1);
        cluster.advance(2);
        cluster.propose(A, 2);
        let effects = cluster.member(A).step_down(None).unwrap();
        cluster.route(A, effects);
        cluster.deliver_except(|from, message| {
            matches!(message, Message::Prepare { op: 2, .. })
                || from == excluded && matches!(message, Message::DoViewChange { .. })
        });
        cluster.advance(4);
        assert!(cluster.member(B).is_primary());
        cluster.expect_history(expected);
    }
}

#[test]
fn a_named_successor_takes_over_without_waiting_for_a_timeout() {
    let mut cluster = Cluster::new(3);
    let effects = cluster.member(A).step_down(Some(C)).unwrap();
    cluster.route(A, effects);
    cluster.deliver();
    assert_eq!(cluster.member(C).view(), 2);
    cluster.propose(C, 42);
    cluster.advance(2);
    cluster.expect_history(&[42]);
}

#[test]
fn full_state_loss_recovers_from_a_quorum_even_after_compaction() {
    for boundary in [0, 2] {
        let mut cluster = Cluster::new(3);
        for op in 1..=4 {
            cluster.propose(A, op);
        }
        cluster.advance(2);
        cluster.member(A).trim_to(boundary).unwrap();
        cluster.applied[2].clear();
        let effects = cluster.member(C).crash_recover(17);
        cluster.route(C, effects);
        cluster.advance(2);
        cluster.expect_history(&[1, 2, 3, 4]);
        assert_eq!(cluster.member(C).base(), boundary);
    }
}

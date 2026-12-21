//! The exact same binding exercised without sockets, threads or wall clocks.
//! A seed fixes delivery, duplication, omission and the actor's inputs.

use std::{collections::BTreeMap, sync::Arc};

use acton_consensus::{Message, StateRoot};
use rand::{rngs::StdRng, Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    group::{Group, Replication},
    machine::{Batch, Machine},
    model::Intent,
    shared::bytes,
    store::Start,
    DurableActor, DurableRequest, RecordedInput, ReplicaConfig, ReplicaStatus,
};
use crate::{
    distributed::{AgentUri, DeliveryError, PeerId, RemoteRequest},
    prelude::Request,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record(u64);

impl Request for Record {
    type Response = u64;
}

impl RemoteRequest for Record {
    const MESSAGE_TYPE: &'static str = "record.v1";
}

#[derive(Default, Serialize, Deserialize)]
struct Tape(Vec<u64>);

impl DurableActor for Tape {
    const SCHEMA: &'static str = "tape.v1";
    type Command = Record;
    type Reply = u64;

    fn apply(&mut self, command: Record, input: RecordedInput) -> u64 {
        let next = command.0 ^ input.tick.rotate_left(7) ^ input.seed;
        self.0.push(next);
        next
    }
}

const fn pin(id: u8) -> PeerId {
    PeerId::from_bytes([id; 32])
}

fn settings() -> ReplicaConfig {
    let address =
        AgentUri::parse("agent://lab.example/sim/tape_01h455vb4pex5vsknk084sn02q").unwrap();
    ReplicaConfig::new(address, [pin(0), pin(1), pin(2)], "unused").allow(pin(3))
}

fn intent(sequence: u64, value: u64, seed: u64) -> Intent {
    Intent::new(
        0,
        &DurableRequest::new(sequence, Record(value)).with_input(RecordedInput {
            tick: sequence * 5,
            seed,
        }),
    )
    .unwrap()
}

#[derive(Clone)]
struct Packet {
    from: usize,
    to: usize,
    body: Replication,
}

struct Lab {
    rng: StdRng,
    nodes: Vec<Machine<Tape>>,
    disks: Vec<Vec<u8>>,
    wire: Vec<Packet>,
    history: BTreeMap<u64, StateRoot>,
    trace: Sha256,
    faults: bool,
    isolated: Option<usize>,
    snapshots: u64,
}

impl Lab {
    fn new(seed: u64) -> Self {
        let mut lab = Self {
            rng: StdRng::seed_from_u64(seed),
            nodes: Vec::new(),
            disks: Vec::new(),
            wire: Vec::new(),
            history: BTreeMap::new(),
            trace: Sha256::new(),
            faults: false,
            isolated: None,
            snapshots: 0,
        };
        for id in 0..3 {
            let group = Group::new::<Tape>(&settings(), pin(id)).unwrap();
            let (node, boot) = Machine::open(Arc::new(group), Start::Create, None).unwrap();
            lab.nodes.push(node);
            lab.disks.push(Vec::new());
            lab.release(usize::from(id), boot);
        }
        lab
    }

    fn status(&self, id: usize) -> ReplicaStatus {
        self.nodes[id].status().unwrap()
    }

    fn release(&mut self, id: usize, batch: Batch) {
        if let Some(image) = batch.image {
            self.trace.update(&image);
            self.disks[id] = image;
            let status = self.status(id);
            let known = self
                .history
                .entry(status.committed)
                .or_insert(status.state_root);
            assert_eq!(
                *known, status.state_root,
                "divergent commit at {}",
                status.committed
            );
        }
        for (peer, body) in batch.outgoing {
            self.trace.update(bytes(&body).unwrap());
            let to = usize::from(peer.as_bytes()[0]);
            if self.isolated == Some(id) || self.isolated == Some(to) {
                continue;
            }
            let packet = Packet { from: id, to, body };
            if self.faults {
                match self.rng.random_range(0..12) {
                    0 => continue,
                    1 => self.wire.push(packet.clone()),
                    _ => (),
                }
            }
            self.wire.push(packet);
        }
    }

    fn restart(&mut self, id: usize) {
        let (node, initial) = Machine::open(
            self.nodes[id].group.clone(),
            Start::Resume,
            Some(&self.disks[id]),
        )
        .unwrap();
        self.nodes[id] = node;
        self.release(id, initial);
    }

    fn deliver(&mut self) {
        for _ in 0..64 {
            if self.wire.is_empty() {
                break;
            }
            let index = self.rng.random_range(0..self.wire.len());
            let Packet { from, to, body } = self.wire.swap_remove(index);
            if Some(from) == self.isolated || Some(to) == self.isolated {
                continue;
            }
            if matches!(body.message, Message::NewStateSnapshot { .. }) {
                self.snapshots += 1;
            }
            let peer = pin(u8::try_from(from).unwrap());
            let sender = self.nodes[to].group.verify::<Tape>(peer, &body).unwrap();
            let batch = self.nodes[to].receive(sender, body).unwrap();
            self.release(to, batch);
        }
    }

    fn advance(&mut self) {
        let first = self.rng.random_range(0..3);
        for i in 0..3 {
            let id = (first + i) % 3;
            let batch = self.nodes[id].pulse().unwrap();
            self.release(id, batch);
        }
        self.deliver();
    }

    fn wait(&mut self, condition: impl Fn(&Self) -> bool) {
        for _ in 0..500 {
            if condition(self) {
                return;
            }
            self.advance();
        }
        panic!(
            "protocol failed to converge: {:?}",
            self.nodes
                .iter()
                .map(|m| m.status().unwrap())
                .collect::<Vec<_>>()
        );
    }

    fn primary(&self) -> Option<usize> {
        (0..3).find(|&id| self.isolated != Some(id) && self.nodes[id].primary())
    }

    fn submit(&mut self, request: &Intent) {
        self.wait(|lab| lab.primary().is_some());
        let id = self.primary().unwrap();
        let effects = self.nodes[id].propose(request.clone()).unwrap();
        let batch = self.nodes[id].finish(effects).unwrap();
        self.release(id, batch);
        self.wait(|lab| {
            lab.nodes[id]
                .cached(request)
                .is_ok_and(|value| value.is_some())
        });
    }

    fn converge(&mut self, through: u64) {
        self.isolated = None;
        self.faults = false;
        self.wait(|lab| {
            let expected = lab.status(0);
            lab.nodes.iter().all(|node| {
                let s = node.status().unwrap();
                s.committed == through
                    && s.primary.is_some()
                    && s.view == expected.view
                    && s.primary == expected.primary
            })
        });
    }
}

fn replay(seed: u64) -> (StateRoot, StateRoot) {
    let mut lab = Lab::new(seed);
    lab.faults = true;
    for n in 1..=5 {
        lab.submit(&intent(n, n, seed));
    }
    lab.converge(5);
    let old = lab.primary().unwrap();
    lab.isolated = Some(old);
    // The old primary persists an incompatible tail, but cannot vote it
    // through. A new majority chooses a different sixth command.
    let isolated = &mut lab.nodes[old];
    let effects = isolated.propose(intent(6, u64::MAX, seed)).unwrap();
    let batch = isolated.finish(effects).unwrap();
    lab.release(old, batch);
    lab.faults = true;
    for n in 6..=21 {
        lab.submit(&intent(n, n, seed));
    }
    assert_eq!(lab.status(old).committed, 5);
    lab.converge(21);
    assert!(lab.snapshots >= 1);

    // Simulate power loss after computing a step but before its write.
    let primary = lab.primary().unwrap();
    let request = intent(22, 22, seed);
    let effects = lab.nodes[primary].propose(request.clone()).unwrap();
    let before_write = lab.nodes[primary].finish(effects).unwrap();
    assert!(before_write.image.is_some());
    let delayed = lab.wire.clone();
    for i in 0..3 {
        lab.restart(i);
    }
    lab.wire.extend(delayed);
    lab.converge(21);
    lab.submit(&request);
    lab.converge(22);
    let Intent::Apply {
        request: recorded, ..
    } = &request
    else {
        panic!("expected a command")
    };
    let expected = recorded.sequence ^ recorded.input.tick.rotate_left(7) ^ seed;
    for node in &lab.nodes {
        assert_eq!(node.cached(&request).unwrap(), Some(expected.into()));
    }
    (lab.status(0).state_root, lab.trace.finalize().into())
}

#[test]
fn identical_seeds_replay_the_same_protocol_effects_actor_state_and_replies() {
    let mut seen = std::collections::BTreeSet::new();
    let seeds = std::env::var("ACTON_SIMULATION_SEEDS").map_or(12, |s| s.parse::<u64>().unwrap());
    assert!(seeds > 0);
    for seed in 0..seeds {
        let first = replay(seed);
        assert_eq!(first, replay(seed), "seed {seed}");
        assert!(seen.insert(first));
    }
}

#[test]
fn divergence_is_detected_before_releasing_a_vote_or_installing_a_snapshot() {
    let mut lab = Lab::new(37);
    let primary = lab.primary().unwrap();
    let effects = lab.nodes[primary].propose(intent(1, 1, 37)).unwrap();
    let batch = lab.nodes[primary].finish(effects).unwrap();
    lab.release(primary, batch);
    let Packet { from, to, mut body } = lab.wire.pop().unwrap();
    let Message::Prepare { ref mut op, .. } = body.message else {
        panic!("prepare expected")
    };
    op.expected[0] ^= 1;
    let peer = pin(u8::try_from(from).unwrap());
    let voter = lab.nodes[to].group.verify::<Tape>(peer, &body).unwrap();
    assert!(matches!(
        lab.nodes[to].receive(voter, body),
        Err(DeliveryError::Protocol)
    ));
    let group = &lab.nodes[to].group;
    let corrupt = Replication {
        scope: group.scope,
        generation: 1,
        message: Message::NewStateSnapshot {
            view: 0,
            boundary: 1,
            op_number: 1,
            commit_number: 1,
            log_suffix: Arc::from([]),
            snapshot: Arc::from([0]),
            state_root: [0; 32],
        },
    };
    assert_eq!(
        group.verify::<Tape>(peer, &corrupt),
        Err(DeliveryError::Protocol)
    );
}

mod transactions;

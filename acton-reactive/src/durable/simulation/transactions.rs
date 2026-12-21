//! Deterministic interleaving tests for the gap between two quorum commits.

use super::{intent, pin, settings, Record, Tape};
use crate::{
    distributed::{AgentUri, DeliveryError},
    durable::{
        group::Group,
        model::{Intent, Model},
        outbox::Delivery,
        shared::{bytes, value},
        DurableActor, DurableRequest, Outbox, RecordedInput, ReplicaConfig,
    },
};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct Sender(Tape);

impl DurableActor for Sender {
    const SCHEMA: &'static str = "sender.v1";
    type Command = Record;
    type Reply = u64;
    fn apply(&mut self, command: Record, input: RecordedInput) -> u64 {
        self.0.apply(command, input)
    }

    fn emit(
        &self,
        command: &Record,
        input: RecordedInput,
        _: &u64,
        outputs: &mut Outbox<'_>,
    ) -> Result<(), DeliveryError> {
        outputs.send::<Tape>("sink", command, input)
    }
}

fn groups() -> (Group, Group) {
    let sender = settings();
    let ledger =
        AgentUri::parse("agent://lab.example/receipts/book_01h455vb4pex5vsknk084sn02q").unwrap();
    let source = [pin(0), pin(1), pin(2)];
    let destination = [pin(4), pin(5), pin(6)];
    let receiver = ReplicaConfig::new(ledger.clone(), destination, "unused")
        .allow(pin(3))
        .receive_from::<Sender>(&sender.address, source)
        .unwrap();
    let sender = sender
        .send_to::<Tape>("sink", &ledger, destination)
        .unwrap();
    (
        Group::new::<Sender>(&sender, source[0]).unwrap(),
        Group::new::<Tape>(&receiver, destination[0]).unwrap(),
    )
}

#[test]
fn losing_the_confirmation_and_restarting_both_sides_does_not_repeat_an_effect() {
    let (a, b) = groups();
    let first = Model::initial::<Tape>(&b).unwrap();
    let source = Model::initial::<Sender>(&a).unwrap();
    let add = Intent::new(0, &DurableRequest::new(1, Record(42))).unwrap();
    let change = source.propose::<Sender>(&a, add).unwrap();
    assert!(source.queues[0].head().is_none());
    let sending = source.replay::<Sender>(&a, &change).unwrap();
    let mut packet = Delivery {
        source: a.target,
        destination: b.target,
        request: sending.queues[0].head().unwrap().clone(),
    };
    let from = b.delivery_caller(pin(0), &packet).unwrap();
    let command = Intent::new(from, &packet.request).unwrap();
    let change = first.propose::<Tape>(&b, command).unwrap();
    let committed = first.replay::<Tape>(&b, &change).unwrap();
    // No acknowledgement was returned. A different primary now retries
    // against a receiver recovered from the committed image.
    let restored: Model = serde_json::from_slice(&bytes(&committed).unwrap()).unwrap();
    restored.validate::<Tape>(&b, 1).unwrap();
    let sender: Model = serde_json::from_slice(&bytes(&sending).unwrap()).unwrap();
    sender.validate::<Sender>(&a, 1).unwrap();
    packet.request = sender.queues[0].head().unwrap().clone();
    let retry = Intent::new(b.delivery_caller(pin(1), &packet).unwrap(), &packet.request).unwrap();
    assert_eq!(restored.cached(&retry), Ok(Some(value(&42_u64).unwrap())));
    assert_eq!(
        restored.propose::<Tape>(&b, retry),
        Err(DeliveryError::Conflict)
    );
    assert_eq!(
        b.delivery_caller(pin(3), &packet),
        Err(DeliveryError::Denied)
    );
    packet.request.input.tick = 42;
    let changed = Intent::new(from, &packet.request).unwrap();
    assert_eq!(restored.cached(&changed), Err(DeliveryError::Conflict));
    packet.destination = a.target;
    assert_eq!(
        b.delivery_caller(pin(1), &packet),
        Err(DeliveryError::Denied)
    );
    packet.destination = b.target;
    packet.source = b.target;
    assert_eq!(
        b.delivery_caller(pin(2), &packet),
        Err(DeliveryError::Denied)
    );
}

#[test]
fn bounded_outbox_stops_the_whole_transition_on_the_first_error() {
    let (group, _) = groups();
    let mut initial = Model::initial::<Sender>(&group).unwrap();
    let input = RecordedInput::default();
    let mut outputs = Outbox::new(&group.routes, &mut initial.queues);
    for n in 1..=64 {
        outputs.send::<Tape>("sink", &Record(n), input).unwrap();
    }
    assert_eq!(
        outputs.send::<Tape>("sink", &Record(65), input),
        Err(DeliveryError::Busy)
    );
    assert_eq!(
        outputs.send::<Tape>("missing", &Record(1), input),
        Err(DeliveryError::Busy)
    );
    assert_eq!(outputs.finish(), Err(DeliveryError::Busy));
    // Confirmation is ordered independently of the ordinary client lane.
    let gap = Intent::Confirm {
        destination: 0,
        sequence: 2,
    };
    assert_eq!(initial.cached(&gap), Err(DeliveryError::OutOfOrder));
    let ack = Intent::Confirm {
        destination: 0,
        sequence: 1,
    };
    let change = initial.propose::<Sender>(&group, ack.clone()).unwrap();
    let next = initial.replay::<Sender>(&group, &change).unwrap();
    assert_eq!(next.queues[0].head().unwrap().sequence, 2);
    assert!(next.cached(&ack).unwrap().is_some());
    assert_eq!(next.cached(&intent(1, 1, 0)), Ok(None));
}

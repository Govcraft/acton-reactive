//! The Ractor side. An actor has one message type, usually an enum, and an
//! unbounded mailbox. `cast` never waits.

use ractor::{Actor, ActorProcessingErr, ActorRef, RpcReplyPort};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use crate::common::compute;
use crate::tokio_side::{Done, Kit};

type Outcome = Result<(), ActorProcessingErr>;

pub struct Counter;

pub enum Msg {
    Add(u64),
    // Boxed, or every other message would be as large as this one.
    AddLarge(Box<[u64; 32]>),
    Work,
    Take(RpcReplyPort<u64>),
}

impl Actor for Counter {
    type Msg = Msg;
    type State = u64;
    type Arguments = ();

    async fn pre_start(&self, _: ActorRef<Msg>, (): ()) -> Result<u64, ActorProcessingErr> {
        Ok(0)
    }

    async fn handle(&self, _: ActorRef<Msg>, msg: Msg, total: &mut u64) -> Outcome {
        match msg {
            Msg::Add(n) => *total += n,
            Msg::AddLarge(data) => *total += data[31],
            Msg::Work => {
                compute();
                *total += 1;
            }
            Msg::Take(reply) => reply.send(std::mem::take(total))?,
        }
        Ok(())
    }
}

pub struct Node(Done);

pub enum Hop {
    Link(ActorRef<Hop>),
    Token(u64),
}

impl Actor for Node {
    type Msg = Hop;
    type State = Option<ActorRef<Hop>>;
    type Arguments = ();

    async fn pre_start(&self, _: ActorRef<Hop>, (): ()) -> Result<Self::State, ActorProcessingErr> {
        Ok(None)
    }

    async fn handle(&self, _: ActorRef<Hop>, msg: Hop, next: &mut Self::State) -> Outcome {
        match msg {
            Hop::Link(node) => *next = Some(node),
            Hop::Token(0) => self.0.unbounded_send(()).unwrap(),
            Hop::Token(left) => next.as_ref().unwrap().cast(Hop::Token(left - 1))?,
        }
        Ok(())
    }
}

pub struct Hog(Arc<AtomicBool>, Arc<AtomicU64>);

impl Actor for Hog {
    type Msg = ();
    type State = ();
    type Arguments = ();

    async fn pre_start(&self, _: ActorRef<()>, (): ()) -> Outcome {
        Ok(())
    }

    async fn handle(&self, me: ActorRef<()>, (): (), (): &mut ()) -> Outcome {
        compute();
        self.1.fetch_add(1, Ordering::Relaxed);
        if !self.0.load(Ordering::Relaxed) {
            me.cast(())?;
        }
        Ok(())
    }
}

pub struct Ractor;

impl Kit for Ractor {
    type Counter = ActorRef<Msg>;
    type Node = ActorRef<Hop>;
    type Hog = ActorRef<()>;

    async fn start() -> ActorRef<Msg> {
        Counter::spawn(None, Counter, ()).await.unwrap().0
    }

    async fn add(to: &ActorRef<Msg>, n: u64) {
        to.cast(Msg::Add(n)).unwrap();
    }

    async fn add_large(to: &ActorRef<Msg>, data: [u64; 32]) {
        to.cast(Msg::AddLarge(Box::new(data))).unwrap();
    }

    async fn work(to: &ActorRef<Msg>) {
        to.cast(Msg::Work).unwrap();
    }

    async fn take(from: &ActorRef<Msg>) -> u64 {
        from.call(Msg::Take, None).await.unwrap().unwrap()
    }

    async fn stop(actor: &ActorRef<Msg>) {
        actor.stop_and_wait(None, None).await.unwrap();
    }

    async fn ring(size: usize, done: Done) -> Vec<ActorRef<Hop>> {
        let mut nodes = Vec::with_capacity(size);
        for _ in 0..size {
            nodes.push(Node::spawn(None, Node(done.clone()), ()).await.unwrap().0);
        }
        for (i, node) in nodes.iter().enumerate() {
            node.cast(Hop::Link(nodes[(i + 1) % size].clone())).unwrap();
        }
        nodes
    }

    async fn token(to: &ActorRef<Hop>, hops: u64) {
        to.cast(Hop::Token(hops)).unwrap();
    }

    async fn hog(stop: Arc<AtomicBool>, turns: Arc<AtomicU64>) -> ActorRef<()> {
        let hog = Hog::spawn(None, Hog(stop, turns), ()).await.unwrap().0;
        hog.cast(()).unwrap();
        hog
    }
}

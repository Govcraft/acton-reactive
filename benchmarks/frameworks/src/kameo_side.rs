//! The Kameo side. Each message has its own handler. A bounded mailbox makes
//! `tell` wait when it is full, as in Acton.

use kameo::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use crate::common::{compute, inbox};
use crate::tokio_side::{Done, Kit};

#[derive(Actor, Default)]
pub struct Counter {
    total: u64,
}

struct Add(u64);
struct AddLarge([u64; 32]);
struct Work;
struct Take;

impl Message<Add> for Counter {
    type Reply = ();
    async fn handle(&mut self, msg: Add, _: &mut Context<Self, ()>) {
        self.total += msg.0;
    }
}

impl Message<AddLarge> for Counter {
    type Reply = ();
    async fn handle(&mut self, msg: AddLarge, _: &mut Context<Self, ()>) {
        self.total += msg.0[31];
    }
}

impl Message<Work> for Counter {
    type Reply = ();
    async fn handle(&mut self, _: Work, _: &mut Context<Self, ()>) {
        compute();
        self.total += 1;
    }
}

impl Message<Take> for Counter {
    type Reply = u64;
    async fn handle(&mut self, _: Take, _: &mut Context<Self, u64>) -> u64 {
        std::mem::take(&mut self.total)
    }
}

#[derive(Actor)]
pub struct Node {
    next: Option<ActorRef<Node>>,
    done: Done,
}

struct Link(ActorRef<Node>);
struct Token(u64);

impl Message<Link> for Node {
    type Reply = ();
    async fn handle(&mut self, msg: Link, _: &mut Context<Self, ()>) {
        self.next = Some(msg.0);
    }
}

impl Message<Token> for Node {
    type Reply = ();
    async fn handle(&mut self, msg: Token, _: &mut Context<Self, ()>) {
        if msg.0 == 0 {
            self.done.unbounded_send(()).unwrap();
        } else {
            let next = self.next.as_ref().unwrap();
            next.tell(Token(msg.0 - 1)).send().await.unwrap();
        }
    }
}

#[derive(Actor)]
pub struct Hog(Arc<AtomicBool>, Arc<AtomicU64>);

impl Message<Work> for Hog {
    type Reply = ();
    async fn handle(&mut self, _: Work, ctx: &mut Context<Self, ()>) {
        compute();
        self.1.fetch_add(1, Ordering::Relaxed);
        if !self.0.load(Ordering::Relaxed) {
            ctx.actor_ref().tell(Work).send().await.unwrap();
        }
    }
}

pub struct Kameo;

impl Kit for Kameo {
    type Counter = ActorRef<Counter>;
    type Node = ActorRef<Node>;
    type Hog = ActorRef<Hog>;

    async fn start() -> ActorRef<Counter> {
        Counter::spawn_with_mailbox(Counter::default(), mailbox::bounded(inbox()))
    }

    async fn add(to: &ActorRef<Counter>, n: u64) {
        to.tell(Add(n)).send().await.unwrap();
    }

    async fn add_large(to: &ActorRef<Counter>, data: [u64; 32]) {
        to.tell(AddLarge(data)).send().await.unwrap();
    }

    async fn work(to: &ActorRef<Counter>) {
        to.tell(Work).send().await.unwrap();
    }

    async fn take(from: &ActorRef<Counter>) -> u64 {
        from.ask(Take).send().await.unwrap()
    }

    async fn stop(actor: &ActorRef<Counter>) {
        actor.stop_gracefully().await.unwrap();
        actor.wait_for_shutdown().await;
    }

    async fn ring(size: usize, done: Done) -> Vec<ActorRef<Node>> {
        let nodes: Vec<_> = (0..size)
            .map(|_| {
                let done = done.clone();
                Node::spawn_with_mailbox(Node { next: None, done }, mailbox::bounded(inbox()))
            })
            .collect();
        for (i, node) in nodes.iter().enumerate() {
            node.ask(Link(nodes[(i + 1) % size].clone()))
                .send()
                .await
                .unwrap();
        }
        nodes
    }

    async fn token(to: &ActorRef<Node>, hops: u64) {
        to.tell(Token(hops)).send().await.unwrap();
    }

    async fn hog(stop: Arc<AtomicBool>, turns: Arc<AtomicU64>) -> ActorRef<Hog> {
        let hog = Hog::spawn_with_mailbox(Hog(stop, turns), mailbox::bounded(inbox()));
        hog.tell(Work).send().await.unwrap();
        hog
    }
}

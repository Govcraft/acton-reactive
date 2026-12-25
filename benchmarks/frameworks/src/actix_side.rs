//! The Actix side. Actors are placed round-robin on arbiters, the usual way
//! to use several cores. Messages go out through `do_send`, the usual tell.

use actix::prelude::*;
use futures::{channel::mpsc, future::join_all, StreamExt};
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use crate::common::*;
use crate::measure;

#[derive(Default)]
struct Counter {
    total: u64,
    stopped: Option<mpsc::UnboundedSender<()>>,
}

impl Actor for Counter {
    type Context = Context<Self>;
    fn stopped(&mut self, _: &mut Self::Context) {
        if let Some(stopped) = &self.stopped {
            stopped.unbounded_send(()).unwrap();
        }
    }
}

#[derive(Message)]
#[rtype(result = "()")]
struct Add(u64);

#[derive(Message)]
#[rtype(result = "()")]
struct AddLarge([u64; 32]);

#[derive(Message)]
#[rtype(result = "()")]
struct Work;

#[derive(Message)]
#[rtype(result = "u64")]
struct Take;

#[derive(Message)]
#[rtype(result = "()")]
struct Quit;

impl Handler<Add> for Counter {
    type Result = ();
    fn handle(&mut self, msg: Add, _: &mut Self::Context) {
        self.total += msg.0;
    }
}

impl Handler<AddLarge> for Counter {
    type Result = ();
    fn handle(&mut self, msg: AddLarge, _: &mut Self::Context) {
        self.total += msg.0[31];
    }
}

impl Handler<Work> for Counter {
    type Result = ();
    fn handle(&mut self, _: Work, _: &mut Self::Context) {
        compute();
        self.total += 1;
    }
}

impl Handler<Take> for Counter {
    type Result = u64;
    fn handle(&mut self, _: Take, _: &mut Self::Context) -> u64 {
        std::mem::take(&mut self.total)
    }
}

impl Handler<Quit> for Counter {
    type Result = ();
    fn handle(&mut self, _: Quit, ctx: &mut Self::Context) {
        ctx.stop();
    }
}

struct Hog(Arc<AtomicBool>, Arc<AtomicU64>);

impl Actor for Hog {
    type Context = Context<Self>;
}

impl Handler<Work> for Hog {
    type Result = ();
    fn handle(&mut self, _: Work, ctx: &mut Self::Context) {
        compute();
        self.1.fetch_add(1, Ordering::Relaxed);
        if !self.0.load(Ordering::Relaxed) {
            ctx.address().do_send(Work);
        }
    }
}

struct Node {
    next: Option<Addr<Node>>,
    done: mpsc::UnboundedSender<()>,
}

impl Actor for Node {
    type Context = Context<Self>;
}

#[derive(Message)]
#[rtype(result = "()")]
struct Link(Addr<Node>);

#[derive(Message)]
#[rtype(result = "()")]
struct Token(u64);

impl Handler<Link> for Node {
    type Result = ();
    fn handle(&mut self, msg: Link, _: &mut Self::Context) {
        self.next = Some(msg.0);
    }
}

impl Handler<Token> for Node {
    type Result = ();
    fn handle(&mut self, msg: Token, _: &mut Self::Context) {
        if msg.0 == 0 {
            self.done.unbounded_send(()).unwrap();
        } else {
            self.next.as_ref().unwrap().do_send(Token(msg.0 - 1));
        }
    }
}

/// Zero arbiters means the system's own thread hosts everything.
struct Hosts(Vec<Arbiter>);

impl Hosts {
    fn start<A: Actor<Context = Context<A>> + Send>(&self, index: usize, actor: A) -> Addr<A> {
        let build = move |ctx: &mut Context<A>| {
            ctx.set_mailbox_capacity(inbox());
            actor
        };
        if self.0.is_empty() {
            A::create(build)
        } else {
            A::start_in_arbiter(&self.0[index % self.0.len()].handle(), build)
        }
    }

    async fn counters(&self, count: usize) -> Vec<Addr<Counter>> {
        let mut addrs = Vec::with_capacity(count);
        for i in 0..count {
            let addr = self.start(i, Counter::default());
            assert_eq!(addr.send(Take).await.unwrap(), 0);
            addrs.push(addr);
        }
        addrs
    }

    /// Run producers on the chosen arbiters and wait for all of them.
    async fn produce<F>(&self, producers: Vec<(usize, F)>)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let (done, mut finished) = mpsc::unbounded();
        let count = producers.len();
        for (index, producer) in producers {
            let done = done.clone();
            let task = async move {
                producer.await;
                done.unbounded_send(()).unwrap();
            };
            if self.0.is_empty() {
                actix::spawn(task);
            } else {
                assert!(self.0[index % self.0.len()].spawn(task));
            }
        }
        for _ in 0..count {
            finished.next().await.unwrap();
        }
    }
}

async fn windows(target: Addr<Counter>, n: u64) {
    let mut left = n;
    while left > 0 {
        let batch = left.min(WINDOW);
        for _ in 0..batch {
            target.do_send(Add(black_box(1)));
        }
        target.send(Take).await.unwrap();
        left -= batch;
    }
}

pub fn run(workload: Workload, workers: usize, ops: u64) -> Sample {
    System::new().block_on(async {
        let hosts = Hosts((0..workers).map(|_| Arbiter::new()).collect());
        let sample = drive(&hosts, workload, ops).await;
        for arbiter in &hosts.0 {
            arbiter.stop();
        }
        sample
    })
}

async fn drive(hosts: &Hosts, workload: Workload, ops: u64) -> Sample {
    match workload {
        Workload::Ask => {
            let target = hosts.counters(1).await.remove(0);
            measure!(ops, |n| {
                for _ in 0..n {
                    black_box(target.send(Take).await.unwrap());
                }
            })
        }
        Workload::Latency | Workload::LatencyIdle | Workload::LatencyBusy => {
            let busy = workload == Workload::LatencyBusy;
            let targets = hosts.counters(if busy { PROBES } else { 1 }).await;
            let stop = Arc::new(AtomicBool::new(false));
            let turns = Arc::new(AtomicU64::new(0));
            // An actor stops once its last address is gone, so keep these.
            let hogs: Vec<_> = (0..if busy { HOGS } else { 0 })
                .map(|i| hosts.start(i, Hog(stop.clone(), turns.clone())))
                .collect();
            for hog in &hogs {
                hog.do_send(Work);
            }
            let mut nanos = Vec::with_capacity(ops as usize * 2);
            let mut sample = measure!(ops, |n| {
                nanos.clear();
                for i in 0..n as usize {
                    if workload == Workload::LatencyIdle {
                        std::thread::sleep(PAUSE);
                    }
                    let target = &targets[i % targets.len()];
                    let start = Instant::now();
                    black_box(target.send(Take).await.unwrap());
                    nanos.push(start.elapsed().as_nanos() as u64);
                }
            });
            check_hogs(busy, &turns, sample.wall);
            stop.store(true, Ordering::Relaxed);
            sample.percentiles = Some(percentiles(nanos));
            sample
        }
        Workload::Tell => {
            let target = hosts.counters(1).await.remove(0);
            measure!(ops, |n| {
                let mut left = n;
                while left > 0 {
                    let batch = left.min(WINDOW);
                    for _ in 0..batch {
                        target.do_send(Add(black_box(1)));
                    }
                    assert_eq!(target.send(Take).await.unwrap(), batch);
                    left -= batch;
                }
            })
        }
        Workload::TellLarge => {
            let target = hosts.counters(1).await.remove(0);
            measure!(ops, |n| {
                let mut left = n;
                while left > 0 {
                    let batch = left.min(WINDOW);
                    for _ in 0..batch {
                        target.do_send(AddLarge(black_box([1; 32])));
                    }
                    assert_eq!(target.send(Take).await.unwrap(), batch);
                    left -= batch;
                }
            })
        }
        Workload::Burst => {
            let target = hosts.counters(1).await.remove(0);
            measure!(ops, |n| {
                for _ in 0..n {
                    target.do_send(Add(black_box(1)));
                }
                assert_eq!(target.send(Take).await.unwrap(), n);
            })
        }
        Workload::FanIn => {
            let target = hosts.counters(1).await.remove(0);
            measure!(ops, |n| {
                let share = n / PRODUCERS as u64;
                hosts
                    .produce(
                        (0..PRODUCERS)
                            .map(|i| (i, windows(target.clone(), share)))
                            .collect(),
                    )
                    .await;
            })
        }
        Workload::Pairs | Workload::PairsCross => {
            let targets = hosts.counters(PAIRS).await;
            let shift = usize::from(workload == Workload::PairsCross);
            measure!(ops, |n| {
                let share = n / PAIRS as u64;
                hosts
                    .produce(
                        targets
                            .iter()
                            .enumerate()
                            .map(|(i, t)| (i + shift, windows(t.clone(), share)))
                            .collect(),
                    )
                    .await;
            })
        }
        Workload::Ring => {
            let (done, mut finished) = mpsc::unbounded();
            let nodes: Vec<_> = (0..RING)
                .map(|i| {
                    let done = done.clone();
                    hosts.start(i, Node { next: None, done })
                })
                .collect();
            for (i, node) in nodes.iter().enumerate() {
                node.send(Link(nodes[(i + 1) % RING].clone()))
                    .await
                    .unwrap();
            }
            measure!(ops, |n| {
                for i in 0..TOKENS {
                    nodes[i as usize * RING / TOKENS as usize].do_send(Token(n / TOKENS));
                }
                for _ in 0..TOKENS {
                    finished.next().await.unwrap();
                }
            })
        }
        Workload::CpuEven | Workload::CpuSkewed => {
            let targets = hosts.counters(POOL).await;
            measure!(ops, |n| {
                let plan = plan(n, workload == Workload::CpuSkewed);
                hosts
                    .produce(
                        targets
                            .iter()
                            .cloned()
                            .zip(plan)
                            .enumerate()
                            .map(|(i, (target, share))| {
                                let producer = async move {
                                    for _ in 0..share {
                                        target.do_send(Work);
                                    }
                                    assert_eq!(target.send(Take).await.unwrap(), share);
                                };
                                (i, producer)
                            })
                            .collect(),
                    )
                    .await;
            })
        }
        Workload::Lifecycle => {
            measure!(ops, |n| {
                let mut left = n;
                while left > 0 {
                    let batch = left.min(1_000);
                    let (stopped, mut ended) = mpsc::unbounded();
                    let addrs: Vec<_> = (0..batch as usize)
                        .map(|i| {
                            let stopped = Some(stopped.clone());
                            hosts.start(i, Counter { total: 0, stopped })
                        })
                        .collect();
                    for answer in join_all(addrs.iter().map(|a| a.send(Take))).await {
                        answer.unwrap();
                    }
                    for addr in &addrs {
                        addr.do_send(Quit);
                    }
                    for _ in 0..batch {
                        ended.next().await.unwrap();
                    }
                    left -= batch;
                }
            })
        }
        Workload::Memory => {
            hosts.counters(1).await;
            let before = resident_bytes();
            let meter = Meter::start();
            let addrs = hosts.counters(ops as usize).await;
            let mut sample = meter.stop(ops);
            sample.bytes_per_actor = Some((resident_bytes() - before) as f64 / ops as f64);
            black_box(addrs);
            sample
        }
    }
}

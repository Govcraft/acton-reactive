//! The driver for frameworks that run on Tokio. Each implements [`Kit`]. Every
//! call is static, so the trait adds no dispatch to the measurements.

use futures::{channel::mpsc, future::join_all, StreamExt};
use std::future::Future;
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::{runtime::Builder, task::JoinHandle};

use crate::common::*;
use crate::measure;

pub type Done = mpsc::UnboundedSender<()>;

pub trait Kit: 'static {
    type Counter: Clone + Send + Sync + 'static;
    type Node: Clone + Send + Sync + 'static;
    type Hog;

    fn start() -> impl Future<Output = Self::Counter>;
    /// The idiomatic fire-and-forget send, including any wait for room.
    fn add(to: &Self::Counter, n: u64) -> impl Future<Output = ()> + Send;
    fn add_large(to: &Self::Counter, data: [u64; 32]) -> impl Future<Output = ()> + Send;
    fn work(to: &Self::Counter) -> impl Future<Output = ()> + Send;
    /// Ask for the count so far and reset it.
    fn take(from: &Self::Counter) -> impl Future<Output = u64> + Send;
    /// Finish once the actor has stopped.
    fn stop(actor: &Self::Counter) -> impl Future<Output = ()>;

    fn ring(size: usize, done: Done) -> impl Future<Output = Vec<Self::Node>>;
    fn token(to: &Self::Node, hops: u64) -> impl Future<Output = ()>;
    fn hog(stop: Arc<AtomicBool>, turns: Arc<AtomicU64>) -> impl Future<Output = Self::Hog>;
}

async fn counters<K: Kit>(count: usize) -> Vec<K::Counter> {
    let mut actors = Vec::with_capacity(count);
    for _ in 0..count {
        let actor = K::start().await;
        assert_eq!(K::take(&actor).await, 0);
        actors.push(actor);
    }
    actors
}

async fn windows<K: Kit>(target: K::Counter, n: u64) {
    let mut left = n;
    while left > 0 {
        let batch = left.min(WINDOW);
        for _ in 0..batch {
            K::add(&target, black_box(1)).await;
        }
        K::take(&target).await;
        left -= batch;
    }
}

async fn all(tasks: Vec<JoinHandle<()>>) {
    for task in tasks {
        task.await.unwrap();
    }
}

pub fn run<K: Kit>(workload: Workload, workers: usize, ops: u64) -> Sample {
    let runtime = if workers == 0 {
        Builder::new_current_thread().enable_all().build()
    } else {
        Builder::new_multi_thread()
            .worker_threads(workers)
            .enable_all()
            .build()
    };
    runtime.unwrap().block_on(drive::<K>(workload, ops))
}

async fn drive<K: Kit>(workload: Workload, ops: u64) -> Sample {
    match workload {
        Workload::Ask => {
            let target = counters::<K>(1).await.remove(0);
            measure!(ops, |n| {
                for _ in 0..n {
                    black_box(K::take(&target).await);
                }
            })
        }
        Workload::Latency | Workload::LatencyIdle | Workload::LatencyBusy => {
            let busy = workload == Workload::LatencyBusy;
            let targets = counters::<K>(if busy { PROBES } else { 1 }).await;
            let stop = Arc::new(AtomicBool::new(false));
            let turns = Arc::new(AtomicU64::new(0));
            let mut hogs = Vec::new();
            for _ in 0..if busy { HOGS } else { 0 } {
                hogs.push(K::hog(stop.clone(), turns.clone()).await);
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
                    black_box(K::take(target).await);
                    nanos.push(start.elapsed().as_nanos() as u64);
                }
            });
            check_hogs(busy, &turns, sample.wall);
            stop.store(true, Ordering::Relaxed);
            sample.percentiles = Some(percentiles(nanos));
            sample
        }
        Workload::Tell => {
            let target = counters::<K>(1).await.remove(0);
            measure!(ops, |n| {
                let mut left = n;
                while left > 0 {
                    let batch = left.min(WINDOW);
                    for _ in 0..batch {
                        K::add(&target, black_box(1)).await;
                    }
                    assert_eq!(K::take(&target).await, batch);
                    left -= batch;
                }
            })
        }
        Workload::TellLarge => {
            let target = counters::<K>(1).await.remove(0);
            measure!(ops, |n| {
                let mut left = n;
                while left > 0 {
                    let batch = left.min(WINDOW);
                    for _ in 0..batch {
                        K::add_large(&target, black_box([1; 32])).await;
                    }
                    assert_eq!(K::take(&target).await, batch);
                    left -= batch;
                }
            })
        }
        Workload::Burst => {
            let target = counters::<K>(1).await.remove(0);
            measure!(ops, |n| {
                for _ in 0..n {
                    K::add(&target, black_box(1)).await;
                }
                assert_eq!(K::take(&target).await, n);
            })
        }
        Workload::FanIn => {
            let target = counters::<K>(1).await.remove(0);
            measure!(ops, |n| {
                let share = n / PRODUCERS as u64;
                all((0..PRODUCERS)
                    .map(|_| tokio::spawn(windows::<K>(target.clone(), share)))
                    .collect())
                .await;
            })
        }
        Workload::Pairs | Workload::PairsCross => {
            let targets = counters::<K>(PAIRS).await;
            measure!(ops, |n| {
                let share = n / PAIRS as u64;
                all(targets
                    .iter()
                    .map(|t| tokio::spawn(windows::<K>(t.clone(), share)))
                    .collect())
                .await;
            })
        }
        Workload::Ring => {
            let (done, mut finished) = mpsc::unbounded();
            let nodes = K::ring(RING, done).await;
            measure!(ops, |n| {
                for i in 0..TOKENS {
                    K::token(&nodes[i as usize * RING / TOKENS as usize], n / TOKENS).await;
                }
                for _ in 0..TOKENS {
                    finished.next().await.unwrap();
                }
            })
        }
        Workload::CpuEven | Workload::CpuSkewed => {
            let targets = counters::<K>(POOL).await;
            measure!(ops, |n| {
                let plan = plan(n, workload == Workload::CpuSkewed);
                all(targets
                    .iter()
                    .cloned()
                    .zip(plan)
                    .map(|(target, share)| {
                        tokio::spawn(async move {
                            for _ in 0..share {
                                K::work(&target).await;
                            }
                            assert_eq!(K::take(&target).await, share);
                        })
                    })
                    .collect())
                .await;
            })
        }
        Workload::Lifecycle => {
            measure!(ops, |n| {
                let mut left = n;
                while left > 0 {
                    let batch = left.min(1_000);
                    let mut actors = Vec::with_capacity(batch as usize);
                    for _ in 0..batch {
                        actors.push(K::start().await);
                    }
                    join_all(actors.iter().map(K::take)).await;
                    join_all(actors.iter().map(K::stop)).await;
                    left -= batch;
                }
            })
        }
        Workload::Memory => {
            counters::<K>(1).await;
            let before = resident_bytes();
            let meter = Meter::start();
            let actors = counters::<K>(ops as usize).await;
            let mut sample = meter.stop(ops);
            sample.bytes_per_actor = Some((resident_bytes() - before) as f64 / ops as f64);
            black_box(actors);
            sample
        }
    }
}

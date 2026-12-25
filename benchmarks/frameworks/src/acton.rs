//! The Acton side. Uses the documented handler for each job and the
//! runtime's defaults, including the 512-message inbox.

use acton_reactive::prelude::*;
use acton_reactive::runtime::{Builder, Runtime};
use futures::{channel::mpsc, future::join_all, StreamExt};
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use crate::common::*;
use crate::measure;

#[acton_actor]
struct Counter {
    total: u64,
}

#[acton_message]
struct Add(u64);

#[acton_message]
struct AddLarge([u64; 32]);

#[acton_message]
struct Work;

/// Return the count so far and reset it.
#[acton_message]
struct Take;

impl Request for Take {
    type Response = u64;
}

#[acton_actor]
struct Node {
    next: Option<ActorHandle>,
}

#[acton_message]
struct Token(u64);

fn new_actor<M: Default + Send + std::fmt::Debug + 'static>(
    app: &mut ActorRuntime,
) -> ManagedActor<Idle, M> {
    // Same path as the default unless the environment asks for another size.
    if std::env::var_os("INBOX").is_none() {
        return app.new_actor::<M>();
    }
    let config = ActorConfig::new_with_name("sized")
        .unwrap()
        .with_inbox_capacity(inbox());
    app.new_actor_with_config::<M>(config)
}

async fn counter(app: &mut ActorRuntime) -> ActorHandle {
    let mut actor = new_actor::<Counter>(app);
    actor.mutate_on_sync::<Add>(|actor, ctx| actor.model.total += ctx.message().0);
    actor.mutate_on_sync::<AddLarge>(|actor, ctx| actor.model.total += ctx.message().0[31]);
    actor.mutate_on_sync::<Work>(|actor, _| {
        compute();
        actor.model.total += 1;
    });
    actor.mutate_on::<Take>(|actor, ctx| {
        let reply = ctx.reply_envelope();
        let total = std::mem::take(&mut actor.model.total);
        Reply::pending(async move { reply.send(total).await })
    });
    let handle = actor.start().await;
    assert_eq!(handle.ask(Take).await.unwrap(), 0);
    handle
}

async fn counters(app: &mut ActorRuntime, count: usize) -> Vec<ActorHandle> {
    let mut handles = Vec::with_capacity(count);
    for _ in 0..count {
        handles.push(counter(app).await);
    }
    handles
}

/// Every window ends with a request, so all its messages were handled.
async fn windows(target: ActorHandle, n: u64) {
    let mut left = n;
    while left > 0 {
        let batch = left.min(WINDOW);
        for _ in 0..batch {
            target.send(Add(black_box(1))).await;
        }
        target.ask(Take).await.unwrap();
        left -= batch;
    }
}

async fn all(tasks: Vec<acton_reactive::runtime::task::JoinHandle<()>>) {
    for task in tasks {
        task.await.unwrap();
    }
}

pub fn run(workload: Workload, workers: usize, ops: u64) -> Sample {
    let runtime = if workers == 0 {
        Builder::new_current_thread()
    } else {
        Builder::new_multi_thread().worker_threads(workers)
    }
    .build()
    .unwrap();
    runtime.block_on(async {
        let mut app = ActonApp::launch_async().await;
        let sample = drive(&runtime, &mut app, workload, ops).await;
        if workload != Workload::Memory {
            app.shutdown_all().await.unwrap();
        }
        sample
    })
}

async fn drive(rt: &Runtime, app: &mut ActorRuntime, workload: Workload, ops: u64) -> Sample {
    match workload {
        Workload::Ask => {
            let target = counter(app).await;
            measure!(ops, |n| {
                for _ in 0..n {
                    black_box(target.ask(Take).await.unwrap());
                }
            })
        }
        Workload::Latency | Workload::LatencyIdle | Workload::LatencyBusy => {
            let busy = workload == Workload::LatencyBusy;
            let targets = counters(app, if busy { PROBES } else { 1 }).await;
            let stop = Arc::new(AtomicBool::new(false));
            let turns = Arc::new(AtomicU64::new(0));
            for _ in 0..if busy { HOGS } else { 0 } {
                let mut hog = app.new_actor::<Counter>();
                let stop = stop.clone();
                let turns = turns.clone();
                hog.mutate_on::<Work>(move |actor, _| {
                    compute();
                    turns.fetch_add(1, Ordering::Relaxed);
                    if stop.load(Ordering::Relaxed) {
                        return Reply::ready();
                    }
                    let me = actor.handle().clone();
                    Reply::pending(async move { me.send(Work).await })
                });
                hog.start().await.send(Work).await;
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
                    black_box(target.ask(Take).await.unwrap());
                    nanos.push(start.elapsed().as_nanos() as u64);
                }
            });
            check_hogs(busy, &turns, sample.wall);
            stop.store(true, Ordering::Relaxed);
            sample.percentiles = Some(percentiles(nanos));
            sample
        }
        Workload::Tell => {
            let target = counter(app).await;
            measure!(ops, |n| {
                let mut left = n;
                while left > 0 {
                    let batch = left.min(WINDOW);
                    for _ in 0..batch {
                        target.send(Add(black_box(1))).await;
                    }
                    assert_eq!(target.ask(Take).await.unwrap(), batch);
                    left -= batch;
                }
            })
        }
        Workload::TellLarge => {
            let target = counter(app).await;
            measure!(ops, |n| {
                let mut left = n;
                while left > 0 {
                    let batch = left.min(WINDOW);
                    for _ in 0..batch {
                        target.send(AddLarge(black_box([1; 32]))).await;
                    }
                    assert_eq!(target.ask(Take).await.unwrap(), batch);
                    left -= batch;
                }
            })
        }
        Workload::Burst => {
            let target = counter(app).await;
            measure!(ops, |n| {
                for _ in 0..n {
                    target.send(Add(black_box(1))).await;
                }
                assert_eq!(target.ask(Take).await.unwrap(), n);
            })
        }
        Workload::FanIn => {
            let target = counter(app).await;
            measure!(ops, |n| {
                let share = n / PRODUCERS as u64;
                all((0..PRODUCERS)
                    .map(|_| rt.spawn(windows(target.clone(), share)))
                    .collect())
                .await;
            })
        }
        Workload::Pairs | Workload::PairsCross => {
            let targets = counters(app, PAIRS).await;
            measure!(ops, |n| {
                let share = n / PAIRS as u64;
                all(targets
                    .iter()
                    .map(|t| rt.spawn(windows(t.clone(), share)))
                    .collect())
                .await;
            })
        }
        Workload::Ring => {
            let (done, mut finished) = mpsc::unbounded();
            let mut nodes: Vec<_> = (0..RING).map(|_| app.new_actor::<Node>()).collect();
            let handles: Vec<_> = nodes.iter().map(|n| n.handle().clone()).collect();
            for (i, mut node) in nodes.drain(..).enumerate() {
                node.model.next = Some(handles[(i + 1) % RING].clone());
                let done = done.clone();
                node.mutate_on::<Token>(move |actor, ctx| {
                    let left = ctx.message().0;
                    if left == 0 {
                        done.unbounded_send(()).unwrap();
                        return Reply::ready();
                    }
                    let next = actor.model.next.clone().unwrap();
                    Reply::pending(async move { next.send(Token(left - 1)).await })
                });
                node.start().await;
            }
            measure!(ops, |n| {
                for i in 0..TOKENS {
                    let start = &handles[i as usize * RING / TOKENS as usize];
                    start.send(Token(n / TOKENS)).await;
                }
                for _ in 0..TOKENS {
                    finished.next().await.unwrap();
                }
            })
        }
        Workload::CpuEven | Workload::CpuSkewed => {
            let targets = counters(app, POOL).await;
            measure!(ops, |n| {
                let plan = plan(n, workload == Workload::CpuSkewed);
                all(targets
                    .iter()
                    .zip(plan)
                    .map(|(target, share)| {
                        let target = target.clone();
                        rt.spawn(async move {
                            for _ in 0..share {
                                target.send(Work).await;
                            }
                            assert_eq!(target.ask(Take).await.unwrap(), share);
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
                    let mut handles = Vec::with_capacity(batch as usize);
                    for _ in 0..batch {
                        let mut actor = app.new_actor::<Counter>();
                        actor.mutate_on::<Take>(|actor, ctx| {
                            let reply = ctx.reply_envelope();
                            let total = actor.model.total;
                            Reply::pending(async move { reply.send(total).await })
                        });
                        handles.push(actor.start().await);
                    }
                    for answer in join_all(handles.iter().map(|h| h.ask(Take))).await {
                        answer.unwrap();
                    }
                    for stopped in join_all(handles.iter().map(|h| h.stop())).await {
                        stopped.unwrap();
                    }
                    left -= batch;
                }
            })
        }
        Workload::Memory => {
            counter(app).await;
            let before = resident_bytes();
            let meter = Meter::start();
            let handles = counters(app, ops as usize).await;
            let mut sample = meter.stop(ops);
            sample.bytes_per_actor = Some((resident_bytes() - before) as f64 / ops as f64);
            black_box(handles);
            sample
        }
    }
}

//! Keep an application alive through each timed loop. Count the last
//! handler, including its reply or acknowledgement, before stopping time.
use super::engine::{mpsc, Runtime};
use acton_reactive::prelude::*;
use criterion::{measurement::WallTime, BenchmarkGroup, Throughput};
use std::{
    hint::black_box,
    time::{Duration, Instant},
};

const BATCH: u64 = 2_048;
const LANES: usize = 8;
const PUBLICATIONS: u64 = 128;

#[acton_actor]
struct Counter {
    total: u64,
}

#[acton_message]
struct Increment(u64);

#[acton_message]
struct Take;

impl Request for Take {
    type Response = u64;
}

async fn create_counter(system: &mut ActorRuntime) -> ActorHandle {
    let mut actor = system.new_actor::<Counter>();
    actor.mutate_on_sync::<Increment>(|actor, ctx| {
        actor.model.total += ctx.message().0;
    });
    actor.mutate_on::<Take>(|actor, ctx| {
        let reply = ctx.reply_envelope();
        let count = std::mem::take(&mut actor.model.total);
        Reply::pending(async move { reply.send(count).await })
    });
    let handle = actor.start().await;
    assert_eq!(handle.ask(Take).await.unwrap(), 0);
    handle
}

async fn relay(system: &mut ActorRuntime, target: ActorHandle) -> ActorHandle {
    let mut proxy = system.new_actor::<Counter>();
    proxy.mutate_on::<Take>(move |_, ctx| {
        let target = target.clone();
        let reply = ctx.reply_envelope();
        Reply::pending(async move {
            let value = target.ask(Take).await.unwrap();
            reply.send(value).await;
        })
    });
    let handle = proxy.start().await;
    assert_eq!(handle.ask(Take).await.unwrap(), 0);
    handle
}

async fn requests(n: u64, nested: bool) -> Duration {
    let mut system = ActonApp::launch_async().await;
    let mut counter = create_counter(&mut system).await;
    if nested {
        counter = relay(&mut system, counter).await;
    }
    let start = Instant::now();
    for _ in 0..n {
        assert_eq!(counter.ask(Take).await.unwrap(), 0);
    }
    let elapsed = start.elapsed();
    system.shutdown_all().await.unwrap();
    elapsed
}

async fn send_batch(handle: &ActorHandle, count: u64) {
    for _ in 0..count {
        handle.send(Increment(black_box(1))).await;
    }
    assert_eq!(handle.ask(Take).await.unwrap(), count);
}

async fn sends(runtime: &Runtime, n: u64, lanes: usize, parallel: bool) -> Duration {
    let mut system = ActonApp::launch_async().await;
    let mut handles = Vec::with_capacity(lanes);
    for _ in 0..lanes {
        handles.push(create_counter(&mut system).await);
    }
    let per_actor = BATCH / lanes as u64;
    let start = Instant::now();
    if parallel {
        // One producer per mailbox, amortized across the sample.
        let tasks: Vec<_> = handles
            .into_iter()
            .map(|handle| {
                runtime.spawn(async move {
                    for _ in 0..n {
                        send_batch(&handle, per_actor).await;
                    }
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
    } else if lanes == 1 {
        for _ in 0..n {
            send_batch(&handles[0], BATCH).await;
        }
    } else {
        for _ in 0..n {
            for _ in 0..per_actor {
                for handle in &handles {
                    handle.send(Increment(black_box(1))).await;
                }
            }
            for handle in &handles {
                assert_eq!(handle.ask(Take).await.unwrap(), per_actor);
            }
        }
    }
    let elapsed = start.elapsed();
    system.shutdown_all().await.unwrap();
    elapsed
}

async fn broadcasts(n: u64) -> Duration {
    let mut system = ActonApp::launch_async().await;
    let (ack, mut received) = mpsc::channel(LANES);
    for lane in 0..LANES {
        let mut subscriber = system.new_actor::<Counter>();
        let tx = ack.clone();
        subscriber.mutate_on_sync::<Increment>(move |actor, ctx| {
            actor.model.total += ctx.message().0;
            if actor.model.total == PUBLICATIONS {
                actor.model.total = 0;
                tx.try_send(lane).unwrap();
            }
        });
        subscriber.start().await.subscribe::<Increment>().await;
    }
    drop(ack);
    let broker = system.broker();
    let mut publish = async || {
        for _ in 0..PUBLICATIONS {
            broker
                .send(BrokerRequest::new(Increment(black_box(1))))
                .await;
        }
        let mut seen = [false; LANES];
        for _ in 0..LANES {
            let lane = received.recv().await.unwrap();
            assert!(!std::mem::replace(&mut seen[lane], true));
        }
    };
    // Subscriptions are enqueued through the same broker. Drain a real
    // publication batch before the timer to establish readiness.
    publish().await;
    let start = Instant::now();
    for _ in 0..n {
        publish().await;
    }
    let elapsed = start.elapsed();
    system.shutdown_all().await.unwrap();
    elapsed
}

async fn lifecycle(n: u64) -> Duration {
    // Avoid growing v10's root registry across iterations. A fresh system
    // bounds the sample without timing its own startup and shutdown.
    let mut elapsed = Duration::ZERO;
    for _ in 0..n {
        let mut system = ActonApp::launch_async().await;
        let start = Instant::now();
        let handle = system.new_actor::<Counter>().start().await;
        handle.stop().await.unwrap();
        elapsed += start.elapsed();
        system.shutdown_all().await.unwrap();
    }
    elapsed
}

pub fn measure(group: &mut BenchmarkGroup<'_, WallTime>, runtime: &Runtime) {
    group.throughput(Throughput::Elements(1));
    for (name, nested) in [("ask", false), ("relay_ask", true)] {
        group.bench_function(name, |bench| {
            bench.iter_custom(|n| runtime.block_on(requests(n, nested)));
        });
    }
    group.throughput(Throughput::Elements(BATCH));
    for (name, lanes, parallel) in [
        ("send", 1, false),
        ("round_robin", LANES, false),
        ("parallel", LANES, true),
    ] {
        group.bench_function(name, |bench| {
            bench.iter_custom(|n| runtime.block_on(sends(runtime, n, lanes, parallel)));
        });
    }
    group.throughput(Throughput::Elements(LANES as u64 * PUBLICATIONS));
    group.bench_function("broadcast", |bench| {
        bench.iter_custom(|n| runtime.block_on(broadcasts(n)));
    });
    group.throughput(Throughput::Elements(1));
    group.bench_function("start_stop", |bench| {
        bench.iter_custom(|n| runtime.block_on(lifecycle(n)));
    });
}

//! Keep the same ordered handlers and completion checks as the scheduler benchmark.
use crate::{Experiment, Sample};
use acton_reactive::prelude::{
    ActonApp, ActorConfig, ActorHandle, ActorHandleInterface, ActorRuntime, Behavior, Broadcaster,
    BrokerRequest, FlushBroadcasts, Idle, ManagedActor, Reply, Request, Subscribable,
    SupervisionStrategy,
};
use acton_reactive::runtime::{self, Runtime};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const CASES: &[&str] = &[
    "systems",
    "subscribed",
    "roots",
    "roots_stopped",
    "roots_survivor",
    "wide",
    "hooked",
    "shared",
    "supervised",
    "watched",
    "families",
    "find_small",
    "find_wide",
    "lifecycle",
    "clone",
    "send",
    "send_warm",
    "send_only",
    "send_16",
    "send_128",
    "read_sync",
    "read_ready",
    "read_async",
    "read_warm",
    "read_yield",
    "read_delayed",
    "ask",
    "ask_bytes",
    "relay",
    "broadcast",
    "broadcast_warm",
    "publish",
    "subscriptions",
    "spawn",
    "tasks",
    "tasks_joined",
    "tokens_flat",
    "tokens_deep",
    "channel",
];

#[derive(Debug, Default)]
struct Counter(u64);

#[derive(Debug, Clone, Copy)]
struct Increment(u64);

#[derive(Debug, Clone)]
struct Take;

impl Request for Take {
    type Response = u64;
}

#[derive(Debug, Clone)]
struct Bytes(Vec<u8>);

impl Request for Bytes {
    type Response = Vec<u8>;
}

fn configure(actor: &mut ManagedActor<Idle, Counter>) {
    actor.mutate_on_sync::<Increment>(|state, ctx| {
        state.model.0 += ctx.message().0;
    });
    register_take(actor);
}

fn register_take(actor: &mut ManagedActor<Idle, Counter>) {
    actor.mutate_on::<Take>(|state, ctx| {
        let reply = ctx.reply_envelope();
        let value = std::mem::take(&mut state.model.0);
        Reply::pending(async move { reply.send(value).await })
    });
}

// Exercise the indexed dispatch path with sixteen distinct message types.
// The final registration must still work alongside the original request.
fn configure_wide(actor: &mut ManagedActor<Idle, Counter>, hooks: bool) {
    macro_rules! register {
        ($($n:literal),*) => {$(
            actor.mutate_on_sync::<[u8; $n]>(|state, _| state.model.0 += $n);
        )*};
    }
    register!(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14);
    if hooks {
        actor
            .before_start(|_| async {})
            .after_start(|_| async {})
            .before_stop(|_| async {})
            .after_stop(|_| async {});
    }
}

async fn counter(app: &mut ActorRuntime) -> ActorHandle {
    let mut actor = app.new_actor::<Counter>();
    configure(&mut actor);
    actor.start().await
}

// A mutation at the end is a barrier for all the read-only futures.
async fn reader(app: &mut ActorRuntime, case: &str) -> ActorHandle {
    let mut actor = app.new_actor::<Counter>();
    let result = Arc::new(AtomicU64::new(0));
    let sum = Arc::clone(&result);
    if case == "read_sync" {
        actor.act_on_sync::<Increment>(move |_, ctx| {
            sum.fetch_add(ctx.message().0, Ordering::Relaxed);
        });
    } else if case == "read_ready" {
        actor.act_on::<Increment>(move |_, ctx| {
            sum.fetch_add(ctx.message().0, Ordering::Relaxed);
            Reply::ready()
        });
    } else if matches!(case, "read_yield" | "read_delayed") {
        let yields = if case == "read_yield" { 1 } else { 3 };
        actor.act_on::<Increment>(move |_, ctx| {
            let sum = Arc::clone(&sum);
            let delta = ctx.message().0;
            Reply::pending(async move {
                for _ in 0..yields {
                    runtime::task::yield_now().await;
                }
                sum.fetch_add(delta, Ordering::Relaxed);
            })
        });
    } else {
        actor.act_on::<Increment>(move |_, ctx| {
            let sum = Arc::clone(&sum);
            let delta = ctx.message().0;
            Reply::pending(async move {
                sum.fetch_add(delta, Ordering::Relaxed);
            })
        });
    }
    actor.mutate_on::<Take>(move |_, ctx| {
        let reply = ctx.reply_envelope();
        let value = result.swap(0, Ordering::Relaxed);
        Reply::pending(async move { reply.send(value).await })
    });
    actor.start().await
}

async fn verify(actor: &ActorHandle, expected: u64) {
    assert_eq!(actor.ask(Take).await.expect("get count"), expected);
}

pub async fn warm(app: &mut ActorRuntime) {
    let actor = counter(app).await;
    verify(&actor, 0).await;
    actor.stop().await.expect("stop warmup actor");
    app.broker()
        .ask(FlushBroadcasts)
        .await
        .expect("flush warmup");
    // A successful ask can cancel its deadline before the clock thread has
    // even started. Let it fire once so its startup allocations stay out.
    runtime::time::sleep(Duration::from_millis(2)).await;
}

async fn population(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    // The caller's storage for counters and observers is outside the measured region.
    let mut counters = Vec::with_capacity(run.count as usize);
    let mut observers = Vec::with_capacity(run.count as usize);
    let supervised = matches!(run.name.as_str(), "supervised" | "watched");
    let parent = if supervised {
        Some(
            app.new_supervisor::<Counter>(SupervisionStrategy::OneForOne)
                .start()
                .await,
        )
    } else {
        None
    };
    let profile = run.begin();
    let wide = matches!(run.name.as_str(), "wide" | "hooked");
    let behavior = (supervised || run.name == "shared").then(|| Behavior::new(configure));
    for i in 0..run.count {
        let handle = if let Some(supervisor) = &parent {
            let config =
                ActorConfig::for_supervised_child(format!("counter-{i}"), supervisor.clone(), None)
                    .expect("configure supervised child");
            let handlers = behavior.clone().expect("shared child behavior");
            let mut child = supervisor
                .supervise_with::<Counter, _>(app, config, move |actor| {
                    actor.follow(&handlers);
                })
                .await
                .expect("register supervised child");
            let handle = child.wait_running().await.expect("child ready");
            if run.name == "watched" {
                observers.push(child);
            }
            handle
        } else {
            let mut actor = app.new_actor::<Counter>();
            if let Some(handlers) = &behavior {
                actor.follow(handlers);
            } else {
                configure(&mut actor);
            }
            if wide {
                configure_wide(&mut actor, run.name == "hooked");
            }
            actor.start().await
        };
        if wide {
            handle.send([0_u8; 14]).await;
        }
        verify(&handle, if wide { 14 } else { 0 }).await;
        counters.push(handle);
    }
    // A final turn lets the most recently started task return to its receive loop.
    runtime::task::yield_now().await;
    black_box((&counters, &observers));
    run.sample(profile, u64::from(run.count))
}

// A separate parent for every child exposes per-parent costs that disappear
// when one supervisor shares its registry across thousands of children.
async fn families(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    let mut handles = Vec::with_capacity(run.count as usize);
    let profile = run.begin();
    for _ in 0..run.count {
        let parent = counter(app).await;
        let mut child = app.new_actor::<Counter>();
        configure(&mut child);
        let child = parent.start_child(child).await.expect("start child");
        // The parent's request follows registration in the same inbox.
        verify(&parent, 0).await;
        verify(&child, 0).await;
        handles.push((parent, child));
    }
    runtime::task::yield_now().await;
    black_box(&handles);
    run.sample(profile, u64::from(run.count))
}

async fn find_child(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    let parent = counter(app).await;
    let width = if run.name == "find_small" { 1 } else { 64 };
    let mut children = Vec::with_capacity(width);
    for _ in 0..width {
        let child = parent
            .start_child(app.new_actor::<Counter>())
            .await
            .expect("adopt");
        children.push((child.id(), child));
    }
    verify(&parent, 0).await;
    let profile = run.begin();
    for (id, expected) in children.iter().cycle().take(run.count as usize) {
        assert_eq!(parent.find_child(black_box(id)).as_ref(), Some(expected));
    }
    run.sample(profile, u64::from(run.count))
}

// Check the completed batch without allocating a request or its reply.
async fn send_only(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    let delivered = Arc::new(AtomicU64::new(0));
    let observed = delivered.clone();
    let mut actor = app.new_actor::<Counter>();
    actor.mutate_on_sync::<Increment>(move |state, ctx| {
        state.model.0 += ctx.message().0;
        observed.store(state.model.0, Ordering::Relaxed);
    });
    register_take(&mut actor);
    let handle = actor.start().await;
    send_batch(&handle, Increment(1), run.count).await;
    delivered.store(0, Ordering::Relaxed);
    let profile = run.begin();
    for _ in 0..run.count {
        handle.send(black_box(Increment(1))).await;
    }
    // One turn per message suffices even with a turn budget of one.
    for _ in 0..=run.count {
        if delivered.load(Ordering::Relaxed) == u64::from(run.count) {
            break;
        }
        runtime::task::yield_now().await;
    }
    assert_eq!(delivered.load(Ordering::Relaxed), u64::from(run.count));
    run.sample(profile, u64::from(run.count))
}

async fn send_batch<M: acton_reactive::prelude::ActonMessage + Copy>(
    handle: &ActorHandle,
    message: M,
    count: u32,
) {
    for _ in 0..count {
        handle.send(black_box(message)).await;
    }
    verify(handle, u64::from(count)).await;
}

// Fixed arrays have no allocation of their own. Any per-message heap
// cost comes from delivery. Check the last byte to verify the full width.
async fn fixed_batch<const N: usize>(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    let mut actor = app.new_actor::<Counter>();
    actor.mutate_on_sync::<[u8; N]>(|state, ctx| {
        state.model.0 += u64::from(ctx.message()[N - 1]);
    });
    register_take(&mut actor);
    let handle = actor.start().await;
    let mut message = [0; N];
    message[N - 1] = 1_u8;
    send_batch(&handle, message, run.count).await;
    let profile = run.begin();
    send_batch(&handle, message, run.count).await;
    run.sample(profile, u64::from(run.count))
}

async fn traffic(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    let handle = if run.name == "relay" {
        let target = counter(app).await;
        let mut relay = app.new_actor::<Counter>();
        relay.mutate_on::<Take>(move |_, ctx| {
            let target = target.clone();
            let reply = ctx.reply_envelope();
            Reply::pending(async move {
                let value = target.ask(Take).await.expect("relay request");
                reply.send(value).await;
            })
        });
        relay.start().await
    } else if run.name.starts_with("read_") {
        reader(app, &run.name).await
    } else {
        counter(app).await
    };
    verify(&handle, 0).await;
    if matches!(run.name.as_str(), "send_warm" | "read_warm") {
        send_batch(&handle, Increment(1), run.count).await;
    }
    let profile = run.begin();
    match run.name.as_str() {
        case if case.starts_with("read_") || matches!(case, "send" | "send_warm") => {
            send_batch(&handle, Increment(1), run.count).await;
        }
        "clone" => {
            for _ in 0..run.count {
                drop(black_box(handle.clone()));
            }
        }
        _ => {
            for _ in 0..run.count {
                verify(&handle, 0).await;
            }
        }
    }
    run.sample(profile, u64::from(run.count))
}

async fn ask_bytes(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    // One allocation for the caller's payload and one for the actor's response.
    // Any other 4 KiB buffer in the profile is an additional copy.
    let mut actor = app.new_actor::<Counter>();
    actor.mutate_on::<Bytes>(|_, ctx| {
        let reply = ctx.reply_envelope();
        let request = &ctx.message().0;
        let response = vec![request[0] + 1; request.len()];
        Reply::pending(async move { reply.send(response).await })
    });
    let handle = actor.start().await;
    let exchange = async || {
        let answer = handle.ask(Bytes(vec![41; 4096])).await.expect("reply");
        assert_eq!(answer, [42; 4096]);
    };
    exchange().await;
    let profile = run.begin();
    for _ in 0..run.count {
        exchange().await;
    }
    run.sample(profile, u64::from(run.count))
}

async fn broadcast(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    const SUBSCRIBERS: u64 = 8;
    let mut counters = Vec::new();
    for _ in 0..SUBSCRIBERS {
        let handle = counter(app).await;
        handle.subscribe::<Increment>().await;
        counters.push(handle);
    }
    let broker = app.broker();
    let publish = async |count: u32| {
        for _ in 0..count {
            if run.name == "publish" {
                broker.broadcast(Increment(1)).await;
            } else {
                broker.send(BrokerRequest::new(Increment(1))).await;
            }
        }
        broker.ask(FlushBroadcasts).await.expect("flush broadcasts");
        for handle in &counters {
            verify(handle, u64::from(count)).await;
        }
    };
    publish(if run.name == "broadcast" {
        1
    } else {
        run.count
    })
    .await;
    let profile = run.begin();
    publish(run.count).await;
    run.sample(profile, u64::from(run.count) * SUBSCRIBERS)
}

async fn systems(run: &Experiment) -> Sample {
    let mut apps = Vec::with_capacity(run.count as usize);
    let profile = run.begin();
    for _ in 0..run.count {
        let mut app = ActonApp::launch_async().await;
        let broker = app.broker();
        if run.name == "subscribed" {
            let actor = counter(&mut app).await;
            actor.subscribe::<Increment>().await;
            broker.broadcast(Increment(1)).await;
            broker.ask(FlushBroadcasts).await.expect("flush broadcasts");
            verify(&actor, 1).await;
        } else {
            broker.ask(FlushBroadcasts).await.expect("start broker");
        }
        apps.push(app);
    }
    let result = run.sample(profile, u64::from(run.count));
    for mut app in apps {
        app.shutdown_all().await.expect("stop application");
    }
    result
}

async fn roots_stopped(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    let mut actors = Vec::with_capacity(run.count as usize);
    let profile = run.begin();
    for _ in 0..run.count {
        actors.push(counter(app).await);
    }
    for handle in &actors {
        verify(handle, 0).await;
    }
    assert_eq!(app.actor_count(), actors.len());
    // Keep the last, highest-indexed actor and retire all the earlier ones.
    let survivor = (run.name == "roots_survivor").then(|| actors.pop().expect("one root"));
    for handle in actors {
        handle.stop().await.expect("stop root");
    }
    assert_eq!(app.actor_count(), usize::from(survivor.is_some()));
    if let Some(live) = survivor {
        verify(&live, 0).await;
    }
    run.sample(profile, u64::from(run.count))
}

async fn subscriptions(run: &Experiment, app: &mut ActorRuntime) -> Sample {
    let actor = counter(app).await;
    let broker = app.broker();
    let cycle = async || {
        for _ in 0..run.count {
            actor.subscribe::<Increment>().await;
            actor.unsubscribe_async::<Increment>().await;
        }
        broker.ask(FlushBroadcasts).await.expect("subscriptions");
    };
    cycle().await;
    let profile = run.begin();
    cycle().await;
    let result = run.sample(profile, u64::from(run.count));
    // The final unsubscribe must have taken effect. Subscribing again
    // must still deliver the next publication exactly once.
    broker.broadcast(Increment(100)).await;
    actor.subscribe::<Increment>().await;
    broker.broadcast(Increment(1)).await;
    broker.ask(FlushBroadcasts).await.expect("flush broadcasts");
    verify(&actor, 1).await;
    result
}

fn tokens(run: &Experiment) -> Sample {
    let root = runtime::sync::CancellationToken::new();
    let mut children = Vec::with_capacity(run.count as usize);
    let profile = run.begin();
    for _ in 0..run.count {
        let parent = if run.name == "tokens_deep" {
            children.last().unwrap_or(&root)
        } else {
            &root
        };
        children.push(parent.child_token());
    }
    let sample = run.sample(profile, u64::from(run.count));
    root.cancel();
    assert!(children
        .iter()
        .all(runtime::sync::CancellationToken::is_cancelled));
    sample
}

async fn channel(run: &Experiment, runtime: &Runtime) -> Sample {
    let count = run.count;
    let (tx, mut rx) = runtime::mpsc::channel(64);
    let task = runtime.spawn(async move {
        for expected in 0..count {
            assert_eq!(rx.recv().await, Some(expected));
        }
    });
    let profile = run.begin();
    for i in 0..count {
        tx.send(i).await.expect("send through channel");
    }
    task.await.expect("complete all receives");
    run.sample(profile, u64::from(count))
}

async fn tasks(run: &Experiment, runtime: &Runtime) -> Sample {
    // The current-thread runtime cannot poll these jobs until we yield.
    // Keep the caller's join handles out of the measured allocations.
    let mut handles = Vec::with_capacity(run.count as usize);
    let profile = run.begin();
    for i in 0..run.count {
        handles.push(runtime.spawn(async move { black_box(i) }));
    }
    let units = u64::from(run.count);
    let join = async move {
        for (i, task) in handles.into_iter().enumerate() {
            assert_eq!(task.await.expect("join task") as usize, i);
        }
    };
    if run.name == "tasks" {
        let queued = run.sample(profile, units);
        join.await;
        queued
    } else {
        join.await;
        run.sample(profile, units)
    }
}

pub async fn measure(run: &Experiment, app: &mut ActorRuntime, runtime: &Runtime) -> Sample {
    match run.name.as_str() {
        "systems" | "subscribed" => systems(run).await,
        "roots_stopped" | "roots_survivor" => roots_stopped(run, app).await,
        "roots" | "wide" | "hooked" | "shared" | "supervised" | "watched" => {
            population(run, app).await
        }
        "broadcast" | "broadcast_warm" | "publish" => broadcast(run, app).await,
        "subscriptions" => subscriptions(run, app).await,
        "families" => families(run, app).await,
        "find_small" | "find_wide" => find_child(run, app).await,
        "send_only" => send_only(run, app).await,
        "send_16" => fixed_batch::<16>(run, app).await,
        "send_128" => fixed_batch::<128>(run, app).await,
        "ask_bytes" => ask_bytes(run, app).await,
        "tokens_flat" | "tokens_deep" => tokens(run),
        "channel" => channel(run, runtime).await,
        "tasks" | "tasks_joined" => tasks(run, runtime).await,
        "lifecycle" => {
            let profile = run.begin();
            for _ in 0..run.count {
                app.new_actor::<Counter>()
                    .start()
                    .await
                    .stop()
                    .await
                    .expect("stop actor");
            }
            app.broker()
                .ask(FlushBroadcasts)
                .await
                .expect("drain retirement messages");
            run.sample(profile, u64::from(run.count))
        }
        "spawn" => {
            let profile = run.begin();
            for i in 0..run.count {
                assert_eq!(
                    runtime
                        .spawn(async move { black_box(i) })
                        .await
                        .expect("join task"),
                    i
                );
            }
            run.sample(profile, u64::from(run.count))
        }
        _ => traffic(run, app).await,
    }
}

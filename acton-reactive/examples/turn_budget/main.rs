//! Measure how long a ready actor can keep another task waiting.
//! Run with `cargo run --release -p acton-reactive --example turn_budget`.
//! This is a scheduling observation on a single runtime thread. Different
//! hosts can choose a different next task after a yield.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use acton_reactive::prelude::*;
use futures_channel::oneshot;

const MESSAGES: usize = 16_384;

#[acton_actor]
struct Counter {
    first: Option<oneshot::Sender<Instant>>,
    last: Option<oneshot::Sender<Instant>>,
}

#[acton_message]
struct Increment;

#[acton_main(flavor = "current_thread")]
async fn main() {
    for limit in [1, 8, 32, 64, 128] {
        let budget = TurnBudget::new(limit).expect("positive turn limit");
        measure(budget).await;
    }
}

async fn measure(budget: TurnBudget) {
    let mut runtime = ActonApp::launch_async().await;
    let config = ActorConfig::new_with_name("counter")
        .expect("valid actor name")
        .with_inbox_capacity(MESSAGES)
        .with_turn_budget(budget);
    let mut actor = runtime.new_actor_with_config::<Counter>(config);
    let handled = Arc::new(AtomicUsize::new(0));
    let progress = handled.clone();
    let (first_tx, first_rx) = oneshot::channel();
    let (last_tx, last_rx) = oneshot::channel();
    actor.model.first = Some(first_tx);
    actor.model.last = Some(last_tx);
    actor.mutate_on::<Increment>(move |actor, _| {
        let count = progress.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(first) = actor.model.first.take() {
            first.send(Instant::now()).expect("observer is waiting");
        }
        if count == MESSAGES {
            let last = actor.model.last.take().expect("final message");
            last.send(Instant::now()).expect("observer is waiting");
        }
        Reply::ready()
    });

    // Prefill the inbox so the producer cannot be the bottleneck. Sending
    // more than its capacity before starting the actor would block here.
    for _ in 0..MESSAGES {
        actor.handle().send(Increment).await;
    }
    let handle = actor.start().await;
    let start = first_rx.await.expect("counter started");
    let wait = start.elapsed();
    let burst = handled.load(Ordering::Relaxed);
    let end = last_rx.await.expect("counter finished");
    let elapsed = end.duration_since(start);
    println!(
        "Budget {:>3} | observed {burst:>3} messages after {wait:>10?} | {MESSAGES} messages in {elapsed:?}",
        budget.get()
    );
    handle.stop().await.expect("stop counter");
    runtime.shutdown_all().await.expect("stop runtime");
}

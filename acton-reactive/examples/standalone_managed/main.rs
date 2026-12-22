//! A supervised thermometer with only `acton-reactive` as a dependency.
//! Run with `cargo run -p acton-reactive --example standalone_managed`.

use acton_reactive::prelude::*;
use std::error::Error;
use std::time::Duration;

#[acton_actor]
struct Thermometer {
    peak: u8,
}

#[acton_message]
struct Reading(u8);

#[acton_message]
struct GetPeak;

#[acton_message]
struct Peak(u8);

impl Request for GetPeak {
    type Response = Peak;
}

fn configure(sensor: &mut ManagedActor<Idle, Thermometer>) {
    sensor
        .mutate_on::<Reading>(|actor, ctx| {
            actor.model.peak = actor.model.peak.max(ctx.message().0);
            Reply::ready()
        })
        .mutate_on::<GetPeak>(|actor, ctx| {
            let reply = ctx.reply_envelope();
            let peak = actor.model.peak;
            Reply::pending(async move { reply.send(Peak(peak)).await })
        });
}

#[acton_main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn Error>> {
    runtime::time::timeout(Duration::from_secs(5), measure()).await?
}

async fn measure() -> Result<(), Box<dyn Error>> {
    let mut app = ActonApp::launch_async().await;
    let station = app
        .new_supervisor_with_name::<()>("station".into(), SupervisionStrategy::OneForOne)
        .start()
        .await;
    let config = ActorConfig::for_supervised_child("sensor", station.clone(), None)?;
    let mut sensor = station.supervise_with(&app, config, configure).await?;
    let handle = sensor.wait_running().await?;

    // Ordinary Rust futures share the scheduler with actor tasks.
    let first = runtime::spawn(async {
        runtime::task::yield_now().await;
        Reading(21)
    });
    handle.send(first.await?).await;
    let next = handle.send_after(Reading(34), Duration::from_millis(1));
    assert_eq!(next.outcome().await, ScheduledSendOutcome::Delivered);

    // The ask is behind both readings in this actor's FIFO inbox.
    let Peak(peak) = handle.ask(GetPeak).await?;
    assert_eq!(peak, 34);
    app.broker().ask(FlushBroadcasts).await?;
    app.shutdown_all().await?;
    assert!(station.tracker().is_empty());
    assert!(handle.tracker().is_empty());
    println!("Acton OK: supervised sensor peaked at {peak} C and shut down");
    Ok(())
}

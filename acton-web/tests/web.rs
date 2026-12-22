//! Managed actors in a JavaScript host. Every test runs on the event loop
//! and none may block it.
//!
//! Deadlines that guard a test come from JavaScript's own `setTimeout` and
//! `Date.now`, never from the Acton clock under test.
#![cfg(all(target_family = "wasm", target_os = "unknown"))]

use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc;
use acton_reactive::runtime::task::{yield_now, JoinError};
use acton_reactive::runtime::time::{sleep, timeout};
use futures_util::future::{select, Either};
use js_sys::Date;
use std::error::Error;
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(callback: &JsValue, millis: i32) -> JsValue;

    #[wasm_bindgen(js_name = setInterval)]
    fn set_interval(callback: &JsValue, millis: i32) -> JsValue;

    #[wasm_bindgen(js_name = clearInterval)]
    fn clear_interval(timer: f64);

    // Node hands out timer objects. Each converts to the number that
    // names it, which is all a browser returns in the first place.
    #[wasm_bindgen(js_name = Number)]
    fn timer_id(timer: &JsValue) -> f64;
}

/// Resolves from a JavaScript timer. The Acton clock is not involved.
async fn host_sleep(millis: i32) {
    let (done, mut fired) = mpsc::channel::<()>(1);
    {
        // A caller that stopped waiting has dropped the receiver.
        let callback = Closure::once_into_js(move || {
            done.try_send(()).ok();
        });
        set_timeout(&callback, millis);
    }
    fired.recv().await.expect("the host ran its timer");
}

/// Fails the test if the host's own timer beats the future.
async fn within<F: Future + Send>(millis: i32, future: F) -> F::Output {
    match select(pin!(future), pin!(host_sleep(millis))).await {
        Either::Left((output, _)) => output,
        Either::Right(_) => panic!("nothing happened within {millis} ms"),
    }
}

/// Counts callbacks the host ran on its own while the test was waiting.
struct Heartbeat {
    beats: Arc<AtomicU32>,
    timer: f64,
}

impl Heartbeat {
    fn every(millis: i32) -> Self {
        let beats = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&beats);
        // The host owns the callback from here on.
        let callback = Closure::<dyn FnMut()>::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        })
        .into_js_value();
        let timer = timer_id(&set_interval(&callback, millis));
        Self { beats, timer }
    }

    fn beats(&self) -> u32 {
        self.beats.load(Ordering::Relaxed)
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        clear_interval(self.timer);
    }
}

#[acton_actor]
struct Thermometer {
    peak: u8,
    ticks: u8,
}

#[acton_message]
struct Reading(u8);

#[acton_message]
struct Tick;

#[acton_message]
struct GetPeak;

#[acton_message]
struct Peak {
    peak: u8,
    ticks: u8,
}

impl Request for GetPeak {
    type Response = Peak;
}

#[acton_message]
struct Alert(u8);

#[acton_actor]
struct Pager {
    alerts: Vec<u8>,
}

#[acton_message]
struct GetAlerts;

#[acton_message]
struct Alerts(Vec<u8>);

impl Request for GetAlerts {
    type Response = Alerts;
}

fn thermometer(sensor: &mut ManagedActor<Idle, Thermometer>) {
    sensor
        .mutate_on::<Reading>(|actor, ctx| {
            actor.model.peak = actor.model.peak.max(ctx.message().0);
            let broker = actor.broker().clone();
            let peak = actor.model.peak;
            Reply::pending(async move { broker.broadcast(Alert(peak)).await })
        })
        .mutate_on::<Tick>(|actor, _| {
            actor.model.ticks += 1;
            Reply::ready()
        })
        .mutate_on::<GetPeak>(|actor, ctx| {
            let reply = ctx.reply_envelope();
            let report = Peak {
                peak: actor.model.peak,
                ticks: actor.model.ticks,
            };
            Reply::pending(async move { reply.send(report).await })
        });
}

struct Report {
    before_timer: Peak,
    after_timer: Peak,
    alerts: Vec<u8>,
    timer_took: f64,
    station_idle: bool,
    sensor_idle: bool,
}

type Failure = Box<dyn Error + Send + Sync>;

/// A supervised child publishes through the broker while one-shot and
/// repeating timers feed it.
async fn weather_station() -> Result<Report, Failure> {
    let mut app = ActonApp::launch_async().await;

    let mut pager = app.new_actor::<Pager>();
    pager
        .mutate_on::<Alert>(|actor, ctx| {
            actor.model.alerts.push(ctx.message().0);
            Reply::ready()
        })
        .mutate_on::<GetAlerts>(|actor, ctx| {
            let reply = ctx.reply_envelope();
            let alerts = actor.model.alerts.clone();
            Reply::pending(async move { reply.send(Alerts(alerts)).await })
        });
    pager.handle().subscribe::<Alert>().await;
    let pager = pager.start().await;

    let station = app
        .new_supervisor_with_name::<()>("station".into(), SupervisionStrategy::OneForOne)
        .start()
        .await;
    let config = ActorConfig::for_supervised_child("sensor", station.clone(), None)?;
    let mut sensor = station.supervise_with(&app, config, thermometer).await?;
    let handle = sensor.wait_running().await?;

    handle.send(Reading(21)).await;
    let before_timer = handle.ask(GetPeak).await?;

    let armed = Date::now();
    let period = Interval::new(Duration::from_millis(20)).ok_or("a zero interval")?;
    let ticker = handle.send_every(Tick, period, Cadence::FixedRate);
    let later = handle.send_after(Reading(34), Duration::from_millis(60));
    if later.outcome().await != ScheduledSendOutcome::Delivered {
        return Err("the scheduled reading was not delivered".into());
    }
    let timer_took = Date::now() - armed;
    ticker.cancel();

    let after_timer = timeout(Duration::from_secs(5), handle.ask(GetPeak)).await??;
    app.broker().ask(FlushBroadcasts).await?;
    let Alerts(alerts) = pager.ask(GetAlerts).await?;
    app.shutdown_all().await?;
    Ok(Report {
        before_timer,
        after_timer,
        alerts,
        timer_took,
        station_idle: station.tracker().is_empty(),
        sensor_idle: handle.tracker().is_empty(),
    })
}

#[wasm_bindgen_test]
async fn supervised_actors_timers_and_broadcasts_run_while_the_host_keeps_its_loop() {
    let heartbeat = Heartbeat::every(5);
    let report = within(5_000, acton_web::spawn(weather_station()))
        .await
        .expect("the task was not cancelled")
        .expect("the station ran to completion");

    // The first reading arrived at once and no timer had fired yet.
    assert_eq!(
        (report.before_timer.peak, report.before_timer.ticks),
        (21, 0)
    );
    // The delayed reading waited for its deadline on the host's clock.
    assert_eq!(report.after_timer.peak, 34);
    assert!(
        report.timer_took >= 59.0,
        "fired after {} ms",
        report.timer_took
    );
    assert!(
        report.timer_took < 1_000.0,
        "fired after {} ms",
        report.timer_took
    );
    // Ticks at 20 ms and 40 ms come before the reading at 60 ms.
    assert!(
        (2..=4).contains(&report.after_timer.ticks),
        "{} ticks in 60 ms",
        report.after_timer.ticks
    );
    // One broadcast per reading, in order, and nothing else.
    assert_eq!(report.alerts, [21, 34]);
    assert!(report.station_idle && report.sensor_idle);
    // The host ran its own 5 ms callback throughout the 60 ms wait.
    assert!(
        heartbeat.beats() >= 6,
        "{} host callbacks",
        heartbeat.beats()
    );
}

/// Starts one thermometer and hands back the pieces a test needs.
async fn lone_thermometer() -> (ActorRuntime, ActorHandle) {
    let mut app = ActonApp::launch_async().await;
    let mut sensor = app.new_actor::<Thermometer>();
    thermometer(&mut sensor);
    let handle = sensor.start().await;
    (app, handle)
}

#[wasm_bindgen_test]
async fn a_message_sent_from_a_host_callback_reaches_an_idle_actor() {
    let (mut app, handle) = within(5_000, acton_web::spawn(lone_thermometer()))
        .await
        .unwrap();
    // Let the runtime finish its turn. From here on nothing is scheduled.
    host_sleep(30).await;

    // This test runs on the host's promise queue, outside any turn.
    let untouched = within(2_000, handle.ask(GetPeak)).await.unwrap();
    assert_eq!(untouched.peak, 0);
    host_sleep(30).await;

    handle.send(Reading(55)).await;
    let reached = within(2_000, handle.ask(GetPeak)).await.unwrap();
    assert_eq!(reached.peak, 55);

    within(
        5_000,
        acton_web::spawn(async move { app.shutdown_all().await }),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(handle.tracker().is_empty());
}

#[wasm_bindgen_test]
async fn a_timer_awaited_from_a_host_callback_fires_on_time() {
    acton_web::start();
    // No task is running and no timer is armed, so no turn is scheduled.
    host_sleep(30).await;

    let armed = Date::now();
    within(2_000, sleep(Duration::from_millis(40))).await;
    let took = Date::now() - armed;
    assert!((39.0..500.0).contains(&took), "slept {took} ms");
}

#[wasm_bindgen_test]
async fn an_earlier_timer_from_a_host_callback_does_not_wait_for_a_later_one() {
    // The runtime's next turn is three seconds away.
    let long = acton_web::spawn(sleep(Duration::from_secs(3)));
    host_sleep(30).await;
    assert!(!long.is_finished());

    let armed = Date::now();
    within(1_000, sleep(Duration::from_millis(40))).await;
    let took = Date::now() - armed;
    assert!((39.0..500.0).contains(&took), "slept {took} ms");
    assert!(!long.is_finished());

    // Cancelling from outside a turn also has to reach the runtime.
    long.abort();
    assert_eq!(within(1_000, long).await, Err(JoinError::Cancelled));
}

#[wasm_bindgen_test]
async fn a_task_that_never_parks_cannot_hold_the_event_loop() {
    let polls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&polls);
    let spinner = acton_web::spawn(async move {
        loop {
            count.fetch_add(1, Ordering::Relaxed);
            yield_now().await;
        }
    });
    let heartbeat = Heartbeat::every(5);

    host_sleep(80).await;
    // The task kept running across many turns, and so did the host.
    let spins = polls.load(Ordering::Relaxed);
    assert!(spins > 10_000, "{spins} polls in 80 ms");
    assert!(
        heartbeat.beats() >= 4,
        "{} host callbacks",
        heartbeat.beats()
    );

    spinner.abort();
    assert_eq!(within(1_000, spinner).await, Err(JoinError::Cancelled));
    let stopped = polls.load(Ordering::Relaxed);
    host_sleep(30).await;
    assert_eq!(polls.load(Ordering::Relaxed), stopped);
}

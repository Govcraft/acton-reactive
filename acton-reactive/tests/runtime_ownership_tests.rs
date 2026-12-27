//! Ownership and shutdown from inside and outside Acton's scheduler.

use acton_reactive::prelude::*;
use acton_test::prelude::acton_test;
use runtime::{sync::SetOnce, time::timeout, Builder, ContextGuard, ThreadContext};
use std::{cell::Cell, future::poll_fn, sync::Arc, task::Poll, thread, time::Duration};

const LIMIT: Duration = Duration::from_secs(2);

#[test]
fn synchronous_launch_keeps_the_broker_alive_across_calls() {
    let mut app = ActonApp::launch();
    for _ in 0..2 {
        assert_eq!(
            runtime::block_on(app.broker().ask_with_timeout(FlushBroadcasts, LIMIT)),
            Ok(BroadcastsFlushed)
        );
    }
    runtime::block_on(app.shutdown_all()).unwrap();
}

#[test]
fn a_builder_started_elsewhere_stays_on_the_launch_runtime() {
    let owner = Builder::new_multi_thread()
        .thread_name("owner")
        .worker_threads(1)
        .build()
        .unwrap();
    let caller = Builder::new_current_thread().build().unwrap();
    let mut app = owner.block_on(ActonApp::launch_async());
    let mut actor = app.new_actor::<()>();
    let worker = Arc::new(SetOnce::new());
    let observed = Arc::clone(&worker);
    actor.after_start(move |_| {
        observed
            .set(thread::current().name().unwrap().to_owned())
            .unwrap();
        Reply::ready()
    });
    let handle = caller.block_on(actor.start());
    drop(caller);
    assert_eq!(
        owner.block_on(timeout(LIMIT, worker.wait())).unwrap(),
        "owner-0"
    );
    let schedule = handle.send_after(FlushBroadcasts, Duration::ZERO);
    assert_eq!(
        owner.block_on(timeout(LIMIT, schedule.outcome())).unwrap(),
        ScheduledSendOutcome::Delivered
    );
    owner.block_on(app.shutdown_all()).unwrap();
}

/// Stands in for a driver such as Tokio, which its clients find on the thread.
struct Driver;

thread_local! {
    static DRIVEN: Cell<bool> = const { Cell::new(false) };
}

impl ThreadContext for Driver {
    fn enter(&self) -> Box<dyn ContextGuard + '_> {
        DRIVEN.set(true);
        Box::new(scopeguard::guard((), |()| DRIVEN.set(false)))
    }
}

#[test]
fn work_tracked_from_elsewhere_runs_where_the_actor_does() {
    let owner = Builder::new_multi_thread()
        .thread_name("owner")
        .worker_threads(1)
        .thread_context(Driver)
        .build()
        .unwrap();
    let mut app = owner.block_on(ActonApp::launch_async());
    let handle = owner.block_on(app.new_actor::<()>().start());
    let track = || {
        let place = || (thread::current().name().map(str::to_owned), DRIVEN.get());
        handle.tracker().spawn(async move { place() })
    };

    let from_no_runtime = track();
    let other = Builder::new_current_thread().build().unwrap();
    let from_another = other.block_on(poll_fn(|_| Poll::Ready(track())));
    for work in [from_no_runtime, from_another] {
        let place = other.block_on(timeout(LIMIT, work)).unwrap().unwrap();
        assert_eq!(place, (Some("owner-0".to_owned()), true));
    }
    owner.block_on(app.shutdown_all()).unwrap();
}

#[acton_test(flavor = "current_thread")]
async fn shutdown_retires_an_unstarted_actor_even_with_a_full_inbox() {
    let mut app = ActonApp::launch_async().await;
    let config = ActorConfig::new_with_name("idle")
        .unwrap()
        .with_inbox_capacity(1);
    let mut actor = app.new_actor_with_config::<()>(config);
    actor.before_start(|_| async { panic!("shutdown already completed") });
    let handle = actor.handle().clone();
    handle.send(FlushBroadcasts).await;
    timeout(LIMIT, app.shutdown_all())
        .await
        .expect("no task to drain")
        .unwrap();
    assert!(handle.tracker().is_closed());
    assert_eq!(
        handle.ask_with_timeout(FlushBroadcasts, LIMIT).await,
        Err(AskError::Undeliverable)
    );
    let retired = actor.start().await;
    assert!(retired.tracker().is_empty());
    timeout(LIMIT, retired.stop()).await.unwrap().unwrap();
}

#[acton_test(flavor = "current_thread")]
async fn shutdown_can_win_while_before_start_is_suspended() {
    let mut app = ActonApp::launch_async().await;
    let mut actor = app.new_actor::<()>();
    let entered = Arc::new(SetOnce::new());
    let resume = Arc::new(SetOnce::new());
    let started = Arc::clone(&entered);
    let ready = Arc::clone(&resume);
    actor.before_start(move |_| {
        let ready = Arc::clone(&ready);
        started.set(()).unwrap();
        async move {
            ready.wait().await;
        }
    });
    actor.after_start(|_| async { panic!("a late task escaped shutdown") });
    let starting = runtime::spawn(actor.start());
    timeout(LIMIT, entered.wait()).await.unwrap();
    timeout(LIMIT, app.shutdown_all())
        .await
        .expect("startup is still suspended")
        .unwrap();
    resume.set(()).unwrap();
    let handle = starting.await.unwrap();
    assert!(handle.tracker().is_closed());
    assert!(handle.tracker().is_empty());
    assert_eq!(
        handle.ask_with_timeout(FlushBroadcasts, LIMIT).await,
        Err(AskError::Undeliverable)
    );
}

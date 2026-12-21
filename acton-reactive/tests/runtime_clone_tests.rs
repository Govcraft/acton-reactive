//! Runtime handles share registration and shutdown across every clone path.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use acton_reactive::prelude::*;

#[acton_actor]
struct LifecycleProbe;

fn observe_stop(actor: &mut ManagedActor<Idle, LifecycleProbe>, stopped: Arc<AtomicUsize>) {
    actor.after_stop(move |_| {
        stopped.fetch_add(1, Ordering::SeqCst);
        Reply::ready()
    });
}

async fn shutdown(runtime: &mut ActorRuntime) {
    runtime::time::timeout(Duration::from_secs(5), runtime.shutdown_all())
        .await
        .expect("shutdown must complete for actors registered through any runtime clone")
        .expect("shutdown should succeed");
}

#[acton_test::prelude::acton_test(flavor = "current_thread")]
async fn original_runtime_stops_actors_registered_through_early_clones() {
    let mut runtime = ActonApp::launch_async().await;
    let mut cloned = runtime.clone();
    let observer = runtime.clone();
    let stopped = Arc::new(AtomicUsize::new(0));

    let mut original_actor = runtime.new_actor::<LifecycleProbe>();
    observe_stop(&mut original_actor, Arc::clone(&stopped));
    original_actor.start().await;

    let mut cloned_actor = cloned.new_actor_with_config::<LifecycleProbe>(ActorConfig::default());
    observe_stop(&mut cloned_actor, Arc::clone(&stopped));
    cloned_actor.start().await;

    assert_eq!(runtime.actor_count(), 2);
    assert_eq!(cloned.actor_count(), 2);
    assert_eq!(observer.actor_count(), 2);
    shutdown(&mut runtime).await;
    assert_eq!(stopped.load(Ordering::SeqCst), 2);
}

#[acton_test::prelude::acton_test(flavor = "current_thread")]
async fn shutdown_from_early_clone_stops_actors_registered_on_original() {
    let mut runtime = ActonApp::launch_async().await;
    let mut cloned = runtime.clone();
    let stopped = Arc::new(AtomicUsize::new(0));
    let mut actor = runtime.new_actor::<LifecycleProbe>();
    observe_stop(&mut actor, Arc::clone(&stopped));
    actor.start().await;

    shutdown(&mut cloned).await;
    assert_eq!(stopped.load(Ordering::SeqCst), 1);
}

#[acton_test::prelude::acton_test(flavor = "current_thread")]
async fn setup_function_and_actor_runtime_clones_register_with_original() {
    let mut runtime = ActonApp::launch_async().await;
    let mut cloned = runtime.clone();
    let stopped = Arc::new(AtomicUsize::new(0));
    let stop_observer = Arc::clone(&stopped);

    cloned
        .spawn_actor::<LifecycleProbe>(move |mut actor| {
            Box::pin(async move {
                let mut actor_runtime = actor.runtime().clone();
                let mut nested_root = actor_runtime.new_actor::<LifecycleProbe>();
                observe_stop(&mut nested_root, Arc::clone(&stop_observer));
                nested_root.start().await;
                observe_stop(&mut actor, stop_observer);
                actor.start().await
            })
        })
        .await
        .expect("setup should create both roots");

    assert_eq!(runtime.actor_count(), 2);
    assert_eq!(cloned.actor_count(), 2);
    shutdown(&mut runtime).await;
    assert_eq!(stopped.load(Ordering::SeqCst), 2);
}

#[acton_test::prelude::acton_test]
async fn each_turn_releases_its_root_even_if_an_observer_keeps_the_handle() {
    let mut app = ActonApp::launch_async().await;
    let observer = app.clone();
    let stopped = Arc::new(AtomicUsize::default());
    for _ in 0..256 {
        let mut turn = app.new_actor::<LifecycleProbe>();
        observe_stop(&mut turn, stopped.clone());
        let handle = turn.start().await;
        assert_eq!(observer.actor_count(), 1);
        handle.stop().await.unwrap();
        assert_eq!(observer.actor_count(), 0);
        drop(app.new_actor::<LifecycleProbe>());
        assert_eq!(observer.actor_count(), 0);
    }
    assert_eq!(stopped.load(Ordering::SeqCst), 256);
    shutdown(&mut app).await;
}

#[acton_test::prelude::acton_test]
async fn shutdown_covers_unstarted_and_overlapping_incarnations() {
    let mut app = ActonApp::launch_async().await;
    let observer = app.clone();
    let idle = app.new_actor::<LifecycleProbe>();
    let config = ActorConfig::default();
    let old = app
        .new_actor_with_config::<LifecycleProbe>(config.clone())
        .start()
        .await;
    let new = app
        .new_actor_with_config::<LifecycleProbe>(config)
        .start()
        .await;
    assert_eq!(old.id(), new.id());
    assert_eq!(observer.actor_count(), 3);
    old.stop().await.unwrap();
    assert_eq!(observer.actor_count(), 2);
    shutdown(&mut app).await;
    assert_eq!(observer.actor_count(), 0);
    idle.start().await.stop().await.unwrap();
    new.stop().await.unwrap();
}

#[acton_test::prelude::acton_test]
async fn completing_during_setup_does_not_resurrect_a_dead_handle() {
    let mut app = ActonApp::launch_async().await;
    app.spawn_actor::<LifecycleProbe>(|actor| {
        Box::pin(async move {
            let handle = actor.start().await;
            handle.stop().await.unwrap();
            handle
        })
    })
    .await
    .unwrap();
    assert_eq!(app.actor_count(), 0);
    let mut actor = app.new_actor::<LifecycleProbe>();
    actor.before_start(|_| std::future::pending());
    let mut starting = std::pin::pin!(actor.start());
    assert!(futures_util::poll!(&mut starting).is_pending());
    assert_eq!(app.actor_count(), 1);
    shutdown(&mut app).await;
    assert_eq!(app.actor_count(), 0);
}

#[cfg(feature = "ipc")]
#[acton_test::prelude::acton_test]
async fn retiring_a_root_releases_its_aliases_and_preserves_reassigned_names() {
    let mut app = ActonApp::launch_async().await;
    let mut actor = app.new_actor_with_name::<LifecycleProbe>("turn".into());
    actor.expose_for_ipc();
    let handle = actor.start().await;
    app.ipc_expose("extra", handle.clone()).unwrap();
    app.ipc_expose("reassigned", handle.clone()).unwrap();
    assert_eq!(app.ipc_actor_count(), 3);
    let other = app.new_actor::<LifecycleProbe>().start().await;
    app.ipc_hide("reassigned");
    app.ipc_expose("reassigned", other.clone()).unwrap();
    handle.stop().await.unwrap();
    assert_eq!(app.ipc_actor_count(), 1);
    assert_eq!(app.ipc_lookup("reassigned").unwrap().id(), other.id());
    other.stop().await.unwrap();
    assert_eq!(app.ipc_actor_count(), 0);
    shutdown(&mut app).await;
}

//! Many actors can follow one declared set of handlers and hooks.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use acton_reactive::prelude::*;
use acton_test::prelude::*;

#[acton_actor]
struct Counter {
    count: u64,
}

#[acton_message]
struct Add(u64);

#[acton_message]
struct Refuse;

#[acton_message]
struct GetCount;

#[acton_message]
struct Count(u64);

impl Request for GetCount {
    type Response = Count;
}

#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

fn counting() -> Behavior<Counter> {
    Behavior::<Counter>::new(|actor| {
        actor
            .mutate_on::<Add>(|actor, ctx| {
                actor.model.count += ctx.message().0;
                Reply::ready()
            })
            .act_on::<GetCount>(|actor, ctx| {
                let count = Count(actor.model.count);
                let reply = ctx.reply_envelope();
                Reply::pending(async move { reply.send(count).await })
            })
            .try_mutate_on::<Refuse, (), Refused>(|_, _| Reply::try_err(Refused))
            .on_error::<Refuse, Refused>(|actor, _, _| {
                actor.model.count += 1000;
                Box::pin(async {})
            });
    })
}

async fn count(handle: &ActorHandle) -> anyhow::Result<u64> {
    Ok(handle.ask(GetCount).await?.0)
}

#[acton_test]
async fn actors_that_follow_one_behavior_keep_their_own_state() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let behavior = counting();
    let mut handles = Vec::new();
    for _ in 0..3 {
        let mut actor = app.new_actor::<Counter>();
        actor.follow(&behavior);
        handles.push(actor.start().await);
    }
    // The actors keep the table alive on their own.
    drop(behavior);

    for (n, handle) in (1..).zip(&handles) {
        handle.send(Add(n)).await;
    }
    handles[1].send(Refuse).await;
    handles[1].send(Refuse).await;

    assert_eq!(count(&handles[0]).await?, 1);
    assert_eq!(count(&handles[1]).await?, 2002);
    assert_eq!(count(&handles[2]).await?, 3);
    app.shutdown_all().await
}

#[acton_test]
async fn an_actors_own_handler_wins_and_changes_nobody_else() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let behavior = counting();
    let mut handles = Vec::new();
    // Registered after, before and not at all.
    for order in 0..3 {
        let mut actor = app.new_actor::<Counter>();
        if order == 0 {
            actor.follow(&behavior);
        }
        if order < 2 {
            actor.mutate_on::<Add>(|actor, _| {
                actor.model.count = 77;
                Reply::ready()
            });
        }
        if order > 0 {
            actor.follow(&behavior);
        }
        handles.push(actor.start().await);
    }

    for handle in &handles {
        handle.send(Add(5)).await;
    }

    assert_eq!(count(&handles[0]).await?, 77);
    assert_eq!(count(&handles[1]).await?, 77);
    assert_eq!(count(&handles[2]).await?, 5);
    app.shutdown_all().await
}

#[acton_test]
async fn a_second_behavior_replaces_the_first() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let fallback = Behavior::<Counter>::new(|actor| {
        actor.mutate_on::<GetCount>(|_, ctx| {
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(Count(9)).await })
        });
    });
    let mut plain = app.new_actor::<Counter>();
    plain.follow(&counting()).follow(&fallback);
    let mut own = app.new_actor::<Counter>();
    own.mutate_on::<Refuse>(|_, _| Reply::ready())
        .follow(&counting())
        .follow(&fallback);

    for actor in [plain, own] {
        let handle = actor.start().await;
        handle.send(Add(5)).await;
        assert_eq!(count(&handle).await?, 9);
    }
    app.shutdown_all().await
}

#[acton_test]
async fn hooks_run_once_for_each_actor() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let steps: [Arc<AtomicUsize>; 4] = std::array::from_fn(|_| Arc::default());
    let step = |n: usize| {
        let count = Arc::clone(&steps[n]);
        move |_: &ManagedActor<Started, Counter>| {
            count.fetch_add(1, Ordering::SeqCst);
            async {}
        }
    };
    let behavior = Behavior::<Counter>::new(|actor| {
        actor
            .before_start(step(0))
            .after_start(step(1))
            .before_stop(step(2))
            .after_stop(step(3));
    });
    for _ in 0..3 {
        let mut actor = app.new_actor::<Counter>();
        actor.follow(&behavior);
        actor.start().await.stop().await?;
    }

    for step in &steps {
        assert_eq!(step.load(Ordering::SeqCst), 3);
    }
    app.shutdown_all().await
}

#[acton_test]
async fn a_mutable_handler_wins_over_a_read_only_one_in_either_order() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    for read_first in [true, false] {
        let mut actor = app.new_actor::<Counter>();
        actor.follow(&counting());
        if read_first {
            actor.act_on::<Add>(|_, _| Reply::ready());
        }
        actor.mutate_on::<Add>(|actor, _| {
            actor.model.count += 1;
            Reply::ready()
        });
        if !read_first {
            actor.act_on::<Add>(|_, _| Reply::ready());
        }
        let handle = actor.start().await;
        handle.send(Add(5)).await;
        assert_eq!(count(&handle).await?, 1);
    }
    app.shutdown_all().await
}

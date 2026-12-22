//! How deep supervised children may nest is up to the configuration.
//!
//! The configuration is read once for each process, so this file has to hold
//! a single test.

use acton_reactive::prelude::*;
use acton_test::prelude::*;

const DEEPEST: usize = 14;
const STRATEGY: SupervisionStrategy = SupervisionStrategy::OneForOne;

#[acton_actor]
struct Link;

#[acton_message]
struct Ping;

#[acton_message]
struct Pong;

impl Request for Ping {
    type Response = Pong;
}

fn answer(actor: &mut ManagedActor<Idle, Link, Supervising>) {
    actor.act_on::<Ping>(|_, ctx| {
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(Pong).await })
    });
}

#[acton_test]
async fn children_nest_as_deep_as_the_configuration_allows() -> anyhow::Result<()> {
    let home = tempfile::TempDir::new()?;
    std::fs::create_dir_all(home.path().join("acton"))?;
    let limits = format!(
        "[limits]
        concurrent_handlers_high_water_mark = 100
        actor_inbox_capacity = 512
        dummy_channel_size = 1
        max_supervision_depth = {DEEPEST}"
    );
    std::fs::write(home.path().join("acton/config.toml"), limits)?;
    for place in ["XDG_CONFIG_HOME", "APPDATA"] {
        std::env::set_var(place, home.path());
    }

    let mut app = ActonApp::launch_async().await;
    let mut root = app.new_supervisor::<Link>(STRATEGY);
    answer(&mut root);
    let mut last = root.start().await;
    for level in 0..DEEPEST {
        let config =
            ActorConfig::for_supervised_child(format!("level-{level}"), last.clone(), None)?
                .with_supervision_strategy(STRATEGY);
        let child = last.supervise_with(&app, config, answer).await?;
        last = child.current().expect("it has just started");
    }
    assert_eq!(last.id().parts().len(), DEEPEST);
    last.ask(Ping).await?;

    let refused = ActorConfig::for_supervised_child("too-deep", last, None);
    let message = refused.expect_err("no level is left").to_string();
    assert!(message.contains("supervision depth is 14"), "{message}");
    app.shutdown_all().await
}

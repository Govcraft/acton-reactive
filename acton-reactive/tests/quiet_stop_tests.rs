/*
 * Copyright (c) 2026. Govcraft
 *
 * Licensed under either of
 *   * Apache License, Version 2.0 (the "License");
 *     you may not use this file except in compliance with the License.
 *     You may obtain a copy of the License at http://www.apache.org/licenses/LICENSE-2.0
 *   * MIT license: http://opensource.org/licenses/MIT
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the applicable License for the specific language governing permissions and
 * limitations under that License.
 */

//! Actors that stop as they should log no warning and no error.
//!
//! They log from the runtime's own threads, which takes one logger for the
//! whole process. Each test looks for the names of its own actors in it.

use std::fmt::{Debug, Write};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use acton_reactive::prelude::*;
use acton_test::prelude::*;
use runtime::{mpsc, time};
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, SubscriberExt};

/// The termination overtakes the start in a few of every hundred children.
const CHILDREN: usize = 500;

/// Long enough to be decisive, short enough that a hang is not a coffee break.
const PATIENCE: Duration = Duration::from_secs(10);

/// Work that outlives a child's mailbox, so the child is still on its way down
/// when a second stop would reach it.
const LAST_WORK: Duration = Duration::from_millis(20);

#[acton_actor]
struct Parent;

#[acton_actor]
struct Brief;

#[acton_message]
struct Hire {
    number: usize,
}

/// Collects what is logged as a warning or worse.
#[derive(Clone, Default)]
struct Complaints(Arc<Mutex<Vec<String>>>);

static LOGGED: LazyLock<Complaints> = LazyLock::new(|| {
    let complaints = Complaints::default();
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry().with(complaints.clone()),
    )
    .expect("the only logger of this process");
    complaints
});

impl Complaints {
    /// Fails if anything was logged about an actor with `name` in its path.
    fn none_about(&self, name: &str) {
        let mut seen = self.0.lock().expect("the list is not poisoned").clone();
        seen.retain(|line| line.contains(name));
        let first = &seen[..seen.len().min(4)];
        assert!(seen.is_empty(), "{} lines, first {first:#?}", seen.len());
    }
}

struct Text(String);

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let _ = write!(self.0, "{field}={value:?} ");
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Complaints {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if *event.metadata().level() <= tracing::Level::WARN {
            let mut text = Text(String::new());
            event.record(&mut text);
            self.0
                .lock()
                .expect("the list is not poisoned")
                .push(text.0);
        }
    }
}

/// Ends itself at once, and has some work left when its mailbox has closed.
fn brief(child: &mut ManagedActor<Idle, Brief>) {
    child.after_start(|child| {
        let child = child.handle().clone();
        Reply::pending(async move { child.send(SystemSignal::Terminate).await })
    });
    child.after_stop(|child| {
        child.handle().tracker().spawn(time::sleep(LAST_WORK));
        Reply::ready()
    });
}

#[acton_test]
async fn a_child_that_ends_at_once_is_not_stopped_again() -> anyhow::Result<()> {
    let logged = &*LOGGED;
    let mut runtime: ActorRuntime = ActonApp::launch_async().await;
    let (ended, mut ends) = mpsc::channel(1);
    let mut parent = runtime.new_supervisor::<Parent>(SupervisionStrategy::OneForOne);
    parent.mutate_on::<Hire>(|actor, context| {
        let name = format!("brief-{}", context.message().number);
        let config = ActorConfig::for_supervised_child(name, actor.handle().clone(), None)
            .expect("a name plus a live parent is a valid child configuration")
            .with_restart_policy(RestartPolicy::Temporary);
        actor
            .supervise_deferred(config, brief)
            .expect("every child has a name of its own");
        Reply::ready()
    });
    parent.mutate_on::<ChildTerminated>(move |_, _| {
        let ended = ended.clone();
        Reply::pending(async move {
            let _ = ended.send(()).await;
        })
    });
    let parent = parent.start().await;

    for number in 0..CHILDREN {
        parent.send(Hire { number }).await;
        time::timeout(PATIENCE, ends.recv())
            .await?
            .expect("the supervisor outlives its children");
    }
    runtime.shutdown_all().await?;

    logged.none_about("brief-");
    Ok(())
}

#[acton_test]
async fn stopping_an_actor_that_is_already_stopping_waits_for_it() -> anyhow::Result<()> {
    let logged = &*LOGGED;
    let mut runtime: ActorRuntime = ActonApp::launch_async().await;
    let mut actor = runtime.new_actor_with_name::<Brief>("stopped_twice".to_string());
    brief(&mut actor);
    let actor = actor.start().await;

    // It ends by itself, and its mailbox closes before its last work is done.
    time::timeout(PATIENCE, async {
        while actor
            .create_envelope(None)
            .try_send(Hire { number: 0 })
            .await
            .is_ok()
        {
            time::sleep(Duration::from_micros(100)).await;
        }
    })
    .await?;
    time::timeout(PATIENCE, actor.stop()).await??;

    assert!(actor.tracker().is_empty(), "its last work is done");
    runtime.shutdown_all().await?;
    logged.none_about("stopped_twice");
    Ok(())
}

//! Placement across independent TLS sessions, journals and managed roots.
#![cfg(all(unix, feature = "fleet"))]

#[path = "support/mesh.rs"]
mod mesh;
#[path = "../examples/support/peers.rs"]
mod peers;

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Node, RemoteActor, RemoteMessage},
    fleet::{Activation, Phase, Placement, PlacementHandle, WorkerHandle},
    prelude::*,
};
use acton_test::prelude::acton_test;
use mesh::Mesh;
use std::{path::Path, time::Duration};

const WAIT: Duration = Duration::from_secs(12);

fn address() -> AgentUri {
    AgentUri::parse("agent://lab.example/jobs/meter_01h455vb4pex5vsknk084sn02q").unwrap()
}

#[acton_actor]
struct Counter {
    total: u64,
}

#[acton_message(wire)]
struct Add(u64);
impl Request for Add {
    type Response = u64;
}
impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "counter.add.v1";
}

#[acton_message(wire)]
struct Read;
impl Request for Read {
    type Response = u64;
}
impl RemoteRequest for Read {
    const MESSAGE_TYPE: &'static str = "counter.read.v1";
}

#[acton_message(wire)]
struct Increment;
impl RemoteMessage for Increment {
    const MESSAGE_TYPE: &'static str = "counter.increment.v1";
}

fn configure(
    activation: &Activation,
    actor: &mut ManagedActor<Idle, Counter>,
) -> Result<(), DeliveryError> {
    actor.model.total = activation.restore()?.unwrap_or(0);
    actor
        .mutate_on::<Increment>(|actor, _| {
            actor.model.total += 1;
            Reply::ready()
        })
        .mutate_on::<Add>(|actor, ctx| {
            actor.model.total += ctx.message().0;
            let reply = ctx.reply_envelope();
            let total = actor.model.total;
            Reply::pending(async move {
                reply.send(total).await;
            })
        })
        .mutate_on::<Read>(|actor, ctx| {
            let reply = ctx.reply_envelope();
            let total = actor.model.total;
            Reply::pending(async move {
                reply.send(total).await;
            })
        });
    Ok(())
}

fn plan(mesh: &Mesh) -> Placement {
    Placement::new(address(), "counter.v1", mesh.ids)
        .admin(mesh.caller.id())
        .allow(mesh.caller.id())
        .eligible(mesh.ids[0])
        .eligible(mesh.ids[1])
        .request::<Add>()
        .unwrap()
        .message::<Increment>()
        .unwrap()
        .checkpoint(Read)
        .unwrap()
}

async fn controllers(
    nodes: &[Node],
    plan: &Placement,
    dir: &Path,
    resume: bool,
) -> anyhow::Result<Vec<PlacementHandle>> {
    let mut group = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let path = dir.join(i.to_string());
        group.push(if resume {
            node.resume_placement(plan, path).await?
        } else {
            node.create_placement(plan, path).await?
        });
    }
    Ok(group)
}

async fn close(group: &[PlacementHandle]) {
    for member in group {
        member.shutdown().await;
    }
}

async fn absent(remote: &RemoteActor) -> anyhow::Result<()> {
    runtime::time::timeout(WAIT, async {
        while remote.peer().is_ok() {
            runtime::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

#[acton_test]
async fn a_stable_address_follows_live_workers_and_reclaims_old_roots() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let initial = app.actor_count();
    let mesh = Mesh::start(&app)?;
    let plan = plan(&mesh);
    let dir = tempfile::tempdir()?;
    let group = controllers(&mesh.voters, &plan, dir.path(), false).await?;
    let control = mesh.caller.deployment(&plan)?;
    let remote = mesh.caller.actor(&address());
    assert!(mesh.voters[2].offer(&plan, configure).is_err());
    assert!(mesh.voters[2].deployment(&plan).is_err());
    control
        .wait_for(WAIT, |s| s.phase == Phase::Waiting)
        .await?;
    assert_eq!(remote.peer(), Err(DeliveryError::NoRoute));
    let first = mesh.voters[0].offer(&plan, configure)?;
    let status = control.wait_running(WAIT).await?;
    assert_eq!(status.worker, Some(mesh.ids[0]));
    assert_eq!(remote.wait_available(WAIT).await?, status.primary);
    assert_eq!(first.epoch(), Some(status.epoch));
    assert_eq!(
        mesh.voters[2].actor(&address()).peer(),
        Err(DeliveryError::NoRoute)
    );
    assert_eq!(remote.ask(Read).await, Err(DeliveryError::Denied));
    assert_eq!(remote.ask(Add(38)).await?, 38);
    remote.send(Increment).await?;
    assert_eq!(
        control.relocate(mesh.ids[2]).await,
        Err(DeliveryError::Denied)
    );
    let second = mesh.voters[1].offer(&plan, configure)?;
    let moved = control.relocate(mesh.ids[1]).await?;
    assert_eq!(moved.worker, Some(mesh.ids[1]));
    assert!(moved.epoch > status.epoch);
    assert_eq!(first.epoch(), None);
    assert_eq!(second.epoch(), Some(moved.epoch));
    assert_eq!(app.actor_count(), initial + 1);
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(3)).await?, 42);
    second.shutdown().await;
    control
        .wait_for(WAIT, |s| {
            s.epoch > moved.epoch && s.worker == Some(mesh.ids[0])
        })
        .await?;
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(0)).await?, 42);
    assert_eq!(control.stop().await?.phase, Phase::Stopped);
    absent(&remote).await?;
    assert_eq!(app.actor_count(), initial);
    close(&group).await;
    let resumed = controllers(&mesh.voters, &plan, dir.path(), true).await?;
    control
        .wait_for(WAIT, |s| s.phase == Phase::Stopped)
        .await?;
    assert_eq!(remote.peer(), Err(DeliveryError::NoRoute));
    control.start().await?;
    control.wait_running(WAIT).await?;
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(1)).await?, 43);
    close(&resumed).await;
    first.shutdown().await;
    assert_eq!(app.actor_count(), initial);
    app.shutdown_all().await
}

#[acton_test]
async fn a_surviving_majority_replaces_the_primary_but_one_voter_cannot_act() -> anyhow::Result<()>
{
    let mut app = ActonApp::launch_async().await;
    let mesh = Mesh::start(&app)?;
    let plan = plan(&mesh);
    let dir = tempfile::tempdir()?;
    let workers: Vec<WorkerHandle> = mesh.voters[..2]
        .iter()
        .map(|n| n.offer(&plan, configure))
        .collect::<Result<_, _>>()?;
    let group = controllers(&mesh.voters, &plan, dir.path(), false).await?;
    let control = mesh.caller.deployment(&plan)?;
    let remote = mesh.caller.actor(&address());
    let before = control.wait_running(WAIT).await?;
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(18)).await?, 18);
    let leader = mesh
        .ids
        .iter()
        .position(|&id| id == before.primary)
        .unwrap();
    mesh.voters[leader].shutdown().await;
    let after = control
        .wait_for(WAIT, |s| {
            s.phase == Phase::Running && s.primary != before.primary
        })
        .await?;
    assert!(after.epoch > before.epoch);
    assert!(after.view > before.view);
    assert_eq!(remote.wait_available(WAIT).await?, after.primary);
    assert_eq!(remote.ask(Add(24)).await?, 42);
    let backup = mesh
        .ids
        .iter()
        .position(|&id| id != before.primary && id != after.primary)
        .unwrap();
    group[backup].shutdown().await;
    assert!(remote.ask(Add(100)).await.is_err());
    absent(&remote).await?;
    for worker in &workers {
        worker.shutdown().await;
    }
    close(&group).await;
    app.shutdown_all().await
}

#[path = "../examples/support/sites.rs"]
mod sites;

#[acton_test]
async fn factory_failure_actor_loss_and_worker_exit_have_separate_recovery_paths(
) -> anyhow::Result<()> {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };
    let sites = sites::Sites::start().await?;
    let [a, b] = sites.workers.each_ref().map(Node::id);
    let admin = sites.caller.id();
    let plan = Placement::new(address(), "worker.counter.v1", sites.ids)
        .admin(admin)
        .allow(admin)
        .eligible(a)
        .eligible(b)
        .request::<Add>()?
        .checkpoint(Read)?;
    let dir = tempfile::tempdir()?;
    let group = controllers(&sites.voters, &plan, dir.path(), false).await?;
    let control = sites.caller.deployment(&plan)?;
    let remote = sites.caller.placed_actor(&plan)?;
    assert!(sites.workers[0].placed_actor(&plan).is_err());
    let duplicate = acton_reactive::distributed::Export::gateway(&address())
        .allow(admin)
        .forward::<Add, _, _>(|_, _| async { Ok(9999) })?;
    sites.caller.export(duplicate)?;
    assert_eq!(sites.caller.actor(&address()).peer(), Ok(admin));
    assert_eq!(remote.peer(), Err(DeliveryError::NoRoute));
    let attempts = Arc::new(AtomicUsize::new(0));
    let current = Arc::new(Mutex::new(None));
    let offer = sites.workers[0].offer(&plan, {
        let attempts = attempts.clone();
        let current = current.clone();
        move |ctx, actor: &mut ManagedActor<Idle, Counter>| {
            if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                return Err(DeliveryError::Unavailable);
            }
            *current.lock().unwrap() = Some(actor.handle().clone());
            configure(ctx, actor)
        }
    })?;
    let first = control.wait_running(WAIT).await?;
    assert_eq!(first.worker, Some(a));
    assert_eq!(attempts.load(Ordering::Relaxed), 2);
    assert_eq!(sites.hosts[0].actor_count(), 1);
    assert_eq!(sites.app.actor_count(), 0);
    remote.wait_available(WAIT).await?;
    assert_eq!(
        sites.caller.actor(&address()).peer(),
        Err(DeliveryError::Ambiguous)
    );
    assert_eq!(remote.ask(Add(11)).await?, 11);
    let spare = sites.workers[1].offer(&plan, configure)?;
    let actor = current.lock().unwrap().take().unwrap();
    actor.stop().await?;
    let moved = control.wait_for(WAIT, |s| s.worker == Some(b)).await?;
    assert_eq!(offer.epoch(), None);
    assert_eq!(sites.hosts[0].actor_count(), 0);
    assert_eq!(sites.hosts[1].actor_count(), 1);
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(20)).await?, 31);
    sites.workers[1].shutdown().await;
    let returned = control
        .wait_for(WAIT, |s| s.worker == Some(a) && s.epoch > moved.epoch)
        .await?;
    assert_eq!(returned.primary, first.primary);
    assert_eq!(spare.epoch(), None);
    assert_eq!(sites.hosts[1].actor_count(), 0);
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(11)).await?, 42);
    offer.shutdown().await;
    assert_eq!(sites.hosts[0].actor_count(), 0);
    close(&group).await;
    sites.shutdown().await
}

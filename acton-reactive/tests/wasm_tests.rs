//! An administrator owns the only original binary. Workers receive code
//! from the voters and can recover with neither a source file nor an upload.
#![cfg(all(unix, feature = "wasm"))]

#[path = "../examples/support/peers.rs"]
mod peers;
#[path = "../examples/support/sites.rs"]
mod sites;

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Node, RemoteMessage},
    fleet::{Phase, Placement, PlacementHandle, WasmModule},
    prelude::*,
};
use acton_test::prelude::acton_test;
use sites::Sites;
use std::{path::Path, time::Duration};

const WAIT: Duration = Duration::from_secs(15);
const SOURCE: &str = include_str!("../examples/mobile_counter/counter.wat");

#[acton_message(wire)]
struct Add(u32);
impl Request for Add {
    type Response = u32;
}
impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "counter.add.v1";
}
#[acton_message(wire)]
struct Reset;
impl RemoteMessage for Reset {
    const MESSAGE_TYPE: &'static str = "counter.reset.v1";
}

fn plan(sites: &Sites) -> Placement {
    let address =
        AgentUri::parse("agent://demo.example/mobile/state_01h455vb4pex5vsknk084sn02q").unwrap();
    Placement::new(address, "mobile.counter.v1", sites.ids)
        .wasm()
        .allow(sites.caller.id())
        .admin(sites.caller.id())
        .eligible(sites.workers[0].id())
        .eligible(sites.workers[1].id())
        .request::<Add>()
        .unwrap()
        .message::<Reset>()
        .unwrap()
}

async fn open(
    sites: &Sites,
    plan: &Placement,
    dir: &Path,
    resume: bool,
) -> anyhow::Result<Vec<PlacementHandle>> {
    let mut group = Vec::new();
    for (index, node) in sites.voters.iter().enumerate() {
        let path = dir.join(index.to_string());
        group.push(if resume {
            node.resume_placement(plan, path).await?
        } else {
            node.create_placement(plan, path).await?
        });
    }
    Ok(group)
}

async fn close(group: &[PlacementHandle]) {
    for handle in group {
        handle.shutdown().await;
    }
}

#[acton_test]
async fn upload_move_trap_upgrade_and_cold_restart_without_local_code() -> anyhow::Result<()> {
    let sites = Sites::start().await?;
    let plan = plan(&sites);
    let dir = tempfile::tempdir()?;
    let group = open(&sites, &plan, dir.path(), false).await?;
    let [a, b] = sites.workers.each_ref().map(Node::id);
    let first = sites.workers[0].offer_wasm(&plan)?;
    let control = sites.caller.deployment(&plan)?;
    let remote = sites.caller.placed_actor(&plan)?;
    assert!(sites.workers[0].deployment(&plan).is_err());
    control
        .wait_for(WAIT, |s| s.phase == Phase::AwaitingModule)
        .await?;
    assert_eq!(remote.peer(), Err(DeliveryError::NoRoute));
    assert_eq!(
        control.deploy(b"invalid").await,
        Err(DeliveryError::InvalidMessage)
    );
    assert_eq!(
        control.deploy(&vec![0; WasmModule::MAX_BYTES + 1]).await,
        Err(DeliveryError::TooLarge)
    );
    let binary = wat::parse_str(SOURCE)?;
    let hash = WasmModule::compile(&binary)?.digest();
    let status = control.deploy(&binary).await?;
    assert_eq!(status.module, Some(hash));
    let installed = control.wait_running(WAIT).await?;
    assert_eq!(installed.worker, Some(a));
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(37)).await?, 37);
    let second = sites.workers[1].offer_wasm(&plan)?;
    let moved = control.relocate(b).await?;
    assert_eq!(moved.worker, Some(b));
    assert!(moved.epoch > installed.epoch);
    assert_eq!(first.epoch(), None);
    assert_eq!(second.epoch(), Some(moved.epoch));
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(5)).await?, 42);
    assert_eq!(
        remote.ask(Add(u32::MAX)).await,
        Err(DeliveryError::GuestTrap)
    );
    assert_eq!(control.status().await?.epoch, moved.epoch);
    assert_eq!(remote.ask(Add(0)).await?, 42);
    let forbidden = wat::parse_str(SOURCE.replacen(
        "(module",
        r#"(module (import "wasi_snapshot_preview1" "fd_read" (func))"#,
        1,
    ))?;
    assert_eq!(control.deploy(&forbidden).await, Err(DeliveryError::Denied));
    assert_eq!(control.status().await?.module, Some(hash));
    assert_eq!(remote.ask(Add(0)).await?, 42);

    // Upgrade the guest in place. The new version adds one extra unit
    // per call and is much larger than an ordered actor snapshot.
    let updated = SOURCE.replace(
        "(i32.add (local.get $value) (local.get $prior))",
        "(i32.add (i32.const 1) (i32.add (local.get $value) (local.get $prior)))",
    );
    let custom = format!("(module (@custom \"payload\" \"{}\")", "a".repeat(110_000));
    let upgraded = wat::parse_str(updated.replacen("(module", &custom, 1))?;
    assert!(upgraded.len() > 110_000);
    let new_hash = WasmModule::compile(&upgraded)?.digest();
    assert_ne!(new_hash, hash);
    let changed = control.deploy(&upgraded).await?;
    assert_eq!(changed.module, Some(new_hash));
    control.wait_running(WAIT).await?;
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(0)).await?, 43);
    close(&group).await;
    first.shutdown().await;
    second.shutdown().await;
    let restart = sites.workers[0].offer_wasm(&plan)?;
    let resumed = open(&sites, &plan, dir.path(), true).await?;
    let recovered = control
        .wait_for(WAIT, |s| {
            s.phase == Phase::Running && s.epoch > changed.epoch
        })
        .await?;
    assert_eq!(recovered.module, Some(new_hash));
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(5)).await?, 49);
    remote.send(Reset).await?;
    assert_eq!(remote.ask(Add(0)).await?, 1);
    assert_eq!(sites.hosts[0].actor_count(), 0);
    restart.shutdown().await;
    close(&resumed).await;
    sites.shutdown().await
}

#[acton_test]
async fn a_fresh_voter_recovers_code_and_state_before_the_old_nodes_leave() -> anyhow::Result<()> {
    let sites = Sites::start().await?;
    let plan = plan(&sites);
    let dir = tempfile::tempdir()?;
    let mut group = open(&sites, &plan, dir.path(), false).await?;
    let first = sites.workers[0].offer_wasm(&plan)?;
    let control = sites.caller.deployment(&plan)?;
    let remote = sites.caller.placed_actor(&plan)?;
    control
        .wait_for(WAIT, |s| s.phase == Phase::AwaitingModule)
        .await?;
    let module = wat::parse_str(SOURCE)?;
    control.deploy(&module).await?;
    let active = control.wait_running(WAIT).await?;
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(21)).await?, 21);
    let primary = sites
        .ids
        .iter()
        .position(|&id| id == active.primary)
        .unwrap();
    let other = (primary + 1) % 3;
    group[other].shutdown().await;
    let fresh = dir.path().join("fresh");
    group[other] = sites.voters[other]
        .replace_placement(&plan, &fresh, 2)
        .await?;
    let data = fresh.with_added_extension("modules");
    runtime::time::timeout(WAIT, async {
        while !std::fs::metadata(&data).is_ok_and(|file| file.len() > module.len() as u64) {
            runtime::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    let second = sites.workers[1].offer_wasm(&plan)?;
    sites.workers[0].shutdown().await;
    assert_eq!(first.epoch(), None);
    sites.voters[primary].shutdown().await;
    let recovered = control
        .wait_for(WAIT, |s| {
            s.primary != active.primary && s.worker == Some(sites.workers[1].id())
        })
        .await?;
    assert_eq!(recovered.module, active.module);
    remote.wait_available(WAIT).await?;
    assert_eq!(remote.ask(Add(21)).await?, 42);
    second.shutdown().await;
    close(&group).await;
    sites.shutdown().await
}

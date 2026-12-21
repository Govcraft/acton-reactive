//! Mergeable actors acknowledge local writes and converge across restarts.
#![cfg(all(feature = "crdt", unix))]

#[path = "../examples/support/peers.rs"]
mod peers;

use std::{io, time::Duration};

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, NodeConfig, PeerId},
    durable::{GrowOnlyCounter, MergeActor, MergeConfig},
    prelude::ActonApp,
};
use acton_test::prelude::*;
use peers::{identities, loopback, name};
use serde::{Deserialize, Serialize};

const WAIT: Duration = Duration::from_secs(6);

fn address() -> AgentUri {
    AgentUri::parse("agent://lab.example/counters/total_01h455vb4pex5vsknk084sn02q").unwrap()
}

#[acton_test]
async fn concurrent_offline_increments_survive_restarts_and_repair_over_tls() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let [a, b] = identities();
    let left = app.start_node(NodeConfig::new(loopback(), a.clone()).allow(b.id()))?;
    let right = app.start_node(NodeConfig::new(loopback(), b.clone()).allow(a.id()))?;
    let west = MergeConfig::new(address(), [a.id(), b.id()], dir.path().join("west"))
        .with_interval(Duration::from_millis(25));
    let east = MergeConfig::new(address(), [b.id(), a.id()], dir.path().join("east"))
        .with_interval(Duration::from_millis(25));
    let first = left
        .create_merge_actor::<GrowOnlyCounter>(west.clone())
        .await?;
    let second = right
        .create_merge_actor::<GrowOnlyCounter>(east.clone())
        .await?;
    assert_eq!(left.peers(), []);
    assert_eq!(first.update(4).await?.state.total(), 4);
    assert_eq!(second.update(7).await?.state.total(), 7);
    assert_eq!(first.update(1).await?.state.total(), 5);

    // Reopen both disconnected journals. Only then introduce a seed.
    first.shutdown().await;
    right.shutdown().await;
    let first = left
        .resume_merge_actor::<GrowOnlyCounter>(west.clone())
        .await?;
    assert_eq!(first.current().state.total(), 5);
    let reconnected = app.start_node(NodeConfig::new(loopback(), b.clone()).seed(
        a.id(),
        left.local_addr(),
        name(),
    ))?;
    let second = reconnected
        .resume_merge_actor::<GrowOnlyCounter>(east.clone())
        .await?;
    let a_state = first
        .wait_for(WAIT, |counter| counter.total() == 12)
        .await?;
    let b_state = second
        .wait_for(WAIT, |counter| counter.total() == 12)
        .await?;
    assert_eq!(a_state.state, b_state.state);
    assert_eq!(a_state.state.contribution(a.id()), 5);
    assert_eq!(a_state.state.contribution(b.id()), 7);
    assert_eq!(first.update(0).await?, a_state);
    reconnected.shutdown().await;
    left.wait_disconnected(b.id(), WAIT).await?;
    assert_eq!(first.update(3).await?.state.total(), 15);
    let isolated = app.start_node(NodeConfig::new(loopback(), b.clone()).allow(a.id()))?;
    let second = isolated
        .resume_merge_actor::<GrowOnlyCounter>(east.clone())
        .await?;
    assert_eq!(second.current(), b_state);
    assert_eq!(second.update(2).await?.state.total(), 14);
    isolated.shutdown().await;
    let reconnected =
        app.start_node(NodeConfig::new(loopback(), b).seed(a.id(), left.local_addr(), name()))?;
    let second = reconnected
        .resume_merge_actor::<GrowOnlyCounter>(east)
        .await?;
    let final_a = first
        .wait_for(WAIT, |counter| counter.total() == 17)
        .await?;
    let final_b = second
        .wait_for(WAIT, |counter| counter.total() == 17)
        .await?;
    assert_eq!(final_a.state, final_b.state);
    first.shutdown().await;
    let restored = left.resume_merge_actor::<GrowOnlyCounter>(west).await?;
    assert_eq!(restored.current(), final_a);
    app.shutdown_all().await
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct HighWater(u64);

impl MergeActor for HighWater {
    const SCHEMA: &'static str = "test.maximum.v1";
    type Command = u64;

    fn apply(&mut self, _: PeerId, value: u64) -> Result<(), DeliveryError> {
        self.0 = value;
        Ok(())
    }

    fn merge(&mut self, other: &Self) {
        self.0 = self.0.max(other.0);
    }

    fn valid(&self, _: &[PeerId]) -> bool {
        self.0 <= 100
    }
}

#[acton_test]
async fn a_custom_merge_actor_rejects_regressions_and_invalid_recovery() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let [a, b] = identities();
    let members = [a.id(), b.id()];
    let actor = MergeConfig::new(address(), members, dir.path().join("maximum"));
    let left = app.start_node(NodeConfig::new(loopback(), a).allow(b.id()))?;
    let high = left.create_merge_actor::<HighWater>(actor.clone()).await?;
    let accepted = high.update(30).await?;
    assert_eq!(high.update(20).await, Err(DeliveryError::Conflict));
    assert_eq!(high.update(110).await, Err(DeliveryError::InvalidMessage));
    assert_eq!(high.current(), accepted);
    high.shutdown().await;
    assert_eq!(
        left.resume_merge_actor::<GrowOnlyCounter>(actor.clone())
            .await
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        left.create_merge_actor::<HighWater>(actor.clone())
            .await
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    let restored = left.resume_merge_actor::<HighWater>(actor).await?;
    assert_eq!(restored.current(), accepted);
    app.shutdown_all().await
}

#[acton_test]
async fn a_duplicate_merge_group_cannot_leave_a_second_journal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let [a, b] = identities();
    let mut config = MergeConfig::new(address(), [a.id(), b.id()], dir.path().join("first"));
    let node = app.start_node(NodeConfig::new(loopback(), a).allow(b.id()))?;
    let first = node
        .create_merge_actor::<GrowOnlyCounter>(config.clone())
        .await?;
    config.path.set_file_name("duplicate");
    assert!(node
        .create_merge_actor::<GrowOnlyCounter>(config.clone())
        .await
        .is_err());
    assert!(!config.path.exists());
    assert!(!config.path.with_added_extension("lock").exists());
    assert_eq!(first.update(8).await?.state.total(), 8);
    app.shutdown_all().await
}

//! Run on Unix with `cargo run -p acton-reactive --features crdt --example offline_counter`.
//! Temporary journals hold independent counts until the nodes connect.

#[path = "../support/peers.rs"]
mod peers;

use std::time::Duration;

use acton_reactive::{
    distributed::{AgentUri, NodeConfig},
    durable::{GrowOnlyCounter, MergeConfig},
    prelude::*,
};
use peers::{identities, loopback, name};

const WAIT: Duration = Duration::from_secs(10);

#[acton_main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let address = AgentUri::parse("agent://lab.example/counters/total_01h455vb4pex5vsknk084sn02q")?;
    let [a, b] = identities();
    let members = [a.id(), b.id()];
    let west = MergeConfig::new(address.clone(), members, dir.path().join("west"));
    let east = MergeConfig::new(address, members, dir.path().join("east"));

    // Trust is configured on both sides, but neither has a seed yet.
    let left = app.start_node(NodeConfig::new(loopback(), a.clone()).allow(b.id()))?;
    let right = app.start_node(NodeConfig::new(loopback(), b.clone()).allow(a.id()))?;
    let first = left.create_merge_actor::<GrowOnlyCounter>(west).await?;
    let second = right
        .create_merge_actor::<GrowOnlyCounter>(east.clone())
        .await?;
    assert_eq!(first.update(3).await?.state.total(), 3);
    assert_eq!(second.update(4).await?.state.total(), 4);
    println!("Disconnected nodes committed local totals of 3 and 4.");

    // Reopen the second journal with the original identity and a route to the first.
    right.shutdown().await;
    let connected =
        app.start_node(NodeConfig::new(loopback(), b).seed(a.id(), left.local_addr(), name()))?;
    let restored = connected
        .resume_merge_actor::<GrowOnlyCounter>(east)
        .await?;
    let west = first.wait_for(WAIT, |state| state.total() == 7).await?;
    let east = restored.wait_for(WAIT, |state| state.total() == 7).await?;
    assert_eq!(west.state, east.state);
    println!(
        "Both nodes now report {} after restart and reconciliation.",
        west.state.total()
    );
    app.shutdown_all().await
}

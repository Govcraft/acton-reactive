//! Run on Unix with `cargo run -p acton-reactive --features ordered --example ordered_failover`.
//! Three voters and an external caller use independent loopback listeners.
//! The certificates and journals live only for this demonstration.

#[path = "../support/peers.rs"]
mod peers;

use std::time::Duration;

use acton_reactive::{
    distributed::{AgentUri, Identity, Node, NodeConfig, RemoteRequest},
    durable::{DurableActor, DurableRequest, RecordedInput, ReplicaConfig},
    prelude::*,
};
use anyhow::Context;
use peers::{identities, loopback, name};
use serde::{Deserialize, Serialize};

const WAIT: Duration = Duration::from_secs(10);

#[acton_message(wire)]
struct Add(u64);

impl Request for Add {
    type Response = (u64, u64);
}

impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "example.add.v1";
}

#[derive(Default, Serialize, Deserialize)]
struct Meter(u64);

impl DurableActor for Meter {
    const SCHEMA: &'static str = "example.meter.v1";
    type Command = Add;
    type Reply = (u64, u64);

    fn apply(&mut self, command: Add, input: RecordedInput) -> Self::Reply {
        self.0 = self.0.saturating_add(command.0);
        (self.0, input.tick)
    }
}

#[acton_main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let address = AgentUri::parse("agent://lab.example/meters/meter_01h455vb4pex5vsknk084sn02q")?;
    let [a, b, c, user] = identities();
    let voters = [a, b, c];
    let ids = voters.each_ref().map(Identity::id);
    let caller = user.id();
    let mut client = NodeConfig::new(loopback(), user);
    let mut nodes = Vec::<Node>::new();
    let mut replicas = Vec::new();

    // Each pair needs only one dialer. Both sides pin the other's certificate.
    for (index, identity) in voters.into_iter().enumerate() {
        let mut config = NodeConfig::new(loopback(), identity).allow(caller);
        for &peer in &ids[index + 1..] {
            config = config.allow(peer);
        }
        for peer in &nodes {
            config = config.seed(peer.id(), peer.local_addr(), name());
        }
        let node = app.start_node(config)?;
        client = client.seed(node.id(), node.local_addr(), name());
        let journal = dir.path().join(format!("voter-{index}"));
        let settings = ReplicaConfig::new(address.clone(), ids, journal).allow(caller);
        replicas.push(node.create_replica::<Meter>(settings).await?);
        nodes.push(node);
    }

    let client = app.start_node(client)?;
    let meter = client.durable_actor::<Meter>(&address, ids)?;
    let first = DurableRequest::new(1, Add(21)).with_input(RecordedInput { tick: 42, seed: 7 });
    let receipt = meter.ask(first.clone(), WAIT).await?;
    assert_eq!(receipt, (21, 42));
    println!("The quorum committed 21 at tick 42.");

    let primary = client.actor(&address).peer()?;
    let failed = nodes
        .iter()
        .find(|node| node.id() == primary)
        .context("unknown primary")?;
    failed.shutdown().await;
    client.wait_disconnected(primary, WAIT).await?;

    // The new primary returns the stored reply even if the first reply was lost.
    assert_eq!(meter.ask(first, WAIT).await?, receipt);
    let second = DurableRequest::new(2, Add(13)).with_input(RecordedInput { tick: 45, seed: 8 });
    assert_eq!(meter.ask(second, WAIT).await?, (34, 45));
    assert_ne!(client.actor(&address).peer()?, primary);
    for (node, replica) in nodes.iter().zip(&replicas) {
        if node.id() != primary {
            // The retry did not consume a position in the replicated log.
            replica.wait_for(WAIT, |s| s.committed == 2).await?;
        }
    }
    println!("After failover the retry returned 21. Adding 13 brought the total to 34.");
    app.shutdown_all().await
}

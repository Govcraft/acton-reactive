//! Multi-node durability with real Acton schedulers, sockets and files.
#![cfg(all(feature = "durable", unix))]

#[path = "support/peers.rs"]
mod peers;

use std::{io, time::Duration};

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Identity, Node, NodeConfig, PeerId, RemoteActor},
    durable::{
        DurableActor, DurableRequest, RecordedInput, ReplicaConfig, ReplicaHandle, ReplicaRole,
    },
    prelude::*,
};
use acton_test::prelude::*;
use peers::{identities, loopback, name};
use serde::{Deserialize, Serialize};

const WAIT: Duration = Duration::from_secs(8);

fn address() -> AgentUri {
    AgentUri::parse("agent://lab.example/meters/meter_01h455vb4pex5vsknk084sn02q").unwrap()
}

#[acton_message(wire)]
struct Add(u64);

impl Request for Add {
    type Response = (u64, u64, u64);
}

impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "test.meter.add.v1";
}

#[derive(Default, Serialize, Deserialize)]
struct Meter(u64);

impl DurableActor for Meter {
    const SCHEMA: &'static str = "test.meter.v1";
    type Command = Add;
    type Reply = (u64, u64, u64);

    fn apply(&mut self, command: Add, input: RecordedInput) -> Self::Reply {
        self.0 += command.0;
        (self.0, input.tick, input.seed)
    }
}

const fn add(sequence: u64, amount: u64) -> DurableRequest<Add> {
    DurableRequest::new(sequence, Add(amount)).with_input(RecordedInput {
        tick: sequence * 4,
        seed: sequence * 7,
    })
}

struct Cluster {
    _dir: tempfile::TempDir,
    nodes: Vec<Node>,
    client: Node,
    keys: [Identity; 3],
    settings: Vec<ReplicaConfig>,
    replicas: Vec<ReplicaHandle<Meter>>,
}

impl Cluster {
    async fn start(app: &ActorRuntime) -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let [a, b, c, user] = identities();
        let keys = [a, b, c];
        let ids = keys.each_ref().map(Identity::id);
        let mut nodes = Vec::<Node>::new();
        let caller = user.id();
        let mut client = NodeConfig::new(loopback(), user);
        for identity in &keys {
            let mut config = NodeConfig::new(loopback(), identity.clone());
            for id in ids {
                if id != identity.id() {
                    config = config.allow(id);
                }
            }
            for peer in &nodes {
                config = config.seed(peer.id(), peer.local_addr(), name());
            }
            let node = app.start_node(config.allow(caller))?;
            client = client.seed(node.id(), node.local_addr(), name());
            nodes.push(node);
        }
        let client = app.start_node(client)?;
        for node in &nodes {
            client.wait_connected(node.id(), WAIT).await?;
            for other in &nodes {
                if node.id() != other.id() {
                    node.wait_connected(other.id(), WAIT).await?;
                }
            }
        }
        let mut settings = Vec::new();
        let mut replicas = Vec::new();
        for (index, node) in nodes.iter().enumerate() {
            let mut members = ids;
            members.rotate_left(index);
            let config = ReplicaConfig::new(
                address(),
                members,
                dir.path().join(format!("{index}.journal")),
            )
            .allow(client.id())
            .with_pulse(Duration::from_millis(30));
            replicas.push(node.create_replica::<Meter>(config.clone()).await?);
            settings.push(config);
        }
        let cluster = Self {
            _dir: dir,
            nodes,
            client,
            keys,
            settings,
            replicas,
        };
        cluster.remote().wait_available(WAIT).await?;
        Ok(cluster)
    }

    fn remote(&self) -> RemoteActor {
        self.client.actor(&address())
    }

    fn index(&self, peer: PeerId) -> usize {
        self.nodes
            .iter()
            .position(|node| node.id() == peer)
            .unwrap()
    }

    async fn synced(&self, through: u64) -> anyhow::Result<()> {
        let mut root = None;
        for replica in &self.replicas {
            let status = replica
                .wait_for(WAIT, |s| s.committed == through && s.primary.is_some())
                .await?;
            assert_eq!(*root.get_or_insert(status.state_root), status.state_root);
        }
        Ok(())
    }

    async fn stop_node(&self, index: usize) -> anyhow::Result<()> {
        self.nodes[index].shutdown().await;
        self.client
            .wait_disconnected(self.nodes[index].id(), WAIT)
            .await?;
        assert_eq!(self.replicas[index].status().role, ReplicaRole::Stopped);
        Ok(())
    }

    fn reconnect(&mut self, app: &ActorRuntime, index: usize) -> io::Result<()> {
        let mut config = NodeConfig::new(self.nodes[index].local_addr(), self.keys[index].clone())
            .allow(self.client.id());
        for (other, node) in self.nodes.iter().enumerate() {
            if other != index {
                config = config.seed(node.id(), node.local_addr(), name());
            }
        }
        self.nodes[index] = app.start_node(config)?;
        Ok(())
    }
}

#[acton_test]
async fn ordered_commands_are_deduplicated_and_replay_with_their_inputs() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let mut cluster = Cluster::start(&app).await?;
    let actor = cluster.remote();
    assert_eq!(actor.ask(add(0, 7)).await, Err(DeliveryError::OutOfOrder));
    assert_eq!(actor.ask(add(1, 7)).await?, (7, 4, 7));
    assert_eq!(actor.ask(add(1, 7)).await?, (7, 4, 7));
    assert_eq!(actor.ask(add(1, 8)).await, Err(DeliveryError::Conflict));
    assert_eq!(
        actor
            .ask(add(1, 7).with_input(RecordedInput::default()))
            .await,
        Err(DeliveryError::Conflict)
    );
    assert_eq!(actor.ask(add(3, 8)).await, Err(DeliveryError::OutOfOrder));
    assert_eq!(actor.ask(add(2, 8)).await?, (15, 8, 14));
    assert_eq!(actor.ask(add(1, 7)).await, Err(DeliveryError::OutOfOrder));
    cluster.synced(2).await?;
    for replica in &cluster.replicas {
        replica.shutdown().await;
    }
    for (i, node) in cluster.nodes.iter().enumerate() {
        cluster.replicas[i] = node
            .resume_replica::<Meter>(cluster.settings[i].clone())
            .await?;
    }
    cluster.synced(2).await?;
    actor.wait_available(WAIT).await?;
    assert_eq!(actor.ask(add(2, 8)).await?, (15, 8, 14));
    assert_eq!(actor.ask(add(3, 2)).await?, (17, 12, 21));
    cluster.synced(3).await?;
    for replica in &cluster.replicas {
        assert_eq!(replica.status().generation, 2);
    }
    app.shutdown_all().await
}

#[acton_test]
async fn the_new_primary_restores_a_lagging_member_from_a_snapshot() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let mut cluster = Cluster::start(&app).await?;
    let actor = cluster.remote();
    let failed = cluster.index(actor.peer()?);
    assert_eq!(actor.ask(add(1, 10)).await?, (10, 4, 7));
    cluster.stop_node(failed).await?;
    let successor = actor.wait_available(WAIT).await?;
    assert_ne!(successor, cluster.nodes[failed].id());
    assert_eq!(actor.ask(add(1, 10)).await?, (10, 4, 7));
    for seq in 2..=19 {
        assert_eq!(actor.ask(add(seq, 1)).await?, (seq + 9, 4 * seq, 7 * seq));
    }
    cluster.reconnect(&app, failed)?;
    cluster.replicas[failed] = cluster.nodes[failed]
        .resume_replica::<Meter>(cluster.settings[failed].clone())
        .await?;
    cluster.synced(19).await?;
    assert!(cluster.replicas[failed].status().snapshot_through >= 16);
    actor.wait_available(WAIT).await?;
    assert_eq!(actor.ask(add(20, 1)).await?, (29, 80, 140));
    cluster.synced(20).await?;
    app.shutdown_all().await
}

//! Multi-node durability with real Acton schedulers, sockets and files.
#![cfg(all(feature = "ordered", unix))]

#[path = "../examples/support/peers.rs"]
mod peers;

use std::{io, time::Duration};

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Identity, Node, NodeConfig, PeerId, RemoteActor},
    durable::{
        DurableActor, DurableClient, DurableRequest, RecordedInput, ReplicaConfig, ReplicaHandle,
        ReplicaRole,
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
        Self::with_routes(app, |_, peer| Ok(peer.local_addr())).await
    }

    async fn with_routes(
        app: &ActorRuntime,
        mut route: impl FnMut(PeerId, &Node) -> io::Result<std::net::SocketAddr> + Send,
    ) -> anyhow::Result<Self> {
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
                config = config.seed(peer.id(), route(identity.id(), peer)?, name());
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
        cluster.primary().await?;
        Ok(cluster)
    }

    fn remote(&self) -> RemoteActor {
        self.client.actor(&address())
    }

    /// A caller for commands that have to commit. A slow machine can hold an
    /// extra election at any time, which makes a direct call fail.
    fn caller(&self) -> io::Result<DurableClient<Meter>> {
        self.client
            .durable_actor(&address(), self.nodes.iter().map(Node::id))
    }

    /// The replica that alone offers the address. Two of them can offer it
    /// for a moment while an election hands it over.
    async fn primary(&self) -> anyhow::Result<PeerId> {
        let found = runtime::time::timeout(WAIT, async {
            loop {
                match self.remote().wait_available(WAIT).await {
                    Err(DeliveryError::Ambiguous) => {
                        runtime::time::sleep(Duration::from_millis(5)).await;
                    }
                    found => return found,
                }
            }
        });
        Ok(found.await??)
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
    let actor = cluster.caller()?;
    assert_eq!(
        actor.ask(add(0, 7), WAIT).await,
        Err(DeliveryError::OutOfOrder)
    );
    assert_eq!(actor.ask(add(1, 7), WAIT).await?, (7, 4, 7));
    assert_eq!(actor.ask(add(1, 7), WAIT).await?, (7, 4, 7));
    assert_eq!(
        actor.ask(add(1, 8), WAIT).await,
        Err(DeliveryError::Conflict)
    );
    assert_eq!(
        actor
            .ask(add(1, 7).with_input(RecordedInput::default()), WAIT)
            .await,
        Err(DeliveryError::Conflict)
    );
    assert_eq!(
        actor.ask(add(3, 8), WAIT).await,
        Err(DeliveryError::OutOfOrder)
    );
    assert_eq!(actor.ask(add(2, 8), WAIT).await?, (15, 8, 14));
    assert_eq!(
        actor.ask(add(1, 7), WAIT).await,
        Err(DeliveryError::OutOfOrder)
    );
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
    assert_eq!(actor.ask(add(2, 8), WAIT).await?, (15, 8, 14));
    assert_eq!(actor.ask(add(3, 2), WAIT).await?, (17, 12, 21));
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
    let actor = cluster.caller()?;
    assert_eq!(actor.ask(add(1, 10), WAIT).await?, (10, 4, 7));
    let failed = cluster.index(cluster.primary().await?);
    cluster.stop_node(failed).await?;
    let successor = cluster.primary().await?;
    assert_ne!(successor, cluster.nodes[failed].id());
    assert_eq!(actor.ask(add(1, 10), WAIT).await?, (10, 4, 7));
    for seq in 2..=19 {
        assert_eq!(
            actor.ask(add(seq, 1), WAIT).await?,
            (seq + 9, 4 * seq, 7 * seq)
        );
    }
    cluster.reconnect(&app, failed)?;
    cluster.replicas[failed] = cluster.nodes[failed]
        .resume_replica::<Meter>(cluster.settings[failed].clone())
        .await?;
    cluster.synced(19).await?;
    assert!(cluster.replicas[failed].status().snapshot_through >= 16);
    assert_eq!(actor.ask(add(20, 1), WAIT).await?, (29, 80, 140));
    cluster.synced(20).await?;
    app.shutdown_all().await
}

#[acton_test]
async fn an_isolated_primary_cannot_ack_a_new_command() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let mut cluster = Cluster::start(&app).await?;
    let actor = cluster.caller()?;
    assert_eq!(actor.ask(add(1, 4), WAIT).await?, (4, 4, 7));
    cluster.synced(1).await?;
    let peer = cluster.primary().await?;
    let primary = cluster.index(peer);
    let followers = [(primary + 1) % 3, (primary + 2) % 3];
    for i in followers {
        cluster.stop_node(i).await?;
    }
    let result = cluster
        .client
        .actor_at(peer, &address())
        .ask_with_timeout(add(2, 3), Duration::from_millis(450))
        .await;
    assert_eq!(result, Err(DeliveryError::Timeout));
    assert_eq!(cluster.replicas[primary].status().committed, 1);
    for i in followers {
        cluster.reconnect(&app, i)?;
        cluster.replicas[i] = cluster.nodes[i]
            .resume_replica::<Meter>(cluster.settings[i].clone())
            .await?;
    }
    cluster.replicas[primary]
        .wait_for(WAIT, |s| s.view > 0 && s.primary.is_some())
        .await?;
    assert_eq!(actor.ask(add(2, 3), WAIT).await?, (7, 8, 14));
    cluster.synced(2).await?;
    app.shutdown_all().await
}

#[acton_test]
async fn a_lost_journal_requires_explicit_nonvoting_recovery() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let mut cluster = Cluster::start(&app).await?;
    let actor = cluster.caller()?;
    let lost = (cluster.index(cluster.primary().await?) + 1) % 3;
    cluster.stop_node(lost).await?;
    for seq in 1..=12 {
        assert_eq!(actor.ask(add(seq, 1), WAIT).await?, (seq, 4 * seq, 7 * seq));
    }
    cluster.reconnect(&app, lost)?;
    let mut settings = cluster.settings[lost].clone();
    settings.path.set_file_name("replacement.journal");
    let node = &cluster.nodes[lost];
    assert_eq!(
        node.resume_replica::<Meter>(settings.clone())
            .await
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert!(!settings.path.exists());
    assert!(node
        .replace_replica::<Meter>(settings.clone(), 1)
        .await
        .is_err());
    cluster.replicas[lost] = node.replace_replica::<Meter>(settings.clone(), 2).await?;
    cluster.synced(12).await?;
    assert_eq!(cluster.replicas[lost].status().generation, 2);
    assert!(cluster.replicas[lost].status().snapshot_through >= 8);
    assert_eq!(actor.ask(add(13, 1), WAIT).await?, (13, 52, 91));
    cluster.synced(13).await?;
    cluster.replicas[lost].shutdown().await;
    assert_eq!(
        node.create_replica::<Meter>(settings)
            .await
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    app.shutdown_all().await
}

#[derive(Default, Serialize, Deserialize)]
struct RevisedMeter(Meter);

impl DurableActor for RevisedMeter {
    const SCHEMA: &'static str = "test.meter.v2";
    type Command = Add;
    type Reply = (u64, u64, u64);

    fn apply(&mut self, command: Add, input: RecordedInput) -> Self::Reply {
        self.0.apply(command, input)
    }
}

#[acton_test]
async fn wrong_owner_membership_schema_and_corruption_fail_closed() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let cluster = Cluster::start(&app).await?;
    cluster.caller()?.ask(add(1, 4), WAIT).await?;
    cluster.synced(1).await?;
    for replica in &cluster.replicas {
        replica.shutdown().await;
    }
    let settings = cluster.settings[0].clone();
    let before = std::fs::read(&settings.path)?;
    assert!(cluster.nodes[0]
        .resume_replica::<RevisedMeter>(settings.clone())
        .await
        .is_err());
    let mut different = settings.clone();
    different.address = AgentUri::parse(&address().canonical().replace("/meters/", "/other/"))?;
    assert!(cluster.nodes[0]
        .resume_replica::<Meter>(different)
        .await
        .is_err());
    let mut different = settings.clone();
    different.clients.insert(cluster.nodes[1].id());
    assert!(cluster.nodes[0]
        .resume_replica::<Meter>(different)
        .await
        .is_err());
    assert!(cluster.nodes[1]
        .resume_replica::<Meter>(settings.clone())
        .await
        .is_err());
    assert_eq!(std::fs::read(&settings.path)?, before);
    let mut corrupt = before;
    *corrupt.last_mut().unwrap() ^= 1;
    std::fs::write(&settings.path, &corrupt)?;
    assert_eq!(
        cluster.nodes[0]
            .resume_replica::<Meter>(settings.clone())
            .await
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(std::fs::read(&settings.path)?, corrupt);
    app.shutdown_all().await
}

#[acton_test]
async fn a_failed_disk_write_releases_neither_votes_nor_replies() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let cluster = Cluster::start(&app).await?;
    let actor = cluster.caller()?;
    assert_eq!(actor.ask(add(1, 5), WAIT).await?, (5, 4, 7));
    cluster.synced(1).await?;
    let peer = cluster.primary().await?;
    let primary = cluster.index(peer);
    // A preexisting staging directory makes the next atomic replacement
    // fail even with elevated permissions. The committed image is untouched.
    let blocked = cluster.settings[primary].path.with_added_extension("tmp");
    std::fs::create_dir(&blocked)?;
    // Ask this replica alone. The others could commit the command without it.
    let outcome = cluster
        .client
        .actor_at(peer, &address())
        .ask(add(2, 7))
        .await;
    assert!(matches!(
        outcome,
        Err(DeliveryError::Unavailable
            | DeliveryError::StaleRoute
            | DeliveryError::NoRoute
            | DeliveryError::NotPrimary)
    ));
    let failed = cluster.replicas[primary]
        .wait_for(WAIT, |s| s.role == ReplicaRole::Failed)
        .await?;
    assert_eq!(failed.committed, 1);
    std::fs::remove_dir(blocked)?;
    let follower = (primary + 1) % 3;
    let active = cluster.replicas[follower]
        .wait_for(WAIT, |s| s.view > 0 && s.primary.is_some())
        .await?;
    assert_eq!(active.committed, 1);
    assert_eq!(actor.ask(add(2, 1), WAIT).await?, (6, 8, 14));
    app.shutdown_all().await
}

#[path = "support/crash.rs"]
mod crash;

// Forward only encrypted bytes. Dropping one relay cuts that voter link
// without altering the original authenticated client connections.
fn relay(
    target: std::net::SocketAddr,
) -> io::Result<(
    std::net::SocketAddr,
    runtime::task::JoinHandle<io::Result<()>>,
)> {
    use async_io::Async;
    use futures_util::{io::copy, AsyncReadExt, FutureExt};
    use std::net::{TcpListener, TcpStream};

    let listener = Async::<TcpListener>::bind(loopback())?;
    let address = listener.get_ref().local_addr()?;
    let job = runtime::spawn(async move {
        let (left, _) = listener.accept().await?;
        let right = Async::<TcpStream>::connect(target).await?;
        left.get_ref().set_nodelay(true)?;
        right.get_ref().set_nodelay(true)?;
        let (rx_left, mut tx_left) = left.split();
        let (rx_right, mut tx_right) = right.split();
        futures_util::select! {
            n = copy(rx_left, &mut tx_right).fuse() => n?,
            n = copy(rx_right, &mut tx_left).fuse() => n?,
        };
        Ok(())
    });
    Ok((address, job))
}

#[acton_test]
async fn a_client_reaches_the_quorum_while_the_old_primary_still_advertises() -> anyhow::Result<()>
{
    let mut app = ActonApp::launch_async().await;
    let mut links = Vec::new();
    let cluster = Cluster::with_routes(&app, |from, to| {
        let (address, job) = relay(to.local_addr())?;
        links.push((from, to.id(), job));
        Ok(address)
    })
    .await?;
    let members = cluster.nodes.iter().map(Node::id).collect::<Vec<_>>();
    let client = cluster
        .client
        .durable_actor::<Meter>(&address(), members.clone())?;
    let other_schema = cluster
        .client
        .durable_actor::<RevisedMeter>(&address(), members)?;
    assert_eq!(
        other_schema.ask(add(1, 700), WAIT).await,
        Err(DeliveryError::Denied)
    );
    assert_eq!(client.ask(add(1, 42), WAIT).await?, (42, 4, 7));
    cluster.synced(1).await?;
    let old = cluster.primary().await?;
    let leader = cluster.index(old);
    for (from, to, link) in &links {
        if [*from, *to].contains(&old) {
            link.abort();
        }
    }
    for node in &cluster.nodes {
        if node.id() != old {
            node.wait_disconnected(old, WAIT).await?;
        }
    }
    let old_route = cluster.client.actor_at(old, &address());
    let uncertain = runtime::spawn(async move {
        old_route
            .ask_with_timeout(add(2, 1), Duration::from_millis(400))
            .await
    });
    let pending = cluster.replicas[leader]
        .wait_for(WAIT, |s| s.prepared == 2)
        .await?;
    assert_eq!(pending.committed, 1);
    // This call starts before the new primary exists and follows the
    // authorized group as the surviving majority elects a successor.
    assert_eq!(client.ask(add(2, 1), WAIT).await?, (43, 8, 14));
    assert_eq!(uncertain.await?, Err(DeliveryError::Timeout));
    assert_eq!(cluster.remote().peer(), Err(DeliveryError::Ambiguous));
    assert_eq!(client.ask(add(3, 2), WAIT).await?, (45, 12, 21));
    assert_eq!(cluster.replicas[leader].status().committed, 1);
    app.shutdown_all().await?;
    for (_, _, link) in links {
        link.abort();
        let _ = link.await;
    }
    Ok(())
}

#[acton_test]
async fn a_standby_reserves_its_public_address_before_journal_creation() -> anyhow::Result<()> {
    use acton_reactive::distributed::Export;

    let mut app = ActonApp::launch_async().await;
    let cluster = Cluster::start(&app).await?;
    let primary = cluster.index(cluster.primary().await?);
    let standby = (primary + 1) % 3;
    let node = &cluster.nodes[standby];
    let collision = || {
        Export::gateway(&address())
            .allow(cluster.client.id())
            .forward::<Add, _, _>(|_, _| async { Ok((999, 0, 0)) })
    };
    assert_eq!(node.export(collision()?), Err(DeliveryError::Duplicate));
    assert!(!cluster.nodes[primary].withdraw(&address()));
    assert_eq!(cluster.caller()?.ask(add(1, 8), WAIT).await?, (8, 4, 7));

    let mut duplicate = cluster.settings[standby].clone();
    duplicate.path.set_file_name("duplicate.journal");
    assert!(node
        .create_replica::<Meter>(duplicate.clone())
        .await
        .is_err());
    assert!(!duplicate.path.exists());
    assert!(!duplicate.path.with_added_extension("lock").exists());

    cluster.replicas[standby].shutdown().await;
    node.export(collision()?)?;
    assert!(node
        .create_replica::<Meter>(duplicate.clone())
        .await
        .is_err());
    assert!(!duplicate.path.exists());
    assert!(node.withdraw(&address()));
    let restored = node
        .resume_replica::<Meter>(cluster.settings[standby].clone())
        .await?;
    restored.wait_for(WAIT, |s| s.committed == 1).await?;
    app.shutdown_all().await
}

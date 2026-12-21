//! A reset, a lost acknowledgement, and a change of both gateway and voter.
#![cfg(all(feature = "ordered", feature = "portable", unix))]

#[path = "../examples/support/peers.rs"]
mod peers;

use std::time::Duration;

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, DeviceGateway, Identity, Node, NodeConfig, PeerId},
    durable::{DurableActor, DurableRequest, RecordedInput, ReplicaConfig, ReplicaHandle},
    portable::{
        self,
        link::{Frame, MAX_FRAME_LEN},
        routing::{wire::Part, Client, DurableRef, Error, Exchange, Payload, QueueError, Rpc},
        storage::{RamFlash, Scope},
    },
    prelude::*,
};
use acton_test::prelude::*;
use peers::{identities, loopback, name};
use serde::{Deserialize, Serialize};

const WAIT: Duration = Duration::from_secs(8);
const URI: &str = "agent://lab.example/meters/meter_01h455vb4pex5vsknk084sn02q";
const FIRST: Scope = Scope::new([1; 16]);
const SECOND: Scope = Scope::new([2; 16]);
type Queue = DurableRef<'static, Add, RamFlash<512>, 2, 128>;

#[acton_message(wire)]
struct Add(u64);
impl Request for Add {
    type Response = u64;
}
impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "test.device.add.v1";
}
impl portable::Request for Add {
    type Response = u64;
}
impl Rpc for Add {
    const NAME: &'static str = Self::MESSAGE_TYPE;
}
impl Payload for Add {
    fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        self.0.encode(out)
    }
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        u64::decode(bytes).map(Self)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Total(u64);
impl DurableActor for Total {
    const SCHEMA: &'static str = "test.device.total.v1";
    type Command = Add;
    type Reply = u64;
    fn apply(&mut self, command: Add, _: RecordedInput) -> u64 {
        self.0 += command.0;
        self.0
    }
}

struct Device {
    gateway: DeviceGateway<64>,
    lose_result: bool,
}

impl Exchange for Device {
    async fn exchange(
        &mut self,
        request: Frame<'_>,
        response: &mut [u8; MAX_FRAME_LEN],
    ) -> Result<usize, Error> {
        let n = self.gateway.exchange(request, response).await?;
        if self.lose_result
            && matches!(Part::decode(request.payload())?, Part::Deliver(_))
            && matches!(
                Part::decode(Frame::decode(&response[..n])?.payload())?,
                Part::Output(_)
            )
        {
            self.lose_result = false;
            return Err(Error::Disconnected);
        }
        Ok(n)
    }
}

struct Network {
    _dir: tempfile::TempDir,
    nodes: Vec<Node>,
    replicas: Vec<ReplicaHandle<Total>>,
    members: [PeerId; 3],
    gateways: [Node; 2],
    address: AgentUri,
}

impl Network {
    async fn create(app: &ActorRuntime) -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let address = AgentUri::parse(URI)?;
        let [a, b, c, g1, g2] = identities();
        let voters = [a, b, c];
        let members = voters.each_ref().map(Identity::id);
        let edge = [g1.id(), g2.id()];
        let mut nodes = Vec::<Node>::new();
        for voter in voters {
            let id = voter.id();
            let mut config = NodeConfig::new(loopback(), voter)
                .allow(edge[0])
                .allow(edge[1]);
            for peer in members {
                if peer != id {
                    config = config.allow(peer);
                }
            }
            for node in &nodes {
                config = config.seed(node.id(), node.local_addr(), name());
            }
            nodes.push(app.start_node(config)?);
        }
        let gateway = |id| {
            let mut config = NodeConfig::new(loopback(), id);
            for node in &nodes {
                config = config.seed(node.id(), node.local_addr(), name());
            }
            app.start_node(config)
        };
        let gateways = [gateway(g1)?, gateway(g2)?];
        let mut replicas = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            for peer in members.into_iter().chain(edge) {
                if peer != node.id() {
                    node.wait_connected(peer, WAIT).await?;
                }
            }
            let config = ReplicaConfig::new(
                address.clone(),
                members,
                dir.path().join(format!("{i}.journal")),
            )
            .with_pulse(Duration::from_millis(30));
            let config = if i == 0 {
                config
                    .allow_device(SECOND, [edge[1]])?
                    .allow_device(FIRST, edge)?
            } else {
                config
                    .allow_device(FIRST, [edge[1], edge[0]])?
                    .allow_device(SECOND, [edge[1]])?
            };
            replicas.push(node.create_replica::<Total>(config).await?);
        }
        for gateway in &gateways {
            gateway.actor(&address).wait_available(WAIT).await?;
        }
        Ok(Self {
            _dir: dir,
            nodes,
            replicas,
            members,
            gateways,
            address,
        })
    }

    fn connect(
        &self,
        index: usize,
        scope: Scope,
        lose_result: bool,
    ) -> anyhow::Result<Client<Device, 64>> {
        let actor = self.gateways[index].durable_actor::<Total>(&self.address, self.members)?;
        let mut gateway = DeviceGateway::new();
        gateway.register_durable(actor, scope, WAIT)?;
        Ok(Client::new(
            Device {
                gateway,
                lose_result,
            },
            1,
        )?)
    }
}

#[acton_test]
async fn a_lost_reply_survives_primary_and_gateway_failure_without_reapplying_the_command(
) -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let cluster = Network::create(&app).await?;
    let new_host = cluster.gateways[1].actor(&cluster.address);
    let old = new_host.peer()?;
    let mut queue = Queue::create(RamFlash::new(), FIRST, URI)?;
    queue.enqueue(&Add(40))?;
    queue.enqueue(&Add(2))?;
    let session = cluster.connect(0, FIRST, true)?;
    assert_eq!(
        queue.deliver(&session).await,
        Err(QueueError::Routing(Error::Disconnected))
    );
    let flash = queue.into_flash();
    drop(session);
    for replica in &cluster.replicas {
        replica.wait_for(WAIT, |s| s.committed == 1).await?;
        assert_eq!(replica.checkpoint()?.state.0, 40);
    }
    cluster.gateways[0].shutdown().await;
    let failed = cluster.nodes.iter().position(|n| n.id() == old).unwrap();
    cluster.nodes[failed].shutdown().await;
    cluster.gateways[1].wait_disconnected(old, WAIT).await?;
    assert_ne!(new_host.wait_available(WAIT).await?, old);
    let session = cluster.connect(1, FIRST, false)?;
    let mut queue = Queue::resume(flash, FIRST, URI)?;
    let answer = queue.deliver(&session).await?.unwrap();
    assert_eq!((answer.sequence, answer.reply), (1, 40));
    let mut queue = Queue::resume(queue.into_flash(), FIRST, URI)?;
    assert_eq!(queue.saved()?, Some(answer));
    queue.acknowledge(answer.sequence)?;
    assert_eq!(queue.deliver(&session).await?.unwrap().reply, 42);
    queue.acknowledge(2)?;
    for (index, replica) in cluster.replicas.iter().enumerate() {
        if index != failed {
            replica.wait_for(WAIT, |s| s.committed == 2).await?;
            assert_eq!(replica.checkpoint()?.state.0, 42);
        }
    }
    app.shutdown_all().await
}

#[acton_test]
async fn devices_share_a_gateway_without_sharing_authority_or_reply_sequences() -> anyhow::Result<()>
{
    let mut app = ActonApp::launch_async().await;
    let cluster = Network::create(&app).await?;
    let mut a = Queue::create(RamFlash::new(), FIRST, URI)?;
    let mut b = Queue::create(RamFlash::new(), SECOND, URI)?;
    a.enqueue(&Add(11))?;
    b.enqueue(&Add(20))?;
    let first = cluster.connect(1, FIRST, false)?;
    let second = cluster.connect(1, SECOND, false)?;
    let forbidden = cluster.connect(0, SECOND, false)?;
    let denied = Err(QueueError::Routing(Error::Denied));
    assert_eq!(b.deliver(&forbidden).await, denied);
    assert_eq!(a.deliver(&second).await, denied);
    assert_eq!(first.ask(URI, Add(55)).await, Err(Error::Denied));
    let unscoped = cluster.gateways[1].durable_actor::<Total>(&cluster.address, cluster.members)?;
    assert_eq!(
        unscoped.ask(DurableRequest::new(1, Add(1)), WAIT).await,
        Err(DeliveryError::Denied)
    );
    let one = a.deliver(&first).await?.unwrap();
    let two = b.deliver(&second).await?.unwrap();
    assert_eq!((one.sequence, one.reply), (1, 11));
    assert_eq!((two.sequence, two.reply), (1, 31));
    let mut conflicting = Queue::create(RamFlash::new(), FIRST, URI)?;
    conflicting.enqueue(&Add(12))?;
    assert_eq!(
        conflicting.deliver(&first).await,
        Err(QueueError::Routing(Error::Conflict))
    );
    for replica in &cluster.replicas {
        replica.wait_for(WAIT, |s| s.committed == 2).await?;
        assert_eq!(replica.checkpoint()?.state.0, 31);
    }
    app.shutdown_all().await
}

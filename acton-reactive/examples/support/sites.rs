//! Two independent worker runtimes. Only the three control nodes vote.
//! The caller and workers have no direct sessions with each other.
use super::peers::{identities, loopback, name};
use acton_reactive::{
    distributed::{Identity, Node, NodeConfig, PeerId},
    prelude::{ActonApp, ActorRuntime},
};

pub struct Sites {
    pub app: ActorRuntime,
    pub hosts: [ActorRuntime; 2],
    pub voters: Vec<Node>,
    pub ids: [PeerId; 3],
    pub workers: [Node; 2],
    pub caller: Node,
}

impl Sites {
    pub async fn start() -> anyhow::Result<Self> {
        let app = ActonApp::launch_async().await;
        let hosts = [
            ActonApp::launch_async().await,
            ActonApp::launch_async().await,
        ];
        let [a, b, c, first, second, user] = identities();
        let keys = [a, b, c];
        let ids = keys.each_ref().map(Identity::id);
        let mut voters = Vec::<Node>::new();
        for (index, key) in keys.into_iter().enumerate() {
            let mut config = NodeConfig::new(loopback(), key)
                .allow(user.id())
                .allow(first.id())
                .allow(second.id());
            for &other in &ids[index + 1..] {
                config = config.allow(other);
            }
            for node in &voters {
                config = config.seed(node.id(), node.local_addr(), name());
            }
            voters.push(app.start_node(config)?);
        }
        let connect = |runtime: &ActorRuntime, identity: Identity| {
            let config = voters
                .iter()
                .fold(NodeConfig::new(loopback(), identity), |config, node| {
                    config.seed(node.id(), node.local_addr(), name())
                });
            runtime.start_node(config)
        };
        let workers = [connect(&hosts[0], first)?, connect(&hosts[1], second)?];
        let caller = connect(&app, user)?;
        Ok(Self {
            app,
            hosts,
            voters,
            ids,
            workers,
            caller,
        })
    }

    pub async fn shutdown(mut self) -> anyhow::Result<()> {
        for host in &mut self.hosts {
            host.shutdown_all().await?;
        }
        self.app.shutdown_all().await
    }
}

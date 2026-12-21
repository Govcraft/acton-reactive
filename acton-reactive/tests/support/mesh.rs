//! Three mutually authenticated voters and one separately authorized caller.

use acton_reactive::{
    distributed::{Identity, Node, NodeConfig, PeerId},
    prelude::ActorRuntime,
};

use super::peers::{identities, loopback, name};

pub struct Mesh {
    pub voters: Vec<Node>,
    pub ids: [PeerId; 3],
    pub caller: Node,
}

impl Mesh {
    pub fn start(app: &ActorRuntime) -> anyhow::Result<Self> {
        let [a, b, c, user] = identities();
        let keys = [a, b, c];
        let ids = keys.each_ref().map(Identity::id);
        let caller = user.id();
        let mut reader = NodeConfig::new(loopback(), user);
        let mut voters = Vec::<Node>::new();
        for (i, key) in keys.into_iter().enumerate() {
            let mut settings = NodeConfig::new(loopback(), key).allow(caller);
            for &other in &ids[i + 1..] {
                settings = settings.allow(other);
            }
            for other in &voters {
                settings = settings.seed(other.id(), other.local_addr(), name());
            }
            let node = app.start_node(settings)?;
            reader = reader.seed(node.id(), node.local_addr(), name());
            voters.push(node);
        }
        Ok(Self {
            voters,
            ids,
            caller: app.start_node(reader)?,
        })
    }
}

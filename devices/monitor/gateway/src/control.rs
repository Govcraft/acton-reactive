//! One authenticated operator sets a new threshold for this test. Polling
//! the same command is idempotent, including across Acton reconnects.
#[path = "../../../../acton-reactive/examples/support/identity.rs"]
mod identity;

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Export, Node, NodeConfig, ServerName},
    prelude::*,
};
use anyhow::ensure;
use std::{net::Ipv4Addr, path::Path, time::Duration};

const ADDRESS: &str = "agent://lab.example/greenhouse/threshold_01h455vb4pex5vsknk084sn02q";

#[acton_message(wire)]
pub struct SetLimit(pub u8);

#[acton_message(wire)]
pub enum Confirmation {
    Pending,
    Applied(u32),
    Rejected,
}

impl Request for SetLimit {
    type Response = Confirmation;
}

impl RemoteRequest for SetLimit {
    const MESSAGE_TYPE: &'static str = "monitor.threshold.set.v1";
}

pub fn publish(
    app: &ActorRuntime,
    supervisor: ActorHandle,
    bind: &str,
    directory: &str,
) -> anyhow::Result<Node> {
    let (identity, operator) = identity::provisioned(Path::new(directory))?;
    let node = app.start_node(NodeConfig::new(bind.parse()?, identity).allow(operator))?;
    node.export(
        Export::actor(&AgentUri::parse(ADDRESS)?, supervisor)
            .allow(operator)
            .request::<SetLimit>()?,
    )?;
    Ok(node)
}

#[acton_actor]
struct Controller;

#[acton_message]
struct Adjust(u8);

impl Request for Adjust {
    type Response = Result<Confirmation, DeliveryError>;
}

pub async fn adjust(
    app: &mut ActorRuntime,
    gateway: &str,
    name: &str,
    directory: &str,
    limit: u8,
) -> anyhow::Result<()> {
    let (identity, host) = identity::provisioned(Path::new(directory))?;
    let bind = (Ipv4Addr::LOCALHOST, 0).into();
    let node = app.start_node(NodeConfig::new(bind, identity).seed(
        host,
        gateway.parse()?,
        ServerName::try_from(name.to_owned())?,
    ))?;
    let remote = node.actor_at(host, &AgentUri::parse(ADDRESS)?);
    remote.wait_available(Duration::from_secs(5)).await?;
    let mut controller = app.new_actor::<Controller>();
    controller.mutate_on::<Adjust>(move |_, ctx| {
        let target = ctx.message().0;
        let remote = remote.clone();
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(remote.ask(SetLimit(target)).await).await })
    });
    let controller = controller.start().await;
    let response = runtime::time::timeout(Duration::from_secs(30), async {
        let mut waiting = false;
        loop {
            let status = controller.ask(Adjust(limit)).await??;
            ensure!(
                !matches!(status, Confirmation::Rejected),
                "threshold rejected"
            );
            if let Confirmation::Applied(sequence) = status {
                return anyhow::Ok(sequence);
            }
            if !waiting {
                println!("PENDING {limit} for {ADDRESS}");
                waiting = true;
            }
            runtime::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await??;
    println!("APPLIED {limit} at reading {response} for {ADDRESS}");
    Ok(())
}

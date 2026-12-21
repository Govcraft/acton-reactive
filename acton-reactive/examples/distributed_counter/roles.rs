//! Separate hosts load their own credentials. Only the public peer leaf
//! is needed for the pin. Never copy a private key to the other host.

use std::{io, path::Path, time::Duration};

use acton_reactive::{
    distributed::{AgentUri, NodeConfig, ServerName},
    prelude::*,
};

use super::{peers, publish, start_reporter, Record, ADDRESS};

#[path = "../support/identity.rs"]
mod identity;
use identity::provisioned;

pub async fn run(app: &mut ActorRuntime, args: &[String]) -> anyhow::Result<()> {
    let uri = AgentUri::parse(ADDRESS)?;
    match args {
        [role, bind, directory] if role == "serve" => {
            let (identity, caller) = provisioned(Path::new(directory))?;
            let host = app.start_node(NodeConfig::new(bind.parse()?, identity).allow(caller))?;
            publish(app, &host, caller, &uri).await?;
            println!(
                "Counter listening on {}. Press Enter to stop.",
                host.local_addr()
            );
            runtime::task::spawn_blocking(|| io::stdin().read_line(&mut String::new())).await??;
        }
        [role, address, name, directory, amount] if role == "report" => {
            let amount = amount.parse()?;
            let (identity, host) = provisioned(Path::new(directory))?;
            let name = ServerName::try_from(name.clone())?;
            let client = app.start_node(NodeConfig::new(peers::loopback(), identity).seed(
                host,
                address.parse()?,
                name,
            ))?;
            let remote = client.actor_at(host, &uri);
            remote.wait_available(Duration::from_secs(5)).await?;
            let reporter = start_reporter(app, remote).await;
            let total = reporter.ask(Record(amount)).await??;
            println!("The remote counter returned {total}.");
        }
        _ => anyhow::bail!(
            "usage: distributed_counter [serve BIND DIR | report ADDRESS SERVER_NAME DIR AMOUNT]"
        ),
    }
    Ok(())
}

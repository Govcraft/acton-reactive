//! Separate hosts load their own credentials. Only the public peer leaf
//! is needed for the pin. Never copy a private key to the other host.

use std::{fs, io, path::Path, time::Duration};

use acton_reactive::{
    distributed::{
        AgentUri, CertificateDer, Identity, NodeConfig, PeerId, PrivateKeyDer, RootCertStore,
        ServerName,
    },
    prelude::*,
};
use anyhow::Context;

use super::{peers, publish, start_reporter, Record, ADDRESS};

fn provisioned(directory: &Path) -> anyhow::Result<(Identity, PeerId)> {
    let read = |file: &str| {
        let path = directory.join(file);
        fs::read(&path).with_context(|| format!("could not read {}", path.display()))
    };
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(read("ca.der")?))?;
    let leaf = CertificateDer::from(read("cert.der")?);
    let key = PrivateKeyDer::try_from(read("key.der")?).map_err(anyhow::Error::msg)?;
    let identity = Identity::new(vec![leaf], key, roots)?;
    let peer = PeerId::from_certificate(&CertificateDer::from(read("peer.der")?));
    anyhow::ensure!(identity.id() != peer, "provide distinct peer identities");
    Ok((identity, peer))
}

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

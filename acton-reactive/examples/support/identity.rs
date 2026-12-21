//! Load one node's credentials and its intended peer's public leaf.
use std::{fs, path::Path};

use acton_reactive::distributed::{CertificateDer, Identity, PeerId, PrivateKeyDer, RootCertStore};
use anyhow::Context;

pub fn provisioned(directory: &Path) -> anyhow::Result<(Identity, PeerId)> {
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

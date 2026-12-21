//! Ephemeral certificates for loopback integration tests only.
use std::net::{Ipv4Addr, SocketAddr};

use acton_reactive::distributed::{Identity, PrivateKeyDer, RootCertStore, ServerName};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};

pub fn identities<const N: usize>() -> [Identity; N] {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let signer = KeyPair::generate().unwrap();
    let ca = params.self_signed(&signer).unwrap();
    let issuer = Issuer::new(params, signer);
    let mut roots = RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    std::array::from_fn(|_| {
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        Identity::new(
            vec![leaf.der().clone()],
            PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
            roots.clone(),
        )
        .unwrap()
    })
}

pub fn loopback() -> SocketAddr {
    (Ipv4Addr::LOCALHOST, 0).into()
}

pub fn name() -> ServerName<'static> {
    ServerName::try_from("localhost").unwrap()
}

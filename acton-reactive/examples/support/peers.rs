//! Ephemeral certificates for loopback examples and tests only.
use std::net::{Ipv4Addr, SocketAddr};

use acton_reactive::distributed::{Identity, PrivateKeyDer, RootCertStore, ServerName};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Credentials {
    pub(super) ca: Vec<u8>,
    pub(super) leaf: Vec<u8>,
    pub(super) key: Vec<u8>,
}

impl Credentials {
    pub fn identity(&self) -> Identity {
        let mut roots = RootCertStore::empty();
        roots.add(self.ca.clone().into()).unwrap();
        Identity::new(
            vec![self.leaf.clone().into()],
            PrivateKeyDer::try_from(self.key.clone()).unwrap(),
            roots,
        )
        .unwrap()
    }
}

pub fn identities<const N: usize>() -> [Identity; N] {
    credentials().each_ref().map(Credentials::identity)
}

pub fn credentials<const N: usize>() -> [Credentials; N] {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let signer = KeyPair::generate().unwrap();
    let ca = params.self_signed(&signer).unwrap();
    let issuer = Issuer::new(params, signer);
    std::array::from_fn(|_| {
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        Credentials {
            ca: ca.der().to_vec(),
            leaf: leaf.der().to_vec(),
            key: key.serialize_der(),
        }
    })
}

pub fn loopback() -> SocketAddr {
    (Ipv4Addr::LOCALHOST, 0).into()
}

pub fn name() -> ServerName<'static> {
    ServerName::try_from("localhost").unwrap()
}

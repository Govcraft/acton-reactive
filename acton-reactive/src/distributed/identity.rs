//! Mutual authentication for a direct link. A URI never proves peer identity.

use std::{fmt, io, net::TcpStream, sync::Arc};

use async_io::Async;
use futures_rustls::{
    rustls::{self, crypto::aws_lc_rs, server::WebPkiClientVerifier, ClientConfig, ServerConfig},
    TlsAcceptor, TlsConnector, TlsStream,
};
use sha2::{Digest, Sha256};

pub use futures_rustls::{
    pki_types::{CertificateDer, PrivateKeyDer, ServerName},
    rustls::RootCertStore,
};

pub(super) type Socket = TlsStream<Async<TcpStream>>;
const ALPN: &[u8] = b"acton/1";

/// SHA-256 fingerprint of an authenticated node's leaf certificate.
///
/// Provision peer pins through a trusted channel. Changing a certificate
/// also changes the node's identity.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct PeerId([u8; 32]);

impl PeerId {
    /// Identifies a peer by its DER-encoded leaf certificate.
    pub fn from_certificate(leaf: &CertificateDer<'_>) -> Self {
        Self(Sha256::digest(leaf.as_ref()).into())
    }

    /// Uses a fingerprint that was provisioned independently.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The complete certificate fingerprint.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Credentials for an Acton node. Both ends require an authenticated
/// certificate chain and negotiate the Acton application protocol.
#[derive(Clone)]
pub struct Identity {
    id: PeerId,
    client: TlsConnector,
    server: TlsAcceptor,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// Builds a TLS 1.3 identity from a leaf-first chain, private key and
    /// trust anchors. A node that dials and accepts needs both usages.
    pub fn new(
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
        roots: RootCertStore,
    ) -> io::Result<Self> {
        let id = PeerId::from_certificate(chain.first().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "missing node certificate")
        })?);
        let provider = Arc::new(aws_lc_rs::default_provider());
        let versions = &[&rustls::version::TLS13];
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots.clone()), provider.clone())
                .build()
                .map_err(io::Error::other)?;
        let mut server = ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(versions)
            .map_err(io::Error::other)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain.clone(), key.clone_key())
            .map_err(io::Error::other)?;
        server.alpn_protocols = vec![ALPN.to_vec()];
        server.send_tls13_tickets = 0;
        let mut client = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .map_err(io::Error::other)?
            .with_root_certificates(roots)
            .with_client_auth_cert(chain, key)
            .map_err(io::Error::other)?;
        client.alpn_protocols = vec![ALPN.to_vec()];
        client.resumption = rustls::client::Resumption::disabled();
        Ok(Self {
            id,
            client: TlsConnector::from(Arc::new(client)),
            server: TlsAcceptor::from(Arc::new(server)),
        })
    }

    /// The fingerprint other nodes use to authorize this node.
    pub const fn id(&self) -> PeerId {
        self.id
    }

    pub(super) async fn accept(&self, stream: Async<TcpStream>) -> io::Result<(PeerId, Socket)> {
        let socket = Socket::Server(self.server.accept(stream).await?);
        Ok((verified_peer(&socket)?, socket))
    }

    pub(super) async fn connect(
        &self,
        stream: Async<TcpStream>,
        name: ServerName<'static>,
        expected: PeerId,
    ) -> io::Result<Socket> {
        let socket = Socket::Client(self.client.connect(name, stream).await?);
        if verified_peer(&socket)? != expected {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "wrong node certificate",
            ));
        }
        Ok(socket)
    }
}

fn verified_peer(socket: &Socket) -> io::Result<PeerId> {
    let (_, state) = socket.get_ref();
    if state.alpn_protocol() != Some(ALPN) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing Acton protocol",
        ));
    }
    let leaf = state
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::PermissionDenied, "missing peer certificate")
        })?;
    Ok(PeerId::from_certificate(leaf))
}

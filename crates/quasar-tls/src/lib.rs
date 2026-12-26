#![doc = include_str!("../README.md")]
mod stream;
pub use stream::TlsStream;

use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use rustls_platform_verifier::BuilderVerifierExt;
use std::io;
use std::sync::Arc;

/// The library with the ciphers. Everything in Quasar that speaks TLS takes it
/// from here.
// rustls marks it as deprecated only because it can't resist quantum
// computers yet. Its other library needs more than a C compiler to build on
// some systems.
#[allow(deprecated)]
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Which certificates of a server a client accepts.
#[derive(Clone, Debug, Default)]
pub enum Trust {
    /// Those the operating system trusts: any public website.
    #[default]
    System,
    /// Only those signed by one of these certificates, or one of them itself.
    /// For your own servers, without a public certificate authority.
    Only(Certificates),
}

/// One or more certificates.
#[derive(Clone, Debug)]
pub struct Certificates(Vec<CertificateDer<'static>>);

impl Certificates {
    /// Reads the contents of a PEM file (`-----BEGIN CERTIFICATE-----`).
    pub fn from_pem(pem: &[u8]) -> io::Result<Self> {
        let all = CertificateDer::pem_slice_iter(pem).collect::<Result<Vec<_>, _>>();
        let all = all.map_err(invalid)?;
        if all.is_empty() {
            return Err(invalid("no certificate in the PEM text"));
        }
        Ok(Self(all))
    }

    /// Each certificate's bytes (DER).
    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        self.0.iter().map(|der| der.as_ref())
    }
}

/// A server's certificate and its private key. Clones share them.
#[derive(Clone)]
pub struct TlsIdentity(Arc<ServerConfig>);

impl TlsIdentity {
    /// Reads them from the contents of PEM files. `certificates` starts with
    /// the server's own, followed by those that signed it, if any
    /// (`fullchain.pem`). The key can't be protected by a password.
    pub fn from_pem(certificates: &[u8], key: &[u8]) -> io::Result<Self> {
        let chain = Certificates::from_pem(certificates)?.0;
        let key = PrivateKeyDer::from_pem_slice(key).map_err(invalid)?;
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(invalid)?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(invalid)?;
        Ok(Self(Arc::new(config)))
    }
}

impl std::fmt::Debug for TlsIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TlsIdentity")
    }
}

/// How clients connect. Make one and keep it: it also remembers servers, so
/// that connecting again is quicker. Clones share it.
#[derive(Clone)]
pub struct TlsClient(Arc<ClientConfig>);

impl TlsClient {
    /// Accepts servers whose certificate `trust` covers.
    pub fn new(trust: &Trust) -> io::Result<Self> {
        let builder = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(invalid)?;
        let builder = match trust {
            Trust::System => builder.with_platform_verifier().map_err(invalid)?,
            Trust::Only(certificates) => {
                let mut roots = RootCertStore::empty();
                for certificate in &certificates.0 {
                    roots.add(certificate.clone()).map_err(invalid)?;
                }
                builder.with_root_certificates(roots)
            }
        };
        Ok(Self(Arc::new(builder.with_no_client_auth())))
    }
}

impl std::fmt::Debug for TlsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TlsClient")
    }
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

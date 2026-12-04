//! The native host's TLS connector: a `rustls` client configuration built once, shared by every session it makes.

use super::{RustlsStream, Untrusted};
use aethereal_tls::{AlpnProtocol, TlsConnector, TlsFailure, TlsSession};
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection};
use rustls_platform_verifier::Verifier;
use std::sync::Arc;

/// The native host's TLS connector (ADR-0067): `rustls` over `aws-lc-rs`, TLS 1.3 and, for an older server, 1.2, the
/// hybrid post-quantum `X25519MLKEM768` offered first, each server's chain checked by the platform's verifier against
/// its trust store and the extra roots it was given.
///
/// Its configurations are built once and never change, so every job that makes a session shares them with no lock:
/// one offering no application protocol, and one offering HTTP/1.1, as the HTTP client asks; a session that offers
/// another list is made from a copy, which shares the same verifier and resumption cache.
pub struct RustlsConnector {
    /// The configuration that offers no application protocol.
    bare: Arc<ClientConfig>,
    /// The configuration that offers HTTP/1.1 alone.
    http: Arc<ClientConfig>,
}

impl RustlsConnector {
    /// The connector trusting the platform's roots and `extra_roots`, its cryptography `aws-lc-rs`'s with its default
    /// key exchanges, `X25519MLKEM768` first: built from its own provider, never the process's default, so no other
    /// code in the process can change what it offers.
    ///
    /// # Errors
    ///
    /// [`Untrusted::Verifier`] when a root it was given is no certificate authority's, or the platform has no roots
    /// and none were given; [`Untrusted::Configuration`] when the provider offers none of the protocol versions.
    pub fn new(extra_roots: Vec<CertificateDer<'static>>) -> Result<Self, Untrusted> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let verifier: Arc<dyn ServerCertVerifier> = if extra_roots.is_empty() {
            Arc::new(Verifier::new(Arc::clone(&provider)).map_err(Untrusted::Verifier)?)
        } else {
            Arc::new(Verifier::new_with_extra_roots(extra_roots, Arc::clone(&provider)).map_err(Untrusted::Verifier)?)
        };
        let bare = configured(provider, verifier)?;
        let http = offering(&bare, &[AlpnProtocol::HTTP_1_1.as_str()]);

        Ok(Self { bare: Arc::new(bare), http: Arc::new(http) })
    }

    /// The configuration that offers `alpn`, in order.
    fn configuration(&self, alpn: &[&str]) -> Arc<ClientConfig> {
        let http = [AlpnProtocol::HTTP_1_1.as_str()];
        if alpn.is_empty() {
            return Arc::clone(&self.bare);
        }
        if alpn == http {
            return Arc::clone(&self.http);
        }

        Arc::new(offering(&self.bare, alpn))
    }
}

impl TlsConnector for RustlsConnector {
    fn connect(&self, host: &str, alpn: &[&str]) -> Result<TlsSession, TlsFailure> {
        let name = ServerName::try_from(host).map_err(|_| TlsFailure::InvalidName)?.to_owned();
        let connection =
            ClientConnection::new(self.configuration(alpn), name).map_err(|_| TlsFailure::ProtocolError)?;

        Ok(TlsSession::new(RustlsStream::new(connection)))
    }
}

/// A client configuration of `provider`'s safe protocol versions, TLS 1.3 and 1.2, checking servers with `verifier`,
/// presenting no certificate of its own, and offering no application protocol.
fn configured(provider: Arc<CryptoProvider>, verifier: Arc<dyn ServerCertVerifier>) -> Result<ClientConfig, Untrusted> {
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(Untrusted::Configuration)?
        .dangerous()
        // The platform's verifier is the checking one, not a way around checking: `rustls` names every custom
        // verifier dangerous.
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();

    Ok(config)
}

/// A copy of `base`, sharing its verifier and resumption cache, offering the application protocols `alpn` in order.
fn offering(base: &ClientConfig, alpn: &[&str]) -> ClientConfig {
    let mut config = base.clone();
    config.alpn_protocols = alpn.iter().map(|protocol| protocol.as_bytes().to_vec()).collect();

    config
}

//! The TLS capability on the native host (ADR-0066): a connector over `rustls`, its cryptography `aws-lc-rs`'s, which
//! prefers the hybrid post-quantum key exchange `X25519MLKEM768` and falls back to a classical one for a server that
//! offers none, its trust the platform's, and its bootstrap, which serves it.

mod connector;
#[cfg(feature = "harness")]
pub mod served;
mod stream;

pub use connector::RustlsConnector;
pub use stream::RustlsStream;

use crate::Headless;
use aethereal_actor::Service;
use aethereal_data::Plain;
use aethereal_substrate::{Bootstrap, Bootstrapping, Serves, Unbuilt};
use aethereal_tls::{Tls, TlsConnector, TlsSettings};
use core::error::Error;
use core::fmt::{self, Display, Formatter};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::{self, PemObject};
use std::path::PathBuf;
use std::sync::Arc;
use std::{fs, io};

/// The TLS capability's section on the native host, `tls`: the capability's limits, and the roots it trusts beside the
/// platform's (ADR-0028, ADR-0066).
#[derive(Plain, Debug, Clone, PartialEq, Eq, Default)]
#[kind(name = "aether.tls.boot_settings")]
#[settings]
pub struct TlsBootSettings {
    /// The capability's limits on connections, their handshakes, and what each holds.
    pub limits: TlsSettings,
    /// A PEM file of certificate authorities trusted beside the platform's: a private hub's, or a test's. None trusts
    /// the platform's alone.
    #[flag]
    pub extra_roots: Option<String>,
}

/// Why the native host's TLS did not start: the roots it was to trust beside the platform's could not be read, or no
/// verifier could be built over them.
#[derive(Debug)]
pub enum Untrusted {
    /// The file of extra roots at this path could not be read.
    Unread { path: PathBuf, why: io::Error },
    /// The file of extra roots at this path holds a certificate PEM does not read, or none.
    Unparsed { path: PathBuf, why: Option<pem::Error> },
    /// No verifier could be built: a root it was given is no certificate authority's, or the platform has no roots
    /// and none were given.
    Verifier(rustls::Error),
    /// The client's configuration was refused: its provider supports none of the protocol versions it asks.
    Configuration(rustls::Error),
}

impl Display for Untrusted {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unread { path, why } => write!(f, "the extra roots at {} were not read: {why}", path.display()),
            Self::Unparsed { path, why: Some(why) } => {
                write!(f, "the extra roots at {} are not PEM certificates: {why}", path.display())
            }
            Self::Unparsed { path, why: None } => {
                write!(f, "the extra roots at {} hold no certificate", path.display())
            }
            Self::Verifier(why) => write!(f, "no certificate verifier was built: {why}"),
            Self::Configuration(why) => write!(f, "the client's configuration was refused: {why}"),
        }
    }
}

impl Error for Untrusted {}

impl TlsBootSettings {
    /// The connector these settings describe: built over the platform's trust store and the extra roots they name, read
    /// from their file now.
    ///
    /// # Errors
    ///
    /// [`Untrusted`] when the extra roots cannot be read, or no verifier can be built over them.
    pub fn open_connector(&self) -> Result<RustlsConnector, Untrusted> {
        let extra_roots = self.extra_roots.as_deref().map(read_roots).transpose()?.unwrap_or_default();

        RustlsConnector::new(extra_roots)
    }
}

/// The TLS capability on the headless host, as [`bootstrap_tls`] stands it up on every native host (ADR-0066).
impl Bootstrap<Headless> for Tls {
    const SECTION: &'static str = "tls";
    type Settings = TlsBootSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: TlsBootSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_tls(&settings, cx)
    }
}

/// The TLS capability's bootstrap on a native host, whichever it is: its connector, built once as it starts over the
/// platform's trust store and the extra roots its settings name, served into the services the host's runners hand
/// every job, and the root begun (ADR-0029, ADR-0034, ADR-0066). The headless host's bootstrap is this, and the
/// desktop's.
///
/// # Errors
///
/// [`Unbuilt::Failed`] when the extra roots cannot be read, or no verifier can be built, as [`Untrusted`] says, and
/// [`Unbuilt::Refused`] when the root was refused as it began.
pub fn bootstrap_tls<H>(settings: &TlsBootSettings, cx: &mut Bootstrapping<'_, H, Tls>) -> Result<(), Unbuilt>
where
    H: Serves<Service<dyn TlsConnector>>,
{
    let connector = settings.open_connector().map_err(|why| Unbuilt::Failed(Box::new(why)))?;
    cx.serve(Service::<dyn TlsConnector>::of(Arc::new(connector)));
    cx.begin(&(), settings.limits.config())?;

    Ok(())
}

/// Every certificate in the PEM file at `path`: at least one.
fn read_roots(path: &str) -> Result<Vec<CertificateDer<'static>>, Untrusted> {
    let path = PathBuf::from(path);
    #[allow(clippy::disallowed_methods, reason = "the host reads its own trust as it starts, never through `Files`")]
    let read = fs::read(&path);
    let pem = match read {
        Ok(pem) => pem,
        Err(why) => return Err(Untrusted::Unread { path, why }),
    };
    let roots: Result<Vec<CertificateDer<'static>>, pem::Error> = CertificateDer::pem_slice_iter(&pem).collect();

    match roots {
        Ok(roots) if !roots.is_empty() => Ok(roots),
        Ok(_) => Err(Untrusted::Unparsed { path, why: None }),
        Err(why) => Err(Untrusted::Unparsed { path, why: Some(why) }),
    }
}

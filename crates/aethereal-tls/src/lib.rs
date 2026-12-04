//! The TLS capability (ADR-0066): one root, [`Tls`], whose children run a client TLS session over a TCP connection.
//!
//! An actor asks the root to [`Connect`] to a host at its typed path, `path::<Tls>(())`, naming the application
//! protocols it offers (ALPN) and how the connection frames what it reads. The root asks `Tcp` to dial, and stands a
//! [`TlsDialed`] up beneath it on the connection, which is its connection's only reader from its first turn. The child
//! runs the handshake off the step, on a compute runner, through the host's [`TlsConnector`], and only once it has
//! succeeded is the asker answered with it: a connection read through a [`Reading`] stream and written with [`Write`],
//! finished with [`Finish`] and hung up with [`Shut`], as a dialed TCP connection is, so whatever speaks to one speaks
//! to the other.
//!
//! Once open, the child owns its session as a resource and seals and opens each record in its own turn: a symmetric
//! record costs microseconds and no call that waits, so a streamed response never waits on a job. A peer that ends its
//! stream with `close_notify` ends the reader's stream `Peer`; one whose TCP connection ends without it, `Reset`, so a
//! response cut short is never read as whole.
//!
//! The crate holds no cryptography: the host serves the connector (ADR-0034), and a host that serves none answers
//! every connect `Unavailable`.

mod alpn;
mod dialed;
mod failure;
#[cfg(feature = "scripted")]
pub mod scripted;
mod session;
mod settings;
#[cfg(test)]
mod tests;
mod tls;

pub use aethereal_tcp::{Finish, Frame, HungUp, Read, Reading, Shut, Write, Writing, Wrote};
pub use alpn::{ALPN_PROTOCOL_BYTES, AlpnProtocol, Unnamed};
pub use dialed::{Opened, Stepped, TlsDialed, TlsDialedConfig, TlsHandshakeStep, TlsOpen};
pub use failure::{TlsFailure, TlsUnreached};
pub use session::{PlaintextRead, TlsConnector, TlsSession, TlsStream};
pub use settings::TlsSettings;
pub use tls::{Carried, Connect, Connected, Dialing, HandshakeFailed, HandshakeReady, Tls, TlsConfig, TlsConnecting};

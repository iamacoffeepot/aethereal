//! The seam between the capability and the host's TLS implementation: a session's state, which its connection owns as
//! a resource, and the connector that makes one (ADR-0010, ADR-0034, ADR-0066).

use crate::TlsFailure;
use aethereal_actor::Resource;
use core::ops::{Deref, DerefMut};

/// What a read of a session's plaintext came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaintextRead {
    /// This many bytes were added to the buffer.
    Bytes(usize),
    /// The peer ended its side with `close_notify`, and nothing more will be read.
    Eof,
    /// Nothing is ready: the session needs more ciphertext.
    WouldBlock,
}

/// A client TLS session's state, which neither reads nor writes a socket (sans-IO): fed the ciphertext its connection
/// reads, it answers with the plaintext the peer sent and the ciphertext to write back. Its connection owns it as a
/// resource, so every call is made by one actor in one turn, or by one job it is given to (ADR-0010).
pub trait TlsStream: Send + 'static {
    /// Takes `bytes` of ciphertext the peer sent, and processes every whole record of them: a handshake message moves
    /// the handshake on, and application data becomes plaintext to read.
    ///
    /// # Errors
    ///
    /// Why the session failed; an alert to send the peer is left to drain.
    fn feed_ciphertext(&mut self, bytes: &[u8]) -> Result<(), TlsFailure>;

    /// Moves every byte of ciphertext the session has to send the peer onto the end of `out`.
    ///
    /// # Errors
    ///
    /// Why the session failed.
    fn drain_ciphertext(&mut self, out: &mut Vec<u8>) -> Result<(), TlsFailure>;

    /// Moves at most `limit` bytes of the plaintext the peer sent onto the end of `out`.
    ///
    /// # Errors
    ///
    /// Why the session failed.
    fn read_plaintext(&mut self, out: &mut Vec<u8>, limit: usize) -> Result<PlaintextRead, TlsFailure>;

    /// Seals as much of `bytes` as it takes into records, to drain, and answers how many it took.
    ///
    /// # Errors
    ///
    /// Why the session failed.
    fn write_plaintext(&mut self, bytes: &[u8]) -> Result<usize, TlsFailure>;

    /// Queues `close_notify`, to drain: the client sends nothing after it.
    fn send_close_notify(&mut self);

    /// Whether the handshake is still running.
    fn is_handshaking(&self) -> bool;

    /// The application protocol the server picked, once the handshake has finished: none when it picked none.
    fn alpn_protocol(&self) -> Option<&[u8]>;
}

/// A client TLS session, owned by its connection as a resource (ADR-0010): it is never data, and goes to a job and
/// back as a handshake runs.
pub struct TlsSession(Box<dyn TlsStream>);

impl Resource for TlsSession {}

impl TlsSession {
    /// The session `stream` holds.
    #[must_use]
    pub fn new(stream: impl TlsStream) -> Self {
        Self(Box::new(stream))
    }
}

impl Deref for TlsSession {
    type Target = dyn TlsStream;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

impl DerefMut for TlsSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut *self.0
    }
}

/// The host's TLS implementation, which makes a client session for each connection (ADR-0034): a native host serves
/// one over its own cryptography and its platform's trust store, and a host that serves none has no TLS. It is shared
/// by every job that opens a session, so it holds only what is the same for all, built once.
pub trait TlsConnector: Send + Sync + 'static {
    /// A new client session for `host`, offering the application protocols `alpn` in order, its first ciphertext,
    /// the client's hello, ready to drain.
    ///
    /// # Errors
    ///
    /// Why no session could be made: [`TlsFailure::InvalidName`] for a name no certificate can be checked against.
    fn connect(&self, host: &str, alpn: &[&str]) -> Result<TlsSession, TlsFailure>;
}

//! A client TLS session over `rustls`, fed the ciphertext its connection reads and drained of what it writes (sans-IO).

use aethereal_tls::{PlaintextRead, TlsFailure, TlsStream};
use rustls::{AlertDescription, ClientConnection, Error};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read as _, Write as _};

/// The most bytes of plaintext moved out of `rustls` in one read.
const PLAINTEXT_READ_BYTES: usize = 16 * 1024;

/// A client TLS session over `rustls`, owned by its connection as a resource (ADR-0010, ADR-0066).
///
/// `rustls` holds at most 16 KiB of plaintext a peer sent unread, and reads no more ciphertext past it, so a chunk of
/// ciphertext larger than that is fed whole by moving the plaintext it opens here, behind what `rustls` holds, to be
/// read first: the session holds at most a chunk's plaintext beyond `rustls`'s own, as its connection feeds it a chunk
/// only once it has read what came before.
pub struct RustlsStream {
    connection: ClientConnection,
    /// Plaintext moved out of `rustls` as a chunk was fed, read before anything `rustls` still holds.
    opened: VecDeque<u8>,
}

impl RustlsStream {
    /// The session `connection` holds, its client's hello ready to drain.
    #[must_use]
    pub const fn new(connection: ClientConnection) -> Self {
        Self { connection, opened: VecDeque::new() }
    }

    /// Moves what plaintext `rustls` holds into the session's own buffer, and answers how many bytes it moved.
    fn hold_plaintext(&mut self) -> Result<usize, TlsFailure> {
        let mut buffer = [0; PLAINTEXT_READ_BYTES];
        let mut moved = 0;
        loop {
            match self.connection.reader().read(&mut buffer) {
                Ok(0) => return Ok(moved),
                Ok(count) => {
                    self.opened.extend(&buffer[..count]);
                    moved += count;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(moved),
                Err(error) => return Err(read_failure(error.kind())),
            }
        }
    }
}

impl TlsStream for RustlsStream {
    fn feed_ciphertext(&mut self, bytes: &[u8]) -> Result<(), TlsFailure> {
        let mut left = bytes;
        while !left.is_empty() {
            match self.connection.read_tls(&mut left) {
                // The peer has sent `close_notify`: what follows it is not read.
                Ok(0) => return Ok(()),
                Ok(_) => {}
                // A slice never fails a read: `rustls` holds all the plaintext it will, which is moved out to make
                // room. Nothing to move means no room will come.
                Err(_) => {
                    if self.hold_plaintext()? == 0 {
                        return Err(TlsFailure::ProtocolError);
                    }
                    continue;
                }
            }
            self.connection.process_new_packets().map_err(|error| failure(&error))?;
        }

        Ok(())
    }

    fn drain_ciphertext(&mut self, out: &mut Vec<u8>) -> Result<(), TlsFailure> {
        while self.connection.wants_write() {
            self.connection.write_tls(out).map_err(|_| TlsFailure::ProtocolError)?;
        }

        Ok(())
    }

    fn read_plaintext(&mut self, out: &mut Vec<u8>, limit: usize) -> Result<PlaintextRead, TlsFailure> {
        // An empty read answers nothing of the session, which would read as its end.
        if limit == 0 {
            return Ok(PlaintextRead::Bytes(0));
        }
        if !self.opened.is_empty() {
            let count = limit.min(self.opened.len());
            out.extend(self.opened.drain(..count));
            return Ok(PlaintextRead::Bytes(count));
        }
        let start = out.len();
        let read = self.connection.reader().take(u64::try_from(limit).unwrap_or(u64::MAX)).read_to_end(out);
        let count = out.len() - start;

        // Bytes read are answered first, whatever stopped the read: the next read meets it again.
        match read {
            _ if count > 0 => Ok(PlaintextRead::Bytes(count)),
            Ok(_) => Ok(PlaintextRead::Eof),
            Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(PlaintextRead::WouldBlock),
            Err(error) => Err(read_failure(error.kind())),
        }
    }

    fn write_plaintext(&mut self, bytes: &[u8]) -> Result<usize, TlsFailure> {
        self.connection.writer().write(bytes).map_err(|_| TlsFailure::ProtocolError)
    }

    fn send_close_notify(&mut self) {
        self.connection.send_close_notify();
    }

    fn is_handshaking(&self) -> bool {
        self.connection.is_handshaking()
    }

    fn alpn_protocol(&self) -> Option<&[u8]> {
        self.connection.alpn_protocol()
    }
}

/// Why a session failed, as `rustls` says: a certificate refused, by this client or by the peer's alert, is told apart
/// from every other broken rule.
const fn failure(error: &Error) -> TlsFailure {
    match error {
        Error::InvalidCertificate(_)
        | Error::InvalidCertRevocationList(_)
        | Error::AlertReceived(
            AlertDescription::BadCertificate
            | AlertDescription::UnsupportedCertificate
            | AlertDescription::CertificateRevoked
            | AlertDescription::CertificateExpired
            | AlertDescription::CertificateUnknown
            | AlertDescription::UnknownCA,
        ) => TlsFailure::CertificateRejected,
        _ => TlsFailure::ProtocolError,
    }
}

/// Why a read of a session's plaintext failed: its connection ended without `close_notify`, or something else broke.
fn read_failure(kind: ErrorKind) -> TlsFailure {
    match kind {
        ErrorKind::UnexpectedEof => TlsFailure::UnexpectedEof,
        _ => TlsFailure::ProtocolError,
    }
}

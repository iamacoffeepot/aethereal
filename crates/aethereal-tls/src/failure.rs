//! Why a TLS connection was not made, or failed (ADR-0066).

use aethereal_data::Plain;

/// Why a TLS session failed: in its handshake, or once open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.failure")]
pub enum TlsFailure {
    /// The host's name is not one a certificate can be checked against.
    InvalidName,
    /// The server's certificate was refused: untrusted, expired, revoked, or for another name.
    CertificateRejected,
    /// The peer broke TLS's rules, sent an alert, or agreed on nothing the client offered.
    ProtocolError,
    /// The connection ended before the handshake did, or without `close_notify` once open.
    UnexpectedEof,
    /// The handshake did not finish within `handshake_within_millis`.
    TimedOut,
    /// The peer sent more handshake bytes than `most_handshake_bytes`.
    TooLarge,
    /// The host serves no TLS connector.
    Unavailable,
}

/// Why a connect reached no open TLS connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.unreached")]
pub enum TlsUnreached {
    /// The name found no address.
    Unresolved,
    /// Every address refused, or none answered in time.
    Refused,
    /// `Tcp` holds its most connections.
    TcpFull,
    /// The program has no `Tcp`, or its host serves no dialer.
    TcpUnavailable,
    /// The connection was made, and its handshake failed.
    Handshake(TlsFailure),
}

//! The TLS capability's settings (ADR-0028, ADR-0066).

use crate::TlsConfig;
use aethereal_data::Plain;

/// The TLS capability's section, `tls`: its limits on connections, their handshakes, and what each holds (ADR-0066).
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "aether.tls.settings")]
#[settings]
pub struct TlsSettings {
    /// The most TLS connections the root holds: those dialing, handshaking, and open.
    #[flag]
    pub most_connections: u32,
    /// The most bytes of each chunk of ciphertext a connection reads from `Tcp`.
    #[flag]
    pub chunk_bytes: u32,
    /// The chunks of ciphertext a connection is granted ahead by `Tcp`.
    #[flag]
    pub window: u32,
    /// The most bytes of writes a connection holds unsent, past which a write is answered `Full`. One that holds
    /// nothing takes a write of any size.
    #[flag]
    pub most_unsent_bytes: u32,
    /// The most bytes of ciphertext a peer may send before the handshake finishes, past which it fails `TooLarge`.
    #[flag]
    pub most_handshake_bytes: u32,
    /// The milliseconds a handshake is given, from its connection's first turn, past which it fails `TimedOut`.
    #[flag]
    pub handshake_within_millis: u32,
}

impl Default for TlsSettings {
    fn default() -> Self {
        Self {
            most_connections: 128,
            chunk_bytes: 16 * 1024,
            window: 8,
            most_unsent_bytes: 256 * 1024,
            most_handshake_bytes: 64 * 1024,
            handshake_within_millis: 10_000,
        }
    }
}

impl TlsSettings {
    /// What the root is made from: these settings, its connections carried over the program's `Tcp`.
    #[must_use]
    pub const fn config(&self) -> TlsConfig {
        TlsConfig::new(*self)
    }
}

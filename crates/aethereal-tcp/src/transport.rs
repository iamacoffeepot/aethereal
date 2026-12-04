//! A connection as what reads and writes it: the protocols a dialed connection, an accepted one, and any connection
//! that reads and writes as they do are spoken to through, so a holder speaks to each alike (ADR-0033).

use crate::{Accepted, Dialed, Reading, Writing};
use aethereal_actor::{ActorRef, ProtocolRef, Streamed};
use aethereal_data::Bound;

/// A connection read through a [`Reading`] stream and written through [`Writing`]: a [`Dialed`] or an [`Accepted`]
/// one, or one of another crate's that reads and writes as they do, as a TLS connection does over one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.tcp.transport")]
pub struct Transport {
    pub reading: ProtocolRef<Streamed<Reading>>,
    pub writing: ProtocolRef<Writing>,
}

impl Transport {
    /// The connection read through `reading` and written through `writing`, which refer to one actor.
    #[must_use]
    pub const fn new(reading: ProtocolRef<Streamed<Reading>>, writing: ProtocolRef<Writing>) -> Self {
        Self { reading, writing }
    }

    /// A connection dialed out.
    #[must_use]
    pub fn of_dialed(connection: ActorRef<Dialed>) -> Self {
        Self::new(connection.protocol(), connection.protocol())
    }

    /// A connection a listener accepted.
    #[must_use]
    pub fn of_accepted(connection: ActorRef<Accepted>) -> Self {
        Self::new(connection.protocol(), connection.protocol())
    }
}

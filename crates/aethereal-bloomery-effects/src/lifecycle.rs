//! The host's own life, as the journal records it (ADR-0064): plain data a program's or a reactor's module built for
//! WebAssembly reads, with nothing of the host, so a reactor subscribes to `Event<Booted>` to act each time its host
//! starts.

use aethereal_data::{Migrate, Plain};

/// Emitted once by a host chassis after its initial capabilities and runtime roots are ready (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.lifecycle.booted")]
pub struct Booted {
    /// The host's wall time as it booted, in milliseconds since the Unix epoch.
    pub started_millis: u64,
}

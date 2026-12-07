//! Whether the hub trusts an engine (ADR-0057): decided by the hub as the engine links, from who asked for its token or
//! its spawn, and never said by the engine.

use aethereal_data::Plain;
use aethereal_tools::{Caller, ToolScope};

/// Whether the hub trusts an engine linked. An engine the owner started is trusted; one a session spawned or minted a
/// token for is not, as it runs code the session has just written, its link included (ADR-0057).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.trust")]
pub enum Trust {
    /// The owner started it: it is sent and may send chat.
    Trusted,
    /// The session numbered `session` started it: it keeps the link as it is, its tools and the hub's calls of them.
    Untrusted { session: u32 },
    /// A caller of `scope` started it, by asking `Engines` itself, as the hub's tools refuse a
    /// scoped caller: it is untrusted as a session's is, and reached by that scope alone.
    Scoped { scope: ToolScope },
}

impl Trust {
    /// Whether it is trusted.
    #[must_use]
    pub const fn is_trusted(self) -> bool {
        matches!(self, Self::Trusted)
    }

    /// Whether `caller` reaches an engine of this trust through the hub's tools: the owner reaches every engine, a
    /// session only the engines it started, never the owner's or another session's (ADR-0057), and a scoped caller
    /// only those its scope started.
    #[must_use]
    pub fn reachable_by(self, caller: Caller) -> bool {
        match (self, caller) {
            (_, Caller::Owner) => true,
            (Self::Untrusted { session: started }, Caller::Session { session }) => started == session,
            (Self::Scoped { scope: started }, Caller::Scoped { scope }) => started == scope,
            (Self::Trusted | Self::Scoped { .. }, Caller::Session { .. })
            | (Self::Trusted | Self::Untrusted { .. }, Caller::Scoped { .. }) => false,
        }
    }
}

/// An engine is trusted when the owner asked for it, and not when a session did.
impl From<Caller> for Trust {
    fn from(by: Caller) -> Self {
        match by {
            Caller::Owner => Self::Trusted,
            Caller::Session { session } => Self::Untrusted { session },
            Caller::Scoped { scope } => Self::Scoped { scope },
        }
    }
}

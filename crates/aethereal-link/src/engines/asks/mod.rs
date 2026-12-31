//! What the hub's tools ask of its engines, and what an engine tells its root (ADR-0038, ADR-0040).

#[cfg(test)]
mod tests;

use crate::Trust;
use aethereal_actor::Bytes;
use aethereal_data::Digest;
use aethereal_data::{Bound, Plain, Str};
use aethereal_process::ExitStatus;
use aethereal_store::Binary;
use aethereal_tools::{Caller, Done, ToolSheet, ToolSpec};

/// Asks `Engines`, at `path::<Engines>(())`, for every engine linked that has said `Hello`, answered with an
/// [`EngineList`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.link.list_engines")]
#[tool(
    output = EngineList,
    doc = "Lists the engines linked to this hub and those that last ended. Each linked engine is listed with \
           its id, name, count of tools, link revision, optional build, and origin, the binary and hash it was \
           spawned from or `External` for \
           one started by hand. Also lists the last engines the hub spawned that have ended (at most 8, \
           unless the hub is set otherwise), each with its binary, exit status, and its stderr: its first 1 KiB \
           and its last 512 bytes, cut at lines, with a line saying how many lines and bytes were left out \
           between them, and every line past 200 characters cut with `…`. A session is shown only the engines \
           it started or was granted access to.",
)]
pub struct ListEngines;

/// Every engine linked that has said `Hello`, in the order of their ids, and the last engines the hub spawned that
/// have ended, the latest last (ADR-0040).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.engine_list")]
pub struct EngineList {
    pub engines: Vec<EngineListing>,
    pub exited: Vec<ExitedEngine>,
}

impl EngineList {
    /// The list as `caller` is shown it: only the engines it reaches, linked and ended. The owner is shown every one
    /// with its granted sessions, and a session only those it started or was granted access to, with `granted` cleared
    /// so it never learns of other sessions granted the same engine (ADR-0057).
    #[must_use]
    pub fn reachable_by(self, caller: Caller) -> Self {
        let Self { engines, exited } = self;
        let engines = match caller {
            Caller::Owner => engines,
            Caller::Session { session } => engines
                .into_iter()
                .filter(|listing| {
                    listing.trust.reachable_by(caller)
                        || (listing.trust.is_trusted() && listing.granted.contains(&session))
                })
                .map(|listing| EngineListing { granted: Vec::new(), ..listing })
                .collect(),
            Caller::Scoped { .. } => engines
                .into_iter()
                .filter(|listing| listing.trust.reachable_by(caller))
                .map(|listing| EngineListing { granted: Vec::new(), ..listing })
                .collect(),
        };
        let exited = exited.into_iter().filter(|exited| exited.trust.reachable_by(caller)).collect();

        Self { engines, exited }
    }
}

/// One engine linked: its id, which is its `Engine`'s key, the name it gave, which two engines may share, how many
/// tools it holds, the link revision it spoke, the build identifier it reported if any, where it came from, whether
/// the hub trusts it, and which sessions the owner has granted access to it (ADR-0057).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.engine_listing")]
pub struct EngineListing {
    pub engine: u32,
    pub name: Str,
    pub tools: u32,
    pub link_revision: u32,
    pub build: Option<Str>,
    pub origin: Origin,
    pub trust: Trust,
    pub granted: Vec<u32>,
}

/// Where an engine linked came from (ADR-0040).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.origin")]
pub enum Origin {
    /// The hub spawned it from its store: the binary as the spawn named it, and the hash of the build it runs.
    Spawned { binary: Binary, hash: Digest },
    /// It was started outside the hub, with a token from `MintFor`.
    External,
}

/// An engine the hub spawned that has ended: the binary as its spawn named it, how its program exited, the head and
/// tail of its stderr, each bounded (ADR-0040), and the trust its engine had or would have had, from who asked for the
/// spawn (ADR-0057).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.exited_engine")]
pub struct ExitedEngine {
    pub binary: Binary,
    pub status: ExitStatus,
    pub stderr: Str,
    pub trust: Trust,
}

/// Asks `Engines`, at `path::<Engines>(())`, what access `caller` has to the engine linked as `engine`, answered with
/// [`EngineAccess`] at once. The hub's tools ask it before they reach an engine for a session (ADR-0057).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.access_of")]
pub struct AccessOf {
    pub engine: u32,
    pub caller: Caller,
}

/// What `Engines` answers an [`AccessOf`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.engine_access")]
pub enum EngineAccess {
    /// Full access: the owner, or the session that started this untrusted engine.
    Full,
    /// Granted access to a trusted engine: `describe_engine`, `call_tool`, and `place_modules`, not `terminate_engine`.
    Granted,
    /// No access: the engine is not linked, or the caller neither started it nor was granted access to it.
    Denied,
}

/// Grants `session` access to the trusted engine linked as `engine`, answered with [`EngineGranted`] at once
/// (ADR-0057).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.link.grant_engine")]
#[tool(
    output = Done,
    doc = "Grants a session access to a trusted engine's tools (`describe_engine`, `call_tool`, and \
           `place_modules`, not `terminate_engine`) until revoked or the engine ends. Owner-only; refused if \
           the engine is not linked or is untrusted.",
)]
pub struct GrantEngine {
    /// The engine to grant access to, by its id.
    #[flag(position)]
    pub engine: u32,
    /// The session to grant access to, by its number.
    #[flag(position)]
    pub session: u32,
}

/// Revokes `session`'s grant to the trusted engine linked as `engine`, answered with [`EngineGranted`] at once
/// (ADR-0057).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.link.revoke_engine")]
#[tool(
    output = Done,
    doc = "Revokes a session's granted access to a trusted engine. Owner-only; refused if the engine is not \
           linked or is untrusted.",
)]
pub struct RevokeEngine {
    /// The engine to revoke access to, by its id.
    #[flag(position)]
    pub engine: u32,
    /// The session whose grant to revoke, by its number.
    #[flag(position)]
    pub session: u32,
}

/// What `Engines` answers a [`GrantEngine`] or [`RevokeEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.engine_granted")]
pub enum EngineGranted {
    /// The grant was recorded or removed.
    Done,
    /// No engine of that id is linked.
    NotLinked,
    /// The engine is untrusted: only a trusted engine may be granted to a session.
    Untrusted,
}

/// Asks an engine, at `path::<Engine>(engine)`, for its tools, answered with [`Described`]. An engine that has gone is
/// answered `No` by the host, as any place that holds no actor is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.describe_engine")]
pub struct DescribeEngine;

/// An engine's tools, as it last sent them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.described")]
pub enum Described {
    /// Its set, and the set's revision, which a call of one of them names.
    Tools { revision: u64, tools: Vec<ToolSheet> },
    /// It has not sent its tools yet.
    NotYet,
}

/// Asks an engine, at `path::<Engine>(engine)`, to call its tool `tool` with `input`, bytes of the tool's input schema
/// in the set of `revision`, on behalf of `caller`, answered with the [`Called`](aethereal_tools::Called) the engine
/// sends back. The engine refuses a call of a set it has changed since.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.link.call_engine")]
pub struct CallEngine {
    pub revision: u64,
    pub tool: Str,
    /// In a blob (ADR-0042), read into the frame the call is written to.
    pub input: Bytes,
    pub caller: Caller,
}

/// What an engine tells its root it shows the agent, each time it changes: the name it gave, and how many tools it
/// holds. The root takes it only from its own engines.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.shown")]
pub struct Shown {
    pub name: Str,
    pub tools: u32,
    pub link_revision: u32,
    pub build: Option<Str>,
}

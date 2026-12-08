//! The peer driver's root, [`AcpSessions`]: it follows the journal for the sessions an external agent drives, runs
//! each through a worker of its own, minting each its scope of tools, and is the first layer of the stack its tools
//! are served on, which lets each request in as the scope of the session whose bearer it bears (ADR-0070).

#[cfg(test)]
mod tests;

use crate::lane::Lane;
use crate::mail::Registered;
use crate::stream::AcpStreamEvents;
use crate::tracker::Tracker;
use crate::{AcpSession, AcpSessionsSettings, Token};
use aethereal_actor::{ActorRef, Held, ProtocolRef};
use aethereal_bloomery_journal::Seq;
use aethereal_bloomery_llm::SessionId;
use aethereal_data::{Bound, Plain, Str};
use aethereal_tools::ToolScope;
use std::collections::BTreeMap;

/// What the root keeps for its ask of the log's head as it begins: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.booting")]
pub struct Booting;

/// What the root keeps for a page of the log it asked for: nothing, as it asks one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.paging")]
pub struct Paging;

/// What an actor of the peer driver keeps for an append: nothing, as its lane has one out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.appending")]
pub struct Appending;

/// How far the root has followed the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Following {
    /// It has asked the log's head, which every entry up to is history.
    Booting,
    /// It reads the history up to `startup`: what it folds there is not acted on, but faulted once read if it was
    /// left running.
    CatchingUp { startup: Seq },
    /// Every entry it folds is acted on.
    Live,
}

/// Whether a page of the log is out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Page {
    Idle,
    Asked,
}

/// Where the sessions' tools are served.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Port {
    /// Their stack has not yet said.
    Waiting,
    /// On the loopback, on this port.
    Bound(u16),
    /// Nowhere, as `detail` says.
    Unavailable(Str),
}

/// A session's bearer, once its worker has registered one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Bearer {
    None,
    Held(Token),
}

/// A session's worker, beneath the root: the scope its tools are offered in, which a request bearing its bearer is let
/// in as.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub struct Worker {
    pub(crate) session: SessionId,
    pub(crate) actor: ActorRef<AcpSession>,
    pub(crate) scope: ToolScope,
    pub(crate) bearer: Bearer,
}

/// A registration held until the stack listens.
#[derive(Bound)]
pub struct Waiting {
    pub(crate) key: u64,
    pub(crate) held: Held<Registered>,
}

/// A subscriber of one session's stream.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub struct Subscriber {
    pub(crate) session: SessionId,
    pub(crate) listener: ProtocolRef<AcpStreamEvents>,
}

/// The peer driver of Bloomery sessions an external agent drives over the Agent Client Protocol (ADR-0069, ADR-0070).
///
/// It follows the journal from its first entry, folding every session whose `SessionOpened` names an `Acp` driver:
/// the history up to the head it found as it began only rebuilds each session's state, so a prompt that ended is never
/// run again, and a prompt the history leaves running, which the engine stopped as it ran, is faulted. Every later
/// entry is acted on: a prompt its session takes is run by the session's worker, an [`AcpSession`] beneath the root,
/// which it spawns for the session as its first prompt comes and keeps across its turns, handing it a scope of tools
/// it mints for it, [`ToolScope::of`]; the end of a run a session's tool call requested is handed to that worker; and
/// a cancelled session's worker is stopped, which closes its agent's connection and revokes its bearer, and `Mcp`
/// drops the tools of its scope as it ends. A session a provider program drives is `SessionReactor`'s, and taken no
/// notice of.
///
/// It is also the first layer of the stack the tools are served on, [`AcpStack`](crate::AcpStack): it lets in a
/// request bearing one of its sessions' bearers from no page or this machine's, as
/// [`Caller::Scoped`](aethereal_tools::Caller::Scoped) in that session's scope, so `Mcp` shows and calls that
/// session's tools alone. And it tells each subscriber of a session's stream what the session's agent says as it runs,
/// outside the journal.
#[derive(Bound)]
#[kind(name = "bloomery.acp.sessions")]
pub struct AcpSessions {
    pub(crate) settings: AcpSessionsSettings,
    pub(crate) tracker: Tracker,
    pub(crate) following: Following,
    pub(crate) cursor: Seq,
    pub(crate) head: Seq,
    pub(crate) page: Page,
    pub(crate) lane: Lane,
    pub(crate) port: Port,
    pub(crate) workers: BTreeMap<u64, Worker>,
    pub(crate) waiting: Vec<Waiting>,
    pub(crate) subscribers: Vec<Subscriber>,
    pub(crate) next: u64,
}

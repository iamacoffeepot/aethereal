//! What the peer driver's actors tell and ask each other (ADR-0070).

use crate::Token;
use aethereal_bloomery_journal::{ErasedRef, Seq};
use aethereal_bloomery_llm::{SessionId, UserPrompted};
use aethereal_data::{Plain, Str};

/// How a run a tool call requested ended, as its terminal entry, at `at`, says.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.run_outcome")]
pub enum RunOutcome {
    /// It made `result`, run or reused.
    Result { at: Seq, result: ErasedRef },
    /// It failed, as `detail` says.
    Fault { at: Seq, detail: Str },
}

/// Run the prompt the entry `trigger` holds: told to a session's worker as its session takes the prompt.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.run_prompt")]
pub struct RunPrompt {
    pub trigger: Seq,
    pub prompted: UserPrompted,
}

/// The run a call requested at `request` ended: told to the session's worker.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.run_ended")]
pub struct RunEnded {
    pub request: Seq,
    pub outcome: RunOutcome,
}

/// The session was cancelled: its worker cancels its agent's turn, closes its connection, and ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.stop_session")]
pub struct StopSession;

/// Take `token` as the bearer of the asking worker's session: asked of the root, and answered once the stack its tools
/// are served on listens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.register")]
pub struct Register {
    /// The worker's key beneath the root.
    pub key: u64,
    pub token: Token,
}

/// What a [`Register`] came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.registered")]
pub enum Registered {
    /// The stack takes the bearer at `url`.
    Ready { url: Str },
    /// The stack serves nothing, as `detail` says.
    Unavailable { detail: Str },
}

/// Where the sessions' stack listens: told to the root once `Tcp` has answered its listen.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.mcp_listening")]
pub enum McpListening {
    /// It listens on the loopback, on `port`.
    Bound { port: u16 },
    /// It serves nothing, as `detail` says.
    Refused { detail: Str },
}

/// Why the peer driver stopped: a session it was told to run a prompt of is not one it tracks.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.untracked")]
pub struct Untracked {
    /// The session.
    pub session: SessionId,
}

/// Why the peer driver stopped: the engine refused a session's worker.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.unspawned")]
pub struct Unspawned {
    /// Why it was refused.
    pub detail: Str,
}

/// Why the peer driver stopped: the worker `key`'s scope of tools has no name that fits one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.unscoped")]
pub struct Unscoped {
    /// The worker's key beneath the root.
    pub key: u64,
}

/// Why a worker stopped as it began: its session is not driven by an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.undriven")]
pub struct Undriven {
    /// The session.
    pub session: SessionId,
}

/// Eagerly initializes the worker's ACP subprocess and session ahead of the first prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.prewarm")]
pub struct Prewarm;

/// Explicitly sets a session's ACP `thought_level` (`"low"`, `"medium"`, or `"high"`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.set_thought_level")]
pub struct SetThoughtLevel {
    pub session: SessionId,
    pub level: Str,
}

/// Applies an explicit `thought_level` to one session worker.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.set_session_thought_level")]
pub struct SetSessionThoughtLevel {
    pub level: Str,
}

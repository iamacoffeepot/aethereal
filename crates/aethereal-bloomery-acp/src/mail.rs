//! What the peer driver's actors tell and ask each other, and what a UI subscribes to (ADR-0070).

use crate::{Refusal, Token};
use aethereal_acp::protocol::{AuthMethod, SessionUpdate};
use aethereal_actor::{ProtocolRef, protocol};
use aethereal_bloomery_journal::{ErasedRef, Seq};
use aethereal_bloomery_llm::{SessionId, UserPrompted};
use aethereal_data::{Bound, Plain, Str};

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

/// Tell `listener` what the session `session`'s agent says as it runs, outside the journal: asked of the root, which
/// watches the listener and forgets it once it ends. The session need not be opened yet: a subscriber that chooses its
/// session's id itself subscribes before it asks for the session, and hears its agent from its first word.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.subscribe_stream")]
pub struct SubscribeStream {
    pub session: SessionId,
    pub listener: ProtocolRef<AcpStreamEvents>,
}

/// One thing a session's agent said as it ran, told to its subscribers and never journaled (ADR-0069 §6).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.stream_event")]
pub struct AcpStreamEvent {
    pub session: SessionId,
    pub event: StreamEvent,
}

/// What a session's agent said.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.stream")]
pub enum StreamEvent {
    /// An update of its turn: a chunk of its message or its thought, a tool call, its plan.
    Update(SessionUpdate),
    /// A line of its stderr.
    StderrLine(Str),
    /// It refused a session until it is logged in, through one of `methods`: a UI offers a sign-in.
    AuthRequired { methods: Vec<AuthMethod>, detail: Str },
    /// It asked permission to run the call `tool_call_id` of `tool` and was refused, as `refusal` says: the call does
    /// not run, and a UI says why. `tool` is the call's programmatic name, or its title when the agent gave none.
    PermissionDenied { tool_call_id: Option<Str>, tool: Str, refusal: Refusal },
}

/// What a subscriber of a session's stream takes: each [`AcpStreamEvent`].
#[protocol(AcpStreamEvent)]
pub struct AcpStreamEvents;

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

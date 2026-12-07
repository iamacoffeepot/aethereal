//! What the agent tells the client of a session as its turn runs, `session/update` (ADR-0070).

use aethereal_data::{Json, Plain, Str};

/// One update of a session, as the agent tells it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.session_update")]
pub enum SessionUpdate {
    /// Text the agent says, a chunk of its message.
    AgentMessageChunk { session_id: Str, text: Str },
    /// Text the agent thinks, a chunk of its reasoning.
    AgentThoughtChunk { session_id: Str, text: Str },
    /// A tool call the agent begins.
    ToolCall {
        session_id: Str,
        tool_call_id: Str,
        /// The programmatic identifier of the tool being invoked, when reported.
        name: Option<Str>,
        title: Str,
        kind: Option<Str>,
        status: Option<Str>,
        raw_input: Option<Json>,
    },
    /// A tool call that has moved on: whatever of it changed.
    ToolCallUpdate {
        session_id: Str,
        tool_call_id: Str,
        /// The programmatic identifier of the tool being invoked, when reported.
        name: Option<Str>,
        title: Option<Str>,
        status: Option<Str>,
        raw_output: Option<Json>,
    },
    /// The agent's plan, whole.
    Plan { session_id: Str, entries: Vec<PlanEntry> },
    /// The session moved to the mode `mode_id`.
    CurrentModeUpdate { session_id: Str, mode_id: Str },
    /// An update of another kind, or of content not text: the `update` object as the agent sent it.
    Other { session_id: Str, raw: Json },
}

impl SessionUpdate {
    /// The session it is of.
    #[must_use]
    pub const fn session_id(&self) -> &Str {
        match self {
            Self::AgentMessageChunk { session_id, .. }
            | Self::AgentThoughtChunk { session_id, .. }
            | Self::ToolCall { session_id, .. }
            | Self::ToolCallUpdate { session_id, .. }
            | Self::Plan { session_id, .. }
            | Self::CurrentModeUpdate { session_id, .. }
            | Self::Other { session_id, .. } => session_id,
        }
    }
}

/// One entry of an agent's plan: what it is, and its priority and status as the agent names them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.plan_entry")]
pub struct PlanEntry {
    pub content: Str,
    pub priority: Str,
    pub status: Str,
}

//! The events a session's reactor records as it runs provider turns and tool calls, each in the batch of the requests
//! it binds, so the session's view and any observer follow the session without reading erased tool artifacts or
//! bundles (ADR-0069, §6).

use crate::contract::content::{ContentBlock, MediaRef, Message};
use crate::contract::turn::{LlmTurnInput, LlmTurnResult};
use crate::contract::usage::{StopReason, TokenUsage};
use crate::{SessionId, SlotName, ToolName};
use aethereal_bloomery_journal::{ErasedRef, Ref};
use aethereal_data::{Json, Migrate, Plain, Str};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Why a session paused, waiting for a retry or a compaction.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.pause_reason")]
pub enum PauseReason {
    /// The provider refused for now.
    RateLimited {
        /// How long the provider asked to be left, when it said.
        retry_after_millis: Option<u64>,
        /// What the provider said.
        detail: Str,
    },
    /// The prompt outgrew the model's context window.
    ContextLengthExceeded {
        /// What the provider said.
        detail: Str,
    },
}

/// Why a prompt's turns ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.turn_stop_reason")]
pub enum TurnStopReason {
    /// The model finished its answer.
    EndTurn,
    /// The model reached the most tokens a turn allows.
    MaxTokens,
    /// The model refused.
    Refusal,
    /// The prompt took the most turns the session allows.
    MaxTurns,
}

/// One tool call a wave requested: which of the model's calls a request of the wave's batch runs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_call_dispatch")]
pub struct ToolCallDispatch {
    /// The model's identifier for the call.
    pub tool_use_id: Str,
    /// The tool called.
    pub tool_name: ToolName,
}

/// A provider turn was requested, in the same batch as its request, binding it to the session and turn.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.turn_dispatched")]
pub struct LlmTurnDispatched {
    /// The session.
    pub session: SessionId,
    /// The turn, counted from zero across the session.
    pub turn_index: u32,
    /// What the provider was asked.
    pub input: Ref<LlmTurnInput>,
}

/// A provider turn completed: the model's message, and the tokens it spent.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.turn_received")]
pub struct LlmTurnReceived {
    /// The session.
    pub session: SessionId,
    /// The turn.
    pub turn_index: u32,
    /// What the provider made.
    pub result: Ref<LlmTurnResult>,
    /// The model's message.
    pub assistant_message: Message,
    /// Why the model stopped.
    pub stop_reason: StopReason,
    /// The tokens the turn spent, when the provider reports them.
    pub usage: Option<TokenUsage>,
}

/// The session paused on a provider's passing refusal, for an outer reactor to retry or compact it.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.session_paused")]
pub struct SessionPaused {
    /// The session.
    pub session: SessionId,
    /// Why.
    pub reason: PauseReason,
}

/// A wave of tool calls was requested, in the same batch as its requests, which run its calls in order; the calls
/// refused before running are answered at once.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.tool_wave_dispatched")]
pub struct ToolWaveDispatched {
    /// The session.
    pub session: SessionId,
    /// The turn whose calls these are.
    pub turn_index: u32,
    /// The wave, counted from zero within the turn.
    pub wave_index: u32,
    /// The calls requested, in the order of the batch's requests.
    pub calls: Vec<ToolCallDispatch>,
    /// The error results of the calls refused before running: an unknown tool, bad arguments, or an empty slot.
    pub immediate_errors: Vec<ContentBlock>,
}

/// Maximum UTF-8 JSON bytes recorded inline on [`ToolCallSettled::input`] before truncating.
pub const MAX_TOOL_INPUT_BYTES: usize = 4096;

/// Self-declarative record of the arguments passed to a settled tool call so live and replayed transcripts render
/// identically.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_call_input")]
pub enum ToolCallInput {
    /// Full JSON arguments recorded inline (within [`MAX_TOOL_INPUT_BYTES`]).
    Recorded(Json),
    /// Arguments exceeded [`MAX_TOOL_INPUT_BYTES`]; stores a UTF-8 preview and the full original byte count.
    Truncated { preview: Str, total_bytes: u64 },
    /// No input recorded on settlement (for example when `ToolWaveDispatched` already holds the invocation).
    #[default]
    Omitted,
}

impl ToolCallInput {
    /// Builds a bounded [`ToolCallInput`] from JSON tool arguments.
    #[must_use]
    pub fn from_json(arguments: &Json) -> Self {
        let raw = arguments.as_str();
        if raw.len() <= MAX_TOOL_INPUT_BYTES {
            return Self::Recorded(arguments.clone());
        }
        let mut cut = MAX_TOOL_INPUT_BYTES;
        while cut > 0 && !raw.is_char_boundary(cut) {
            cut -= 1;
        }
        let total_bytes = u64::try_from(raw.len()).unwrap_or(u64::MAX);
        Self::Truncated { preview: Str::copy_str(&raw[..cut]), total_bytes }
    }
}

/// A tool call settled: what the model called with, what it is shown of the result, and the slots it fills.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.tool_call_settled")]
pub struct ToolCallSettled {
    /// The session.
    pub session: SessionId,
    /// The model's identifier for the call.
    pub tool_use_id: Str,
    /// The tool called.
    pub tool_name: ToolName,
    /// Bounded tool arguments for self-declarative replay rendering.
    #[migrate(default)]
    pub input: ToolCallInput,
    /// What the model is shown.
    pub content: Str,
    /// Media the tool made.
    pub attachments: Vec<MediaRef>,
    /// Whether the call failed.
    pub is_error: bool,
    /// The slots the result fills, and with what.
    pub slot_updates: BTreeMap<SlotName, ErasedRef>,
}

/// A prompt's turns ended: the model's last text, and every slot as it then stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.turn_completed")]
pub struct TurnCompleted {
    /// The session.
    pub session: SessionId,
    /// Why the turns ended.
    pub stop_reason: TurnStopReason,
    /// The text of the model's last message.
    pub assistant_text: Str,
    /// The filled slots.
    pub slots: BTreeMap<SlotName, ErasedRef>,
}

/// The session ended on an error it cannot recover from: the provider's fault or lasting refusal, or a tool offer its
/// program does not fit.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.session_faulted")]
pub struct SessionFaulted {
    /// The session.
    pub session: SessionId,
    /// What went wrong.
    pub detail: Str,
}

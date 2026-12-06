//! The events a caller submits to open, prompt, cancel, resume, and compact a session (ADR-0069, §6).

use crate::contract::content::{MediaRef, Message};
use crate::contract::settings::{CachePolicy, ProviderEndpoint, SamplingConfig, ThinkingConfig, ToolChoice};
use crate::{SessionId, SlotDecl, SlotName, ToolOffer};
use aethereal_data::{Json, Plain, Str};
use aethereal_mobius_effects::https::HttpsAuth;
use aethereal_mobius_journal::Seq;
use aethereal_mobius_program::ProgramRef;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// A session is opened: its provider, its model and system prompt, its tools and slots, and its limits. What it
/// declares holds for the session's life, so the prompt's prefix stays the same from turn to turn.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.session_opened")]
pub struct SessionOpened {
    /// The session.
    pub session: SessionId,
    /// The provider program, taking an `LlmTurnInput` and making an `LlmTurnResult`.
    pub provider: ProgramRef,
    /// The model.
    pub model: Str,
    /// The system prompt.
    pub system: Str,
    /// The tools offered.
    pub tools: Vec<ToolOffer>,
    /// The slots, each with what it starts holding.
    pub slots: BTreeMap<SlotName, SlotDecl>,
    /// The most tokens the model may write in one turn.
    pub max_tokens: u32,
    /// The most turns one prompt may take before the session stops it.
    pub max_turns_per_prompt: u32,
    /// The most bytes of a tool's result the model is shown.
    pub max_tool_result_bytes: u32,
    /// How the model reasons.
    pub thinking: ThinkingConfig,
    /// How long the provider is asked to keep the prompt's prefix cached.
    pub cache_policy: CachePolicy,
    /// Sampling parameters.
    pub sampling: SamplingConfig,
    /// Whether and which tools the model must call.
    pub tool_choice: ToolChoice,
    /// A JSON Schema constraining the model's final structured answer.
    pub output_schema: Option<Json>,
    /// An endpoint overriding the provider's own.
    pub endpoint: Option<ProviderEndpoint>,
    /// The secret the provider's requests are sent with, by name.
    pub auth: Option<HttpsAuth>,
    /// Options of the provider's own.
    pub provider_options: Option<Json>,
}

/// The user speaks: a conversation begins or goes on, and the count of the prompt's turns starts again.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.user_prompted")]
pub struct UserPrompted {
    /// The session.
    pub session: SessionId,
    /// What the user said.
    pub content: Str,
    /// Media the user attached.
    pub attachments: Vec<MediaRef>,
}

/// The session is stopped: nothing more of it is scheduled.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.session_cancelled")]
pub struct SessionCancelled {
    /// The session.
    pub session: SessionId,
    /// Why.
    pub reason: Str,
}

/// A paused session is resumed, after a rate limit's wait or a compaction.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.session_retry_requested")]
pub struct SessionRetryRequested {
    /// The session.
    pub session: SessionId,
}

/// The session's transcript through an entry is replaced, in the prompts of later turns, by a summary; the full
/// transcript stays in the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.session_compacted")]
pub struct SessionCompacted {
    /// The session.
    pub session: SessionId,
    /// The messages that stand for the transcript replaced.
    pub summary_messages: Vec<Message>,
    /// The last entry of the transcript replaced.
    pub through_seq: Seq,
}

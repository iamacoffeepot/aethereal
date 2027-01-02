//! The events a caller submits to open, prompt, cancel, resume, and compact a session (ADR-0069, §6).

use crate::contract::content::{MediaRef, Message};
use crate::contract::settings::{
    CachePolicy, ProviderEndpoint, SamplingConfig, ThinkingConfig, ToolChoice, ToolDeclaration,
};
use crate::contract::turn::LlmTurnInput;
use crate::ids::ExternalSessionId;
use crate::{AgentProfileName, SessionId, SlotDecl, SlotName, ToolOffer};
use aethereal_bloomery_effects::https::HttpsAuth;
use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_bloomery_program::ProgramRef;
use aethereal_data::{Json, Migrate, Plain, Str};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// A session is opened: who answers its prompts, its system prompt, its tools and slots, and its limits. What it
/// declares holds for the session's life, so the prompt's prefix stays the same from turn to turn.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.session_opened")]
pub struct SessionOpened {
    /// The session.
    pub session: SessionId,
    /// Who answers its prompts, and how.
    pub driver: SessionDriver,
    /// The system prompt.
    pub system: Str,
    /// The tools offered.
    pub tools: Vec<ToolOffer>,
    /// The slots, each with what it starts holding.
    pub slots: BTreeMap<SlotName, SlotDecl>,
    /// The most bytes of a tool's result the model is shown.
    pub max_tool_result_bytes: u32,
}

impl SessionOpened {
    /// The provider loop driving it: none when an external agent does.
    #[must_use]
    pub const fn program(&self) -> Option<&ProgramDriver> {
        match &self.driver {
            SessionDriver::Program(driver) => Some(driver),
            SessionDriver::Acp(_) => None,
        }
    }
}

/// Who answers a session's prompts: a provider program the session's own reactor asks turn by turn, or an external
/// agent whose turns and tool calls its host records.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.session_driver")]
#[allow(
    clippy::large_enum_variant,
    reason = "a session's driver is made once, as it opens, and held once in its state: a box would only add an \
              indirection to every read of it"
)]
pub enum SessionDriver {
    /// A provider program, asked for each turn by `SessionReactor`.
    Program(ProgramDriver),
    /// An external agent speaking the Agent Client Protocol, run by its host.
    Acp(AcpDriver),
}

impl From<ProgramDriver> for SessionDriver {
    fn from(driver: ProgramDriver) -> Self {
        Self::Program(driver)
    }
}

impl From<AcpDriver> for SessionDriver {
    fn from(driver: AcpDriver) -> Self {
        Self::Acp(driver)
    }
}

/// A session driven by a provider program: its model, and how each turn is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.program_driver")]
pub struct ProgramDriver {
    /// The provider program, taking an `LlmTurnInput` and making an `LlmTurnResult`.
    pub provider: ProgramRef,
    /// The model.
    pub model: Str,
    /// The most tokens the model may write in one turn.
    pub max_tokens: u32,
    /// The most turns one prompt may take before the session stops it.
    pub max_turns_per_prompt: u32,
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

impl ProgramDriver {
    /// The provider's input for a turn of a session it drives, prompted by `system`, sent `messages`, and offered
    /// `tools`.
    #[must_use]
    pub fn turn_input(&self, system: Str, messages: Vec<Message>, tools: Vec<ToolDeclaration>) -> LlmTurnInput {
        LlmTurnInput {
            model: self.model.clone(),
            system,
            messages,
            tools,
            tool_choice: self.tool_choice.clone(),
            output_schema: self.output_schema.clone(),
            max_tokens: self.max_tokens,
            thinking: self.thinking,
            cache_policy: self.cache_policy,
            sampling: self.sampling.clone(),
            endpoint: self.endpoint.clone(),
            auth: self.auth.clone(),
            provider_options: self.provider_options.clone(),
        }
    }
}

/// A session driven by an external agent over the Agent Client Protocol: the profile its host runs it by, and what the
/// session asks of the agent. The agent keeps its own loop; its host records each prompt's tool calls and end as the
/// session's events.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.acp_driver")]
pub struct AcpDriver {
    /// The agent's profile, which the host alone resolves to what it runs.
    pub agent: AgentProfileName,
    /// The model the agent is asked to use: its own default when none.
    pub model: Option<Str>,
    /// The mode the agent is asked to work in: its own default when none.
    pub mode: Option<Str>,
    /// The agent's own session to resume: a new one when none.
    pub external_session_id: Option<Str>,
}

/// The user speaks: a conversation begins or goes on, and the count of the prompt's turns starts again.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.user_prompted")]
pub struct UserPrompted {
    /// The session.
    pub session: SessionId,
    /// What the user said.
    pub content: Str,
    /// Media the user attached.
    pub attachments: Vec<MediaRef>,
}

/// The session is stopped: nothing more of it is scheduled.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.session_cancelled")]
pub struct SessionCancelled {
    /// The session.
    pub session: SessionId,
    /// Why.
    pub reason: Str,
}

/// A paused session is resumed, after a rate limit's wait or a compaction.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.session_retry_requested")]
pub struct SessionRetryRequested {
    /// The session.
    pub session: SessionId,
}

/// The session's transcript through an entry is replaced, in the prompts of later turns, by a summary; the full
/// transcript stays in the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.session_compacted")]
pub struct SessionCompacted {
    /// The session.
    pub session: SessionId,
    /// The messages that stand for the transcript replaced.
    pub summary_messages: Vec<Message>,
    /// The last entry of the transcript replaced.
    pub through_seq: Seq,
}

/// Records the external ACP provider's own session identifier assigned to `session`, enabling native `session/load`
/// resume across hibernation and restarts.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.acp_session_bound")]
pub struct AcpSessionBound {
    /// The Bloomery session.
    pub session: SessionId,
    /// The provider-assigned external session identifier returned by ACP `session/new`.
    pub external_session_id: ExternalSessionId,
}

/// Supersedes a bundled program `.wasm` artifact across open sessions after a host release upgrade so resumed sessions
/// invoke the refreshed program bundle rather than a stale pre-upgrade `.wasm` blob (ADR-0069).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.program_bundle_upgraded")]
pub struct ProgramBundleUpgraded {
    /// Previous bundled program `.wasm` artifact superseded by this upgrade.
    pub from: Ref<Blob>,
    /// Replacement bundled program `.wasm` artifact to invoke for subsequent calls.
    pub to: Ref<Blob>,
}

/// Replaces the offered tool list for an open session (for example after a host or reactor upgrade introduces new core
/// tools or retires obsolete ones) while leaving its system prompt, transcript, slots, and driver unchanged (ADR-0069).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.session_tools_updated")]
pub struct SessionToolsUpdated {
    /// The session whose offered tools are replaced.
    pub session: SessionId,
    /// The complete replacement list of tools offered to the session.
    pub tools: Vec<ToolOffer>,
}

/// Adds newly introduced slots to an open session (for example when a host or reactor upgrade introduces a new slot
/// required by upgraded core tools) while preserving any slot already declared on the session unchanged (ADR-0069).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.llm.session_slots_added")]
pub struct SessionSlotsAdded {
    /// The session receiving additional slots.
    pub session: SessionId,
    /// Additional slots to declare on the session; slots already present are preserved unchanged.
    pub slots: BTreeMap<SlotName, SlotDecl>,
}

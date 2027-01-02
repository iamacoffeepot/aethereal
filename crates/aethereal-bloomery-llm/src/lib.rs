//! Bloomery LLM sessions (ADR-0069): a model runs inside Bloomery and calls any program as a tool, through the program's
//! own manifest, without the program knowing it is called by a model.
//!
//! The crate's core, `no_std` with `alloc`, holds:
//!
//! - The validated identifiers [`SessionId`], [`ToolName`], [`SlotName`], [`FieldName`], and [`AgentProfileName`].
//! - The uniform provider [`contract`]: every provider is a program taking an [`LlmTurnInput`] and making an
//!   [`LlmTurnResult`], with reasoning, caching, sampling, tool choice, media attachments, and normalized token usage.
//! - [`SlotDecl`], [`OutputBinding`], and [`ToolOffer`]: a program offered as a tool, its reference fields bound to a
//!   session's typed slots.
//! - The session's journal [`event`]s, its opening naming the [`SessionDriver`] that answers its prompts: a
//!   [`ProgramDriver`], a provider program the session's reactor asks turn by turn, or an [`AcpDriver`], an external
//!   agent whose host records its turns.
//! - The [`codec`] between an offer, its program's manifest, and the model: offers checked against manifests, tool
//!   declarations, the model's arguments encoded as the program's input, and the program's result decoded for the
//!   model and the slots.
//! - The dataflow scheduler [`plan_waves`], which runs tool calls that read the same slots together and orders those
//!   that write them.
//! - The [`session`] loop: [`SessionView`], every session's state folded from its events whichever driver answers it,
//!   and [`SessionReactor`], which asks the provider of each program-driven session for turns and runs the tools they
//!   call, wave by wave.
//! - The concrete [`provider`]s, sampled programs answering turns through a vendor's API: first
//!   [`AnthropicMessages`](provider::anthropic::AnthropicMessages), the Anthropic Messages API.
//! - [`SessionBuilder`], which writes a session's opening from Rust, each slot typed by the kind it holds and each
//!   binding of a program's field to a slot named by [`field!`] and checked by the compiler, for either driver.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod builder;
pub mod codec;
pub mod contract;
pub mod event;
mod ids;
pub mod provider;
#[cfg(test)]
mod samples;
mod schedule;
pub mod session;
mod tool;

pub use builder::{BuilderError, FieldRef, OfferBuilder, SessionBuilder, Slot};
pub use contract::content::{ContentBlock, MediaRef, MediaResult, MediaType, Message, Role};
pub use contract::settings::{
    CachePolicy, ProviderEndpoint, ReasoningEffort, SamplingConfig, ThinkingConfig, ToolChoice, ToolDeclaration,
};
pub use contract::turn::{LlmTurnInput, LlmTurnResult};
pub use contract::usage::{StopReason, TokenUsage};
pub use event::control::{
    AcpDriver, AcpSessionBound, ProgramBundleUpgraded, ProgramDriver, SessionCancelled, SessionCompacted,
    SessionDriver, SessionOpened, SessionRetryRequested, SessionSlotsAdded, SessionToolsUpdated, UserPrompted,
};
pub use event::progress::{
    LlmTurnDispatched, LlmTurnReceived, MAX_TOOL_INPUT_BYTES, PauseReason, SessionFaulted, SessionPaused,
    ToolCallDispatch, ToolCallInput, ToolCallSettled, ToolWaveDispatched, TurnCompleted, TurnStopReason,
};
pub use ids::{
    AgentProfileName, ExternalSessionId, FieldName, IdError, ModeId, ModelId, SessionId, SlotName, ToolName,
};
pub use schedule::{ScheduledCall, Wave, plan_waves};
pub use session::{
    EarlyCancels, InFlight, InFlightRole, SessionAnswer, SessionMetrics, SessionQuery, SessionReactor, SessionState,
    SessionStatus, SessionView,
};
pub use tool::{OutputBinding, SlotDecl, ToolOffer};

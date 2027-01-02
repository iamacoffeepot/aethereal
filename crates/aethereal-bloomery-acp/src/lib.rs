//! The peer session driver (ADR-0069, ADR-0070): runs each Bloomery session whose driver is an external agent over the
//! Agent Client Protocol, and serves the session's tools back to that agent through the shared MCP root, `Mcp`, so a
//! tool the agent calls is requested, run, and settled in the journal exactly as an API session's is.
//!
//! [`AcpSessions`] follows the journal: every `SessionOpened` with an ACP driver is tracked, every `UserPrompted` for
//! one is sent to its agent by an [`AcpSession`] worker, and every `SessionCancelled` ends its worker and its agent.
//! Each worker offers its session's tools to `Mcp` in a scope of their own, which the root mints, and answers each call
//! of them as a tool's worker does. [`AcpStack`] is the port they are served on: one loopback HTTP stack whose first
//! layer, the root, lets a `POST /mcp` in only from a loopback origin and with the bearer of a session whose agent
//! runs, as that session's scope, and whose last is `Mcp`'s routes.
//!
//! All of that is the default `host` feature's. Without it the crate is what a UI hears of a session's agent as it
//! runs, [`SubscribeStream`] and the [`AcpStreamEvent`]s it is told, the permission policy and its refusals, and
//! `AcpSessions` itself, a marker there: its state is the host's with each worker's reference erased, and its actor
//! block, `run(with = "host")`, lets a guest depend on it and address it, never spawn or run it. So a guest screen
//! subscribes to a session's stream without linking the driver's agents, its HTTP stack, or the MCP root (ADR-0059,
//! ADR-0070).

#![forbid(unsafe_code)]
#![cfg_attr(
    not(feature = "host"),
    allow(
        dead_code,
        rustdoc::broken_intra_doc_links,
        rustdoc::private_intra_doc_links,
        reason = "the driver's workers and stack, named in the docs, are `host`'s, as is what only they call (a \
                  bearer is minted only by a worker); the `host` build, a superset of this one, still finds dead code"
    )
)]

#[cfg(feature = "host")]
mod host;
mod mail;
mod permission;
mod root;
mod settings;
mod stream;
mod telemetry;
mod token;
mod tools;
mod tracker;

#[cfg(feature = "host")]
pub use host::{AcpSession, AcpStack, WorkerConfig, defaults};
pub use mail::{
    AgentToolsWorker, BindSessionColony, BindSessionRemote, BindSessionStage, CancelTurn, ColonyAgentEntry,
    ColonyAgentId, ColonyDispatcher, ColonySessionCompacted, ColonySessionScope, ColonySnapshot, ColonySupervisor,
    ColonyTurnTelemetry, ColonyWorker, CompactSession, HibernateSession, ParentActorPath, ProfileModels, PromptSession,
    QueryProfileModels, RemoteEndpointTarget, SessionColony, SessionConfig, SessionKey, SessionStage, SetSessionConfig,
    SetThoughtLevel, StageToolSnapshot, StageToolsWorker, ThoughtLevel, UpdateColonySnapshot, UpdateStageTools,
};
pub use permission::{PermissionPolicy, Refusal, SERVER_NAME, Verdict};
pub use root::AcpSessions;
pub use settings::{AcpSessionsSettings, IdleHibernation};
pub use stream::{
    AcpStreamEvent, AcpStreamEvents, ReportedModels, ReportedModes, StreamEvent, SubscribeStream, UnsubscribeStream,
};
pub use telemetry::{AcpTurnTelemetry, ConfiguredThoughtLevel, MOST_OBSERVED_TOOLS, ObservedToolCall};
pub use token::Token;
pub use tools::{
    AgentDescribed, AgentList, AgentSummary, CallAgentTool, CallStageTool, DescribeAgent, FIXED_COLONY_TOOL_NAMES,
    FIXED_STAGE_TOOL_NAMES, ListAgents, ListStageTools, OfferedTool, StageToolList,
};

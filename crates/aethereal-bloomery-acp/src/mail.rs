//! What the peer driver's actors tell and ask each other (ADR-0070).

use crate::Token;
use aethereal_actor::{ProtocolRef, protocol};
use aethereal_bloomery_agent::{AgentLifetime, AgentStatus, CodeSource, SessionScope};
use aethereal_bloomery_journal::{AgentId, ErasedRef, ProjectId, Seq};
use aethereal_bloomery_llm::{
    AgentProfileName, ModeId, ModelId, SessionId, SlotDecl, SlotName, ToolOffer, UserPrompted,
};
use aethereal_data::{ActorPath, Bound, FixedStr, Key, KindName, Migrate, Plain, Str, text};
use aethereal_tools::{ToolSheet, Tooling};
use std::collections::BTreeMap;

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

/// Stable numeric key for one spawned [`AcpSession`](crate::AcpSession) worker beneath [`AcpSessions`](crate::AcpSessions).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.acp.session_key")]
pub struct SessionKey(pub u64);

impl Key for SessionKey {}

impl SessionKey {
    /// Returns the next sequential worker key.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Formats the bounded tool-scope registration label strictly at the `ToolScope` actor boundary.
    #[must_use]
    pub fn scope_name<const N: usize>(self) -> Option<FixedStr<N>> {
        FixedStr::try_from_str(&text!("s{}", self.0)).ok()
    }
}

/// Take `token` as the bearer of the asking worker's session: asked of the root, and answered once the stack its tools
/// are served on listens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.register")]
pub struct Register {
    /// The worker's key beneath the root.
    pub key: SessionKey,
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
    pub key: SessionKey,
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

/// Closed set of ACP reasoning/thought levels exposed by Bloomery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.acp.thought_level")]
pub enum ThoughtLevel {
    Low,
    Medium,
    High,
}

impl ThoughtLevel {
    /// Wire value passed to ACP `session/set_config_option` for `thought_level`.
    #[must_use]
    pub const fn as_acp_value(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Parses a wire thought level (`"low"`, `"medium"`, or `"high"`, case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("low") {
            return Some(Self::Low);
        }
        if trimmed.eq_ignore_ascii_case("medium") {
            return Some(Self::Medium);
        }
        if trimmed.eq_ignore_ascii_case("high") {
            return Some(Self::High);
        }
        None
    }
}

/// Typed live configuration change applied to an ACP session via `session/set_config_option`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.session_config")]
pub enum SessionConfig {
    ThoughtLevel(ThoughtLevel),
    Model(ModelId),
    Mode(ModeId),
}

impl SessionConfig {
    /// ACP `config_id` key sent on the wire.
    #[must_use]
    pub const fn config_id(&self) -> &'static str {
        match self {
            Self::ThoughtLevel(_) => "thought_level",
            Self::Model(_) => "model",
            Self::Mode(_) => "mode",
        }
    }

    /// ACP string value sent on the wire.
    #[must_use]
    pub fn wire_value(&self) -> Str {
        match self {
            Self::ThoughtLevel(level) => Str::from_static(level.as_acp_value()),
            Self::Model(model) => Str::copy_str(model.as_str()),
            Self::Mode(mode) => Str::copy_str(mode.as_str()),
        }
    }
}

/// Applies one typed [`SessionConfig`] (`ThoughtLevel`, `Model`, or `Mode`) to `session`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.set_session_config")]
pub struct SetSessionConfig {
    pub session: SessionId,
    pub config: SessionConfig,
}

/// Internal worker command applying one typed [`SessionConfig`] to an `AcpSession`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.apply_session_config")]
pub struct ApplySessionConfig {
    pub config: SessionConfig,
}

/// Internal worker command merging newly declared slots into a running `AcpSession` after `SessionSlotsAdded`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.apply_session_slots")]
pub struct ApplySessionSlots {
    pub slots: BTreeMap<SlotName, SlotDecl>,
}

/// Internal worker command replacing a running `AcpSession`'s static offered tool list after `SessionToolsUpdated`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.apply_session_tools")]
pub struct ApplySessionTools {
    pub tools: Vec<ToolOffer>,
}

/// Requests that [`AcpSessions`](crate::AcpSessions) submit a prompt turn to `session` (appending `UserPrompted` to
/// the journal immediately when idle, or queuing until the active turn finishes or the session opens).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.prompt_session")]
pub struct PromptSession {
    pub session: SessionId,
    pub content: Str,
}

/// Requests that [`AcpSessions`](crate::AcpSessions) interrupt the active turn running on `session` without cancelling
/// the durable journal session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.cancel_turn")]
pub struct CancelTurn {
    pub session: SessionId,
}

/// Internal worker command telling a running `AcpSession` worker to cancel its in-flight turn cleanly without faulting
/// or ending the durable session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.interrupt_turn")]
pub struct InterruptTurn;

/// Requests that [`AcpSessions`](crate::AcpSessions) compact `session` when idle using summary-preserving compaction
/// (native `/compact` in-session for Claude CLI, or a summarization turn + summary handoff for generic ACP providers).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.compact_session")]
pub struct CompactSession {
    pub session: SessionId,
}

/// Internal worker command asking an idle `AcpSession` worker to execute summary-preserving compaction through
/// `through_seq`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.run_compact")]
pub struct RunCompact {
    pub through_seq: Seq,
}

/// Internal worker-to-root notification clearing the in-flight compaction marker when compaction was skipped or failed
/// without emitting `SessionCompacted`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.compact_settled")]
pub struct CompactSettled {
    pub session: SessionId,
}

/// Requests that [`AcpSessions`](crate::AcpSessions) hibernate `session`'s idle ACP subprocess without cancelling the
/// durable journal session, so the next prompt resumes via `session/load`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.hibernate_session")]
pub struct HibernateSession {
    pub session: SessionId,
}

/// Which Bloomery stage an ACP session is bound to for live stage tool visibility.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.session_stage")]
pub enum SessionStage {
    /// Not bound to an interactive stage (General, Void, or standalone sessions).
    #[default]
    Unscoped,
    /// Bound strictly to the interactive project stage identified by this [`ProjectId`].
    Project(ProjectId),
}

impl SessionStage {
    /// Whether this session is bound to an interactive project stage.
    #[must_use]
    pub const fn is_project(self) -> bool {
        matches!(self, Self::Project(_))
    }

    /// Bound [`ProjectId`] when [`Self::Project`].
    #[must_use]
    pub const fn project(self) -> Option<ProjectId> {
        match self {
            Self::Unscoped => None,
            Self::Project(project) => Some(project),
        }
    }
}

/// Active [`Tooling`] actor endpoint backing one stage's dynamic tools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.stage_tools_worker")]
pub enum StageToolsWorker {
    /// No active stage actor is serving tools.
    #[default]
    Absent,
    /// Live stage actor serving [`Tooling`] calls.
    Active(ProtocolRef<Tooling>),
}

/// Current live tool snapshot registered for one stage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.stage_tool_snapshot")]
pub struct StageToolSnapshot {
    pub revision: u64,
    pub tools: Vec<ToolSheet>,
    pub worker: StageToolsWorker,
}

/// Associates `session` with `stage` inside [`AcpSessions`](crate::AcpSessions) so the session's scoped MCP server
/// mirrors only that stage's live tools (or clears them when [`SessionStage::Unscoped`]).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.bind_session_stage")]
pub struct BindSessionStage {
    pub session: SessionId,
    pub stage: SessionStage,
}

/// Pushes an updated live tool snapshot for `project` into [`AcpSessions`](crate::AcpSessions), which fans it out
/// strictly to active workers bound to `project`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.update_stage_tools")]
pub struct UpdateStageTools {
    pub project: ProjectId,
    pub revision: u64,
    pub tools: Vec<ToolSheet>,
    pub worker: StageToolsWorker,
}

/// Internal worker command updating a running `AcpSession`'s bound stage and its initial live tool snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.apply_session_stage")]
pub struct ApplySessionStage {
    pub stage: SessionStage,
    pub snapshot: StageToolSnapshot,
}

/// Internal worker command pushing an updated live tool snapshot for `project` into a running `AcpSession`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.apply_stage_tools")]
pub struct ApplyStageTools {
    pub project: ProjectId,
    pub snapshot: StageToolSnapshot,
}

/// Remote Streamable HTTP/WebSocket ACP endpoint bound to a session (ADR-0070).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.remote_endpoint_target")]
pub struct RemoteEndpointTarget {
    /// Endpoint URL (`http://`, `https://`, `ws://`, or `wss://`).
    pub endpoint: Str,
    /// Optional secret name resolved by the host `SecretStore` for Bearer authentication over TLS.
    pub auth_secret: Option<Str>,
}

/// Binds `session` to a remote Streamable HTTP/WebSocket ACP endpoint (or clears it back to local profile when `None`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.bind_session_remote")]
pub struct BindSessionRemote {
    pub session: SessionId,
    pub remote: Option<RemoteEndpointTarget>,
}

/// Internal worker command updating a running `AcpSession`'s remote ACP transport target.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.apply_session_remote")]
pub struct ApplySessionRemote {
    pub remote: Option<RemoteEndpointTarget>,
}

/// Asks [`AcpSessions`](crate::AcpSessions) for the live model catalog of `profile`.
///
/// Returns cached live models immediately when already reported by a connected session or prior probe; otherwise opens
/// a short-lived ACP connection (`initialize` + `session/new`, then `close`) to read the provider's real model list.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.query_profile_models")]
pub struct QueryProfileModels {
    pub profile: AgentProfileName,
}

/// Result of a live [`QueryProfileModels`] probe against an ACP provider profile.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.profile_models")]
pub enum ProfileModels {
    /// The provider reported its live model catalog (and optional active default model).
    Known { profile: AgentProfileName, current: Option<ModelId>, available: Vec<ModelId> },
    /// The provider requires sign-in before reporting models.
    AuthRequired { profile: AgentProfileName, detail: Str },
    /// The provider could not be started or did not report models.
    Unavailable { profile: AgentProfileName, detail: Str },
}

/// Which colony agent identity an ACP session acts on behalf of (Bloomery ADR-0005 §2.4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.session_colony")]
pub enum SessionColony {
    /// Not bound to a colony agent; fixed colony tools are not offered.
    #[default]
    Unbound,
    /// Bound to the durable colony agent identified by this [`AgentId`].
    Agent(AgentId),
}

impl SessionColony {
    /// Whether this session is bound to a colony agent and receives the fixed colony toolset.
    #[must_use]
    pub const fn is_bound(self) -> bool {
        matches!(self, Self::Agent(_))
    }

    /// Bound [`AgentId`] when [`Self::Agent`].
    #[must_use]
    pub const fn agent(self) -> Option<AgentId> {
        match self {
            Self::Unbound => None,
            Self::Agent(agent) => Some(agent),
        }
    }
}

/// Notification from [`AcpSessions`](crate::AcpSessions) to [`ColonyDispatcher`] carrying the unforgeable
/// [`ToolScope`](aethereal_tools::ToolScope) state of a colony-bound ACP session worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_session_scope")]
pub struct ColonySessionScope {
    /// Durable colony agent bound to this ACP session.
    pub agent_id: AgentId,
    /// Unforgeable [`ToolScope`](aethereal_tools::ToolScope) state of the session's live worker.
    pub scope: SessionScope,
}

/// Per-turn token usage telemetry forwarded from [`AcpSessions`](crate::AcpSessions) to [`ColonyDispatcher`]
/// so the host colony runtime delivers accurate `context_tokens` on `TurnDone` without scanning the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_turn_telemetry")]
pub struct ColonyTurnTelemetry {
    /// Bloomery session that completed a prompt turn.
    pub session: SessionId,
    /// Single-request context window tokens at the end of that turn.
    pub context_tokens: u64,
    /// Model context window limit reported by the provider (`0` when unreported).
    pub context_limit_tokens: u64,
}

/// Notification from [`AcpSessions`](crate::AcpSessions) to [`ColonyDispatcher`] confirming that `session` completed
/// compaction and committed `SessionCompacted` to the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_session_compacted")]
pub struct ColonySessionCompacted {
    /// Bloomery session whose compaction completed.
    pub session: SessionId,
}

/// Protocol spoken by the host colony runtime (`ColonyRuntime`) to receive per-session
/// [`ToolScope`](aethereal_tools::ToolScope), token telemetry, and compaction completion notifications from
/// colony-bound ACP sessions.
#[protocol(ColonySessionScope, ColonyTurnTelemetry, ColonySessionCompacted)]
pub struct ColonyDispatcher;

/// Live [`ColonyDispatcher`] actor endpoint receiving colony session scope notifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.colony_worker")]
pub enum ColonyWorker {
    /// No active colony host bridge is registered.
    #[default]
    Absent,
    /// Live colony bridge actor serving [`ColonyDispatcher`] notifications.
    Active(ProtocolRef<ColonyDispatcher>),
}

/// Active [`Tooling`] actor endpoint backing one colony agent's offered tools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.agent_tools_worker")]
pub enum AgentToolsWorker {
    /// Agent has no active live [`Tooling`] worker.
    #[default]
    Absent,
    /// Live agent actor serving [`Tooling`] calls.
    Active(ProtocolRef<Tooling>),
}

/// Supervisor root [`ActorPath`] of the colony snapshot, used for formatting and parsing colony-relative paths.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_supervisor")]
pub enum ColonySupervisor {
    /// No colony bridge supervisor path is bound yet.
    #[default]
    Unset,
    /// Logical [`ActorPath`] of the supervising colony runtime.
    Root(ActorPath),
}

impl ColonySupervisor {
    /// Returns the supervisor root [`ActorPath`] when bound.
    #[must_use]
    pub const fn path(&self) -> Option<&ActorPath> {
        match self {
            Self::Unset => None,
            Self::Root(path) => Some(path),
        }
    }
}

/// Secondary durable Desk [`AgentId`] metadata attached to a colony actor when it has a Desk session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_agent_id")]
pub enum ColonyAgentId {
    /// Actor is addressed solely by its logical [`ActorPath`] (for example `HumanActor` or a WASM-only sub-actor).
    #[default]
    None,
    /// Actor is linked to a durable Desk [`AgentId`].
    Id(AgentId),
}

impl ColonyAgentId {
    /// Returns the linked Desk [`AgentId`] when present.
    #[must_use]
    pub const fn get(self) -> Option<AgentId> {
        match self {
            Self::None => None,
            Self::Id(id) => Some(id),
        }
    }
}

/// Direct supervising parent logical [`ActorPath`] of a colony actor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.parent_actor_path")]
pub enum ParentActorPath {
    /// Root colony actor directly beneath the supervisor.
    #[default]
    Root,
    /// Child actor beneath `Parent(path)`.
    Parent(ActorPath),
}

impl ParentActorPath {
    /// Returns the direct parent logical [`ActorPath`] when not a root actor.
    #[must_use]
    pub const fn path(&self) -> Option<&ActorPath> {
        match self {
            Self::Root => None,
            Self::Parent(path) => Some(path),
        }
    }
}

/// Live metadata and offered tools for one agent in a [`ColonySnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.colony_agent_entry")]
pub struct ColonyAgentEntry {
    /// Logical [`ActorPath`] of this colony actor (generation segment stripped).
    pub path: ActorPath,
    /// Direct supervising parent logical [`ActorPath`], or [`ParentActorPath::Root`] for root actors.
    pub parent_path: ParentActorPath,
    /// Optional durable Desk [`AgentId`] linking this actor to its Desk chat session.
    pub agent_id: ColonyAgentId,
    /// Qualified Aethereal actor kind name of this agent's archetype.
    pub archetype: KindName,
    /// Human-readable display label (never used for internal routing).
    pub label: Str,
    /// Cargo crate name declared in the live `bloomery.agents` manifest.
    pub crate_name: Str,
    /// Repo-relative Rust source file declared in the live `bloomery.agents` manifest.
    pub source_file: Str,
    /// Active code source governing this agent's live WASM bundle.
    pub code_source: CodeSource,
    /// Persistent or ephemeral lifetime policy.
    pub lifetime: AgentLifetime,
    /// Live execution status.
    pub status: AgentStatus,
    /// Whether this agent is currently archived.
    pub archived: bool,
    /// Session-local `aethereal-tools` tool sheets private to this agent's own ACP `ToolScope` (never exposed in
    /// `describe_agent` or `call_agent_tool`).
    pub session_tools: Vec<ToolSheet>,
    /// Colony-shared `aethereal-tools` tool sheets visible to peer agents via `describe_agent` / `call_agent_tool`.
    pub tools: Vec<ToolSheet>,
    /// Live [`Tooling`] worker endpoint when tools are offered.
    pub worker: AgentToolsWorker,
}

/// Live colony roster, per-agent [`Tooling`] workers, and [`ColonyDispatcher`] endpoint pushed into
/// [`AcpSessions`](crate::AcpSessions).
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.colony_snapshot")]
pub struct ColonySnapshot {
    /// Monotonically increasing colony snapshot revision.
    pub revision: u64,
    /// Supervising colony runtime [`ActorPath`] used to format and parse colony-relative paths.
    pub supervisor: ColonySupervisor,
    /// All known colony agents in deterministic path order.
    pub agents: Vec<ColonyAgentEntry>,
    /// Host colony dispatcher receiving per-session scope updates.
    pub dispatcher: ColonyWorker,
}

impl ColonySnapshot {
    /// Returns the agent linked to durable Desk `id`, or `None` when absent.
    #[must_use]
    pub fn agent(&self, id: AgentId) -> Option<&ColonyAgentEntry> {
        self.agents.iter().find(|entry| entry.agent_id == ColonyAgentId::Id(id))
    }

    /// Returns the agent at logical [`ActorPath`] `path`, or `None` when absent.
    #[must_use]
    pub fn agent_by_path(&self, path: &ActorPath) -> Option<&ColonyAgentEntry> {
        self.agents.iter().find(|entry| entry.path == *path)
    }
}

/// Associates `session` with `colony` inside [`AcpSessions`](crate::AcpSessions) so colony-bound sessions receive the
/// three fixed colony discovery/invocation tools (`list_agents`, `describe_agent`, `call_agent_tool`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.bind_session_colony")]
pub struct BindSessionColony {
    pub session: SessionId,
    pub colony: SessionColony,
}

/// Pushes an updated live [`ColonySnapshot`] into [`AcpSessions`](crate::AcpSessions), fanning it out to all
/// colony-bound workers without churning their `Mcp` tool schemas.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.update_colony_snapshot")]
pub struct UpdateColonySnapshot {
    pub snapshot: ColonySnapshot,
}

/// Internal worker command updating a running `AcpSession`'s bound colony agent identity and snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.apply_session_colony")]
pub struct ApplySessionColony {
    pub colony: SessionColony,
    pub snapshot: ColonySnapshot,
}

/// Internal worker command pushing an updated [`ColonySnapshot`] into a running `AcpSession`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.apply_colony_snapshot")]
pub struct ApplyColonySnapshot {
    pub snapshot: ColonySnapshot,
}

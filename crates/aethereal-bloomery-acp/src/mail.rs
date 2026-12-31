//! What the peer driver's actors tell and ask each other (ADR-0070).

use crate::Token;
use aethereal_actor::{ProtocolRef, protocol};
use aethereal_bloomery_agent::{AgentLifetime, AgentMail, AgentStatus, Recipient, SpawnAgentSpec};
use aethereal_bloomery_journal::{AgentId, ErasedRef, ProjectId, Seq};
use aethereal_bloomery_llm::{AgentProfileName, ModeId, ModelId, SessionId, UserPrompted};
use aethereal_data::{Bound, FixedStr, Key, KindName, Plain, Str, text};
use aethereal_tools::{ToolSheet, Tooling};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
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

/// Requests that [`AcpSessions`](crate::AcpSessions) hibernate `session`'s idle ACP subprocess without cancelling the
/// durable journal session, so the next prompt resumes via `session/load`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.hibernate_session")]
pub struct HibernateSession {
    pub session: SessionId,
}

/// Name of the built-in stage-scoped discovery tool exposed to project-scoped ACP sessions.
pub const LIST_STAGE_TOOLS_NAME: &str = "list_stage_tools";

/// Name of the built-in stage-scoped dispatch tool exposed to project-scoped ACP sessions.
pub const CALL_STAGE_TOOL_NAME: &str = "call_stage_tool";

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

/// Name of the fixed colony discovery tool listing live agents in scope (Bloomery ADR-0005 §2.4).
pub const LIST_AGENTS_TOOL_NAME: &str = "list_agents";

/// Name of the fixed colony inspection tool returning one agent's metadata and offered tools (Bloomery ADR-0005 §2.4).
pub const DESCRIBE_AGENT_TOOL_NAME: &str = "describe_agent";

/// Name of the fixed colony dispatch tool invoking one live agent's offered tool (Bloomery ADR-0005 §2.4).
pub const CALL_AGENT_TOOL_NAME: &str = "call_agent_tool";

/// Name of the fixed colony messaging tool sending asynchronous mail to an agent or Human (Bloomery ADR-0005 §2.4).
pub const SEND_MAIL_TOOL_NAME: &str = "send_mail";

/// Name of the fixed colony supervision tool spawning a child agent under the caller (Bloomery ADR-0005 §2.4).
pub const SPAWN_AGENT_TOOL_NAME: &str = "spawn_agent";

/// All five fixed colony tools offered to colony-bound ACP sessions (Bloomery ADR-0005 §2.4).
pub const FIXED_COLONY_TOOL_NAMES: &[&str] = &[
    LIST_AGENTS_TOOL_NAME,
    DESCRIBE_AGENT_TOOL_NAME,
    CALL_AGENT_TOOL_NAME,
    SEND_MAIL_TOOL_NAME,
    SPAWN_AGENT_TOOL_NAME,
];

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

/// Request from an ACP session to the host colony bridge to deliver mail on behalf of `sender`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_send_mail")]
pub struct ColonySendMail {
    /// Sending agent identity owned by the calling ACP session.
    pub sender: AgentId,
    /// Typed addressee (`Recipient::Agent` or `Recipient::Human`).
    pub recipient: Recipient,
    /// Message payload to route through the colony host runtime.
    pub mail: AgentMail,
}

/// Answer to [`ColonySendMail`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_mail_sent")]
pub enum ColonyMailSent {
    /// Mail was accepted and routed (or appended to `HumanInbox`).
    Delivered,
    /// Mail was refused (for example unknown/archived target or autonomous turn circuit breaker).
    Refused { reason: Str },
}

/// Request from an ACP session to the host colony bridge to spawn a child agent under `parent`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_spawn_agent")]
pub struct ColonySpawnAgent {
    /// Supervising parent agent identity owned by the calling ACP session.
    pub parent: AgentId,
    /// Child archetype, label, lifetime, and optional initial prompt.
    pub spec: SpawnAgentSpec,
}

/// Answer to [`ColonySpawnAgent`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_agent_spawned")]
pub enum ColonyAgentSpawned {
    /// Child agent was registered in the colony supervision tree.
    Spawned { agent_id: AgentId, depth: u16, lifetime: AgentLifetime },
    /// Spawn was refused (for example `max_depth` exceeded or paused parent).
    Refused { reason: Str },
}

/// Protocol spoken by the host colony runtime (`AgentBridge`) to serve `send_mail` and `spawn_agent` tool calls from
/// colony-bound ACP sessions.
#[protocol(ColonySendMail(answers = ColonyMailSent), ColonySpawnAgent(answers = ColonyAgentSpawned))]
pub struct ColonyDispatcher;

/// Live [`ColonyDispatcher`] actor endpoint backing colony-wide `send_mail` and `spawn_agent` calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.colony_worker")]
pub enum ColonyWorker {
    /// No active colony host bridge is registered.
    #[default]
    Absent,
    /// Live colony bridge actor serving [`ColonyDispatcher`] requests.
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

/// Live metadata and offered tools for one agent in a [`ColonySnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.colony_agent_entry")]
pub struct ColonyAgentEntry {
    /// Durable typed agent identifier.
    pub agent_id: AgentId,
    /// Direct parent agent in the supervision tree, or `None` for root agents.
    pub parent: Option<AgentId>,
    /// Supervision tree depth (`0` for root agents).
    pub depth: u16,
    /// Qualified Aethereal actor kind name of this agent's archetype.
    pub archetype: KindName,
    /// Human-readable display label (never used for internal routing).
    pub label: Str,
    /// Persistent or ephemeral lifetime policy.
    pub lifetime: AgentLifetime,
    /// Live execution status.
    pub status: AgentStatus,
    /// Whether this agent is currently archived.
    pub archived: bool,
    /// Live `aethereal-tools` tool sheets offered by this agent.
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
    /// All known colony agents in deterministic `AgentId` order.
    pub agents: Vec<ColonyAgentEntry>,
    /// Host colony dispatcher serving `send_mail` and `spawn_agent`.
    pub dispatcher: ColonyWorker,
}

/// Associates `session` with `colony` inside [`AcpSessions`](crate::AcpSessions) so colony-bound sessions receive the
/// five fixed colony tools (`list_agents`, `describe_agent`, `call_agent_tool`, `send_mail`, `spawn_agent`).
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

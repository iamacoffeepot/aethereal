//! Thin durable UI/session metadata roster (`AgentId` <-> logical `ActorPath`, locked provider/model/effort,
//! `CodeSource`, archive state, and ephemeral auto-archive timers) where Aethereal's actor tree (`ActorPath` +
//! `turn.terminate_child`) owns hierarchy and live teardown (Bloomery ADR-0005 §2.5, §2.7).

use aethereal_bloomery_acp::ThoughtLevel;
use aethereal_bloomery_agent::{
    AgentLifetime, AgentStatus, CodeSource, SpawnAgentSpec, colony_agent_path, logical_actor_path,
};
use aethereal_bloomery_agents::DefaultAgent;
use aethereal_bloomery_journal::{AgentId, Blob, HeadRef, Ref};
use aethereal_bloomery_llm::{AgentProfileName, ModelId, SessionId};
use aethereal_data::{ActorPath, Kind, KindName, Plain, Str, text};
use core::fmt;
use std::collections::BTreeMap;

/// Default supervising bridge logical [`ActorPath`] when constructing a standalone [`AgentRoster`].
pub const DEFAULT_SUPERVISOR_PATH: ActorPath = ActorPath::new("bloomery.colony");

/// Default maximum supervision tree depth allowed for spawned child agents (Bloomery ADR-0005 §2.7).
pub const DEFAULT_MAX_SPAWN_DEPTH: u16 = 4;

/// Default auto-archive countdown for completed ephemeral agents in seconds (5 minutes).
pub const DEFAULT_EPHEMERAL_AUTO_ARCHIVE_SECONDS: u64 = 300;

/// Policy governing automatic archiving of completed [`AgentLifetime::Ephemeral`] agents (Bloomery ADR-0005 §2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.ephemeral_archive_policy")]
pub enum EphemeralArchivePolicy {
    /// Ephemeral agents remain visible in `Done` until archived manually or promoted via `Keep`.
    Manual,
    /// Ephemeral agents auto-archive after remaining `Done` and unselected for `seconds` seconds.
    AfterSeconds(u64),
}

impl Default for EphemeralArchivePolicy {
    fn default() -> Self {
        Self::AfterSeconds(DEFAULT_EPHEMERAL_AUTO_ARCHIVE_SECONDS)
    }
}

/// Countdown state for an [`AgentLifetime::Ephemeral`] agent's auto-archive timer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.ephemeral_timer_state")]
pub enum EphemeralTimerState {
    /// Agent is persistent, archived, not `Done`, or under [`EphemeralArchivePolicy::Manual`].
    #[default]
    Inactive,
    /// Countdown is active and expires at `deadline_millis`.
    Counting { deadline_millis: u64 },
    /// Agent is currently selected or viewed by the human; countdown is reset and held until released.
    HeldBySelection,
}

/// Whether the colony holds an agent paused.
///
/// This is the roster's own word, kept apart from [`AgentStatus::Paused`], which an agent may also report of itself:
/// an agent's reports cross the colony's pauses and resumes in the mail, so they cannot say whether a pause stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.pause_hold")]
pub enum PauseHold {
    /// No pause stands.
    #[default]
    Released,
    /// Paused by the operator, an ancestor's cascade, or the circuit breaker, until resumed, woken, or archived.
    Held,
}

/// Durable archival state of one agent in [`AgentRoster`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.archive_state")]
pub enum ArchiveState {
    /// Live in the colony supervision tree.
    #[default]
    Active,
    /// Archived directly as the root of an archive action (or via ephemeral auto-archive).
    ArchivedDirectly,
    /// Archived as part of a supervising ancestor's subtree cascade rooted at this [`AgentId`].
    ArchivedWithParent(AgentId),
}

impl ArchiveState {
    /// Returns `true` when this agent is live (not archived).
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }

    /// Returns `true` when this agent is archived (directly or with a parent cascade).
    #[must_use]
    pub const fn is_archived(self) -> bool {
        !self.is_active()
    }
}

/// Model selection within an agent's locked LLM provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.model_selection")]
pub enum ModelSelection {
    /// Use the locked provider's default model.
    #[default]
    ProviderDefault,
    /// Use a specific model identifier within the locked provider.
    Explicit(ModelId),
}

impl ModelSelection {
    /// Explicit model identifier when [`Self::Explicit`].
    #[must_use]
    pub const fn model(&self) -> Option<&ModelId> {
        match self {
            Self::ProviderDefault => None,
            Self::Explicit(model) => Some(model),
        }
    }
}

/// Reasoning effort selection within an agent's locked LLM provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.effort_selection")]
pub enum EffortSelection {
    /// Use the locked provider's default reasoning effort.
    #[default]
    ProviderDefault,
    /// Use an explicit reasoning effort level.
    Explicit(ThoughtLevel),
}

impl EffortSelection {
    /// Explicit reasoning effort level when [`Self::Explicit`].
    #[must_use]
    pub const fn effort(self) -> Option<ThoughtLevel> {
        match self {
            Self::ProviderDefault => None,
            Self::Explicit(level) => Some(level),
        }
    }
}

/// Last known-good compiled `.wasm` artifact recorded for an agent's `codeBranch` rollback safety.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.known_good_wasm")]
pub enum KnownGoodWasm {
    /// No local `codeBranch` build has succeeded yet.
    #[default]
    None,
    /// Last verified compiled `.wasm` blob retained across self-edit compile failures.
    Verified(Ref<Blob>),
}

impl KnownGoodWasm {
    /// Returns the verified `.wasm` blob ref when present.
    #[must_use]
    pub const fn blob(self) -> Option<Ref<Blob>> {
        match self {
            Self::None => None,
            Self::Verified(blob) => Some(blob),
        }
    }
}

/// Optional durable ACP session linked to one colony agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.cortex_session")]
pub enum CortexSession {
    /// No ACP cortex session has been bound yet.
    #[default]
    Unbound,
    /// Bound to this durable ACP [`SessionId`].
    Bound(SessionId),
}

impl CortexSession {
    /// Bound [`SessionId`] when [`Self::Bound`].
    #[must_use]
    pub const fn session(&self) -> Option<&SessionId> {
        match self {
            Self::Unbound => None,
            Self::Bound(session) => Some(session),
        }
    }

    /// Returns `true` when bound to `session`.
    #[must_use]
    pub fn matches(&self, session: &SessionId) -> bool {
        matches!(self, Self::Bound(bound) if bound == session)
    }
}

/// Currently selected/focused agent in [`AgentRoster`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.selected_agent")]
pub enum SelectedAgent {
    /// No agent is currently selected.
    #[default]
    None,
    /// This agent is currently selected/focused (holding any `Done` ephemeral timer).
    Selected(AgentId),
}

impl SelectedAgent {
    /// Selected [`AgentId`] when [`Self::Selected`].
    #[must_use]
    pub const fn agent_id(self) -> Option<AgentId> {
        match self {
            Self::None => None,
            Self::Selected(id) => Some(id),
        }
    }

    /// Converts a boundary `Option<AgentId>` into a typed [`SelectedAgent`].
    #[must_use]
    pub const fn from_option(id: Option<AgentId>) -> Self {
        match id {
            None => Self::None,
            Some(agent_id) => Self::Selected(agent_id),
        }
    }
}

/// Optional locked-provider guard checked when updating an agent's model or effort.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.provider_constraint")]
pub enum ProviderConstraint {
    /// Accept whatever locked provider the agent currently uses.
    #[default]
    AnyLocked,
    /// Require the agent's locked provider to match this profile or refuse the update.
    Expect(AgentProfileName),
}

/// Patch update for an agent's model selection within its locked provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.model_update")]
pub enum ModelUpdate {
    /// Keep the existing model selection unchanged.
    #[default]
    Keep,
    /// Switch to this explicit model within the locked provider.
    Set(ModelId),
}

/// Patch update for an agent's reasoning effort within its locked provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.effort_update")]
pub enum EffortUpdate {
    /// Keep the existing reasoning effort unchanged.
    #[default]
    Keep,
    /// Switch to this explicit reasoning effort within the locked provider.
    Set(ThoughtLevel),
}

/// Request to register a new top-level (depth `0`) agent in [`AgentRoster`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.root_agent_spec")]
pub struct RootAgentSpec {
    /// Qualified Aethereal actor kind name for this agent's archetype.
    pub archetype: KindName,
    /// Human-readable display label (never used for internal addressing).
    pub label: Str,
    /// Lifetime policy (`Persistent` or `Ephemeral`).
    pub lifetime: AgentLifetime,
    /// LLM provider profile locked for the lifetime of this agent.
    pub provider: AgentProfileName,
    /// Initial model selection within `provider`.
    pub model: ModelSelection,
    /// Initial reasoning effort selection within `provider`.
    pub effort: EffortSelection,
    /// Initial `#[agent]` Rust code source (`Branch` permitted strictly on `Persistent` agents).
    pub code_source: CodeSource,
}

impl RootAgentSpec {
    /// Creates a persistent root [`DefaultAgent`] specification locked to `provider`.
    #[must_use]
    pub fn persistent_default(label: Str, provider: AgentProfileName) -> Self {
        Self {
            archetype: DefaultAgent::NAME,
            label,
            lifetime: AgentLifetime::Persistent,
            provider,
            model: ModelSelection::ProviderDefault,
            effort: EffortSelection::ProviderDefault,
            code_source: CodeSource::Inherit,
        }
    }
}

/// Direct supervising parent of one colony agent in [`AgentRoster`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.agent_parent")]
pub enum AgentParent {
    /// Top-level agent directly beneath the colony supervisor.
    #[default]
    Root,
    /// Child agent supervised beneath this parent [`AgentId`].
    ChildOf(AgentId),
}

/// How an [`AgentRecord`] entered [`AgentRoster`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.agent_origin")]
pub enum AgentOrigin {
    /// Durable or roster-managed agent (Desk agent, `spawn_root`, or `spawn_child` spec).
    #[default]
    Roster,
    /// Dynamically spawned WASM sub-actor registered directly on `AgentBus` by its supervising parent actor.
    DynamicChild,
}

/// Durable Desk agent registration parameters folded from [`AgentCreated`](aethereal_bloomery_views::AgentCreated).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.desk_agent_spec")]
pub struct DeskAgentSpec {
    pub agent_id: AgentId,
    pub label: Str,
    pub provider: AgentProfileName,
    pub model: ModelSelection,
    pub effort: EffortSelection,
    pub app_branch: HeadRef,
    pub session: SessionId,
}

/// Thin durable UI/session metadata record for one Desk-managed colony agent.
///
/// Supervision hierarchy (`parent`, `depth`, `descendants`) is derived purely from [`Self::actor_path`] rather than
/// duplicated in parallel tree pointers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.agent_record")]
pub struct AgentRecord {
    /// Secondary durable Desk identifier linking this actor to its ACP session and `HeadRef::DeskAgent`.
    pub agent_id: AgentId,
    /// Canonical colony logical [`ActorPath`] (generation segment stripped) — single source of truth for hierarchy.
    pub actor_path: ActorPath,
    /// Qualified Aethereal actor kind name of this agent's archetype.
    pub archetype: KindName,
    /// Mutable human-readable display label (never used for internal routing).
    pub label: Str,
    /// Persistent or ephemeral lifetime policy.
    pub lifetime: AgentLifetime,
    /// Live lifecycle status (`Resting`, `Thinking`, `Reflex`, `NeedsYou`, `Error`, `Done`, `Paused`).
    pub status: AgentStatus,
    /// Optional concise detail explaining the current status.
    pub status_detail: Str,
    /// Whether the colony holds this agent paused, whatever [`Self::status`] the agent last reported.
    pub pause_hold: PauseHold,
    /// Whether this agent is active, archived directly, or archived via a parent cascade.
    pub archive_state: ArchiveState,
    /// LLM provider profile locked at creation time (cannot change without creating a new agent).
    pub provider: AgentProfileName,
    /// Current model selection within [`Self::provider`].
    pub model: ModelSelection,
    /// Current reasoning effort selection within [`Self::provider`].
    pub effort: EffortSelection,
    /// Isolated app work branch for this agent's coding sessions (`HeadRef::DeskAgent(agent_id)`).
    pub app_branch: HeadRef,
    /// Explicit `#[agent]` Rust code source (`Inherit` or `Branch(head)`).
    pub code_source: CodeSource,
    /// Last verified compiled `.wasm` blob for this agent's `codeBranch`.
    pub last_known_good_wasm: KnownGoodWasm,
    /// Ephemeral auto-archive countdown state when [`Self::lifetime`] is [`AgentLifetime::Ephemeral`].
    pub ephemeral_timer: EphemeralTimerState,
    /// Durable ACP session bound to this agent, once created.
    pub session: CortexSession,
    /// Direct supervising parent of this agent (`Root` or `ChildOf(parent_id)`).
    pub parent: AgentParent,
    /// Whether this record is roster-managed or a dynamically spawned WASM child actor.
    pub origin: AgentOrigin,
}

impl AgentRecord {
    /// Returns `true` when this record represents a dynamically spawned WASM child actor.
    #[must_use]
    pub const fn is_dynamic_child(&self) -> bool {
        matches!(self.origin, AgentOrigin::DynamicChild)
    }

    /// Returns `true` when this agent is live (not archived).
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.archive_state.is_active()
    }

    /// Returns `true` when this agent is archived.
    #[must_use]
    pub const fn is_archived(&self) -> bool {
        self.archive_state.is_archived()
    }

    /// Returns `true` when the colony holds this agent paused.
    #[must_use]
    pub const fn is_held(&self) -> bool {
        matches!(self.pause_hold, PauseHold::Held)
    }

    /// Returns `true` when the colony holds this agent paused, or it reported itself so.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.is_held() || matches!(self.status, AgentStatus::Paused)
    }
}

/// Typed validation and lifecycle errors returned by [`AgentRoster`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.roster_error")]
pub enum RosterError {
    /// No agent exists with this [`AgentId`].
    UnknownAgent(AgentId),
    /// Agent label cannot be empty or whitespace-only.
    EmptyLabel,
    /// Spawned child would exceed the configured `max_depth`.
    MaxDepthExceeded { parent: AgentId, parent_depth: u16, max_depth: u16 },
    /// Archived or paused parent cannot spawn new child agents.
    ParentNotSpawnable { parent: AgentId, status: AgentStatus, archived: bool },
    /// Ephemeral agents cannot own a local `codeBranch` override (`Branch` requires `Persistent`).
    CodeBranchRequiresPersistent(AgentId),
    /// Agent provider is locked for its lifetime and cannot be changed in place.
    ProviderLocked { agent: AgentId, locked: AgentProfileName, requested: AgentProfileName },
    /// Attempted to restore an agent that is not archived.
    NotArchived(AgentId),
    /// Attempted to act on an archived agent where an active agent is required.
    AgentArchived(AgentId),
}

impl fmt::Display for RosterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAgent(id) => write!(f, "unknown colony agent {id}"),
            Self::EmptyLabel => f.write_str("agent label must not be empty"),
            Self::MaxDepthExceeded { parent, parent_depth, max_depth } => write!(
                f,
                "cannot spawn child under {parent}: depth {} exceeds max_depth {max_depth}",
                parent_depth.saturating_add(1)
            ),
            Self::ParentNotSpawnable { parent, status, archived } => {
                if *archived {
                    write!(f, "cannot spawn child under archived agent {parent}")
                } else {
                    write!(f, "cannot spawn child under agent {parent} in status {status:?}")
                }
            }
            Self::CodeBranchRequiresPersistent(id) => {
                write!(f, "agent {id} is ephemeral; promote via `Keep` before opening a code branch")
            }
            Self::ProviderLocked { agent, locked, requested } => {
                write!(f, "agent {agent} provider is locked to `{locked}` and cannot switch to `{requested}`")
            }
            Self::NotArchived(id) => write!(f, "agent {id} is not archived"),
            Self::AgentArchived(id) => write!(f, "agent {id} is archived"),
        }
    }
}

/// Normalizes the lightweight `bloomery.agent.default` stub onto `DefaultAgent::NAME`.
fn normalize_archetype(archetype: KindName) -> KindName {
    if archetype == aethereal_bloomery_agent::DefaultAgent::NAME {
        DefaultAgent::NAME
    } else {
        archetype
    }
}

/// Thin durable Desk/session metadata table keyed by [`AgentId`] with hierarchy derived from [`ActorPath`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.roster")]
pub struct AgentRoster {
    supervisor: ActorPath,
    next_id: u32,
    max_depth: u16,
    ephemeral_policy: EphemeralArchivePolicy,
    selected: SelectedAgent,
    agents: BTreeMap<AgentId, AgentRecord>,
}

impl Default for AgentRoster {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_SPAWN_DEPTH, EphemeralArchivePolicy::default())
    }
}

impl AgentRoster {
    /// Creates an empty [`AgentRoster`] with `max_depth` and `ephemeral_policy`.
    #[must_use]
    pub fn new(max_depth: u16, ephemeral_policy: EphemeralArchivePolicy) -> Self {
        Self::with_supervisor(DEFAULT_SUPERVISOR_PATH, max_depth, ephemeral_policy)
    }

    /// Creates an empty [`AgentRoster`] rooted beneath `supervisor`.
    #[must_use]
    pub fn with_supervisor(supervisor: ActorPath, max_depth: u16, ephemeral_policy: EphemeralArchivePolicy) -> Self {
        Self {
            supervisor,
            next_id: 1,
            max_depth,
            ephemeral_policy,
            selected: SelectedAgent::None,
            agents: BTreeMap::new(),
        }
    }

    /// Supervising bridge logical [`ActorPath`].
    #[must_use]
    pub const fn supervisor(&self) -> &ActorPath {
        &self.supervisor
    }

    /// Maximum child depth permitted under root agents.
    #[must_use]
    pub const fn max_depth(&self) -> u16 {
        self.max_depth
    }

    /// Updates the maximum child depth permitted for future spawns.
    pub fn set_max_depth(&mut self, max_depth: u16) {
        self.max_depth = max_depth;
    }

    /// Current ephemeral auto-archive policy.
    #[must_use]
    pub const fn ephemeral_policy(&self) -> EphemeralArchivePolicy {
        self.ephemeral_policy
    }

    /// Updates the ephemeral auto-archive policy.
    pub fn set_ephemeral_policy(&mut self, policy: EphemeralArchivePolicy) {
        self.ephemeral_policy = policy;
    }

    /// Currently selected agent holding any `Done` ephemeral timer, if any.
    #[must_use]
    pub const fn selected(&self) -> Option<AgentId> {
        self.selected.agent_id()
    }

    /// Looks up an agent by [`AgentId`].
    #[must_use]
    pub fn get(&self, id: AgentId) -> Option<&AgentRecord> {
        self.agents.get(&id)
    }

    /// Mutably looks up an agent by [`AgentId`].
    #[must_use]
    pub fn get_mut(&mut self, id: AgentId) -> Option<&mut AgentRecord> {
        self.agents.get_mut(&id)
    }

    /// Iterates over all agents in deterministic [`AgentId`] order.
    pub fn iter(&self) -> impl Iterator<Item = &AgentRecord> {
        self.agents.values()
    }

    /// Finds the [`AgentId`] whose logical [`ActorPath`] matches `actor_path` (ignoring any generation segment).
    #[must_use]
    pub fn find_by_actor_path(&self, actor_path: &ActorPath) -> Option<AgentId> {
        let logical = logical_actor_path(actor_path);
        self.agents.values().find(|record| record.actor_path == logical).map(|record| record.agent_id)
    }

    /// Finds the [`AgentId`] bound to durable ACP `session`.
    #[must_use]
    pub fn find_by_session(&self, session: &SessionId) -> Option<AgentId> {
        self.agents.values().find(|record| record.session.matches(session)).map(|record| record.agent_id)
    }

    /// Derives the direct supervising parent logical [`ActorPath`] from `agent_id`'s [`ActorPath`], returning `None`
    /// for root agents directly beneath [`Self::supervisor`].
    #[must_use]
    pub fn parent_path_of(&self, agent_id: AgentId) -> Option<ActorPath> {
        let record = self.agents.get(&agent_id)?;
        let parent = record.actor_path.parent()?;
        if parent == self.supervisor {
            None
        } else {
            Some(parent)
        }
    }

    /// Returns the direct supervising parent [`AgentId`] from `agent_id`'s recorded parent or [`ActorPath`].
    #[must_use]
    pub fn parent_id_of(&self, agent_id: AgentId) -> Option<AgentId> {
        let record = self.agents.get(&agent_id)?;
        if let AgentParent::ChildOf(parent) = record.parent {
            return Some(parent);
        }
        let parent_path = self.parent_path_of(agent_id)?;
        self.find_by_actor_path(&parent_path)
    }

    /// Derives the supervision tree depth (`0` for root agents) directly from `agent_id`'s [`ActorPath`].
    #[must_use]
    pub fn depth_of(&self, agent_id: AgentId) -> u16 {
        let Some(record) = self.agents.get(&agent_id) else {
            return 0;
        };
        let root_segments = self.supervisor.segments().count().saturating_add(1);
        let depth = record.actor_path.segments().count().saturating_sub(root_segments);
        u16::try_from(depth).unwrap_or(u16::MAX)
    }

    /// Returns direct child [`AgentId`]s of `parent_id` derived from [`ActorPath::parent`].
    #[must_use]
    pub fn children_of(&self, parent_id: AgentId) -> Vec<AgentId> {
        let Some(parent_path) = self.agents.get(&parent_id).map(|record| record.actor_path.clone()) else {
            return Vec::new();
        };
        self.agents
            .values()
            .filter(|record| record.actor_path.parent().as_ref() == Some(&parent_path))
            .map(|record| record.agent_id)
            .collect()
    }

    /// Allocates and registers a top-level (depth `0`) root agent.
    pub fn spawn_root(&mut self, spec: RootAgentSpec) -> Result<AgentId, RosterError> {
        if spec.label.as_str().trim().is_empty() {
            return Err(RosterError::EmptyLabel);
        }
        let agent_id = self.alloc_id();
        if spec.lifetime == AgentLifetime::Ephemeral && matches!(spec.code_source, CodeSource::Branch(_)) {
            return Err(RosterError::CodeBranchRequiresPersistent(agent_id));
        }

        let archetype = normalize_archetype(spec.archetype);
        let actor_path = colony_agent_path(&self.supervisor, archetype.clone(), u64::from(agent_id.raw()));
        let record = AgentRecord {
            agent_id,
            actor_path,
            archetype,
            label: spec.label,
            lifetime: spec.lifetime,
            status: AgentStatus::Resting,
            status_detail: Str::empty(),
            pause_hold: PauseHold::Released,
            archive_state: ArchiveState::Active,
            provider: spec.provider,
            model: spec.model,
            effort: spec.effort,
            app_branch: HeadRef::DeskAgent(agent_id),
            code_source: spec.code_source,
            last_known_good_wasm: KnownGoodWasm::None,
            ephemeral_timer: EphemeralTimerState::Inactive,
            session: CortexSession::Unbound,
            parent: AgentParent::Root,
            origin: AgentOrigin::Roster,
        };
        self.agents.insert(agent_id, record);
        Ok(agent_id)
    }

    /// Registers or refreshes a durable Desk agent preserving its exact [`AgentId`], branch, config, and active
    /// [`SessionId`], advancing `next_id` past `spec.agent_id` so locally allocated IDs never collide.
    pub fn sync_desk_agent(&mut self, spec: DeskAgentSpec) {
        self.next_id = self.next_id.max(spec.agent_id.raw().saturating_add(1));
        let label = if spec.label.as_str().trim().is_empty() {
            if spec.agent_id == AgentId::MAIN {
                Str::from_static("Main")
            } else {
                text!("Agent {}", spec.agent_id.raw())
            }
        } else {
            spec.label
        };

        for record in self.agents.values_mut() {
            if record.agent_id != spec.agent_id && record.session.matches(&spec.session) {
                record.session = CortexSession::Unbound;
            }
        }

        if let Some(existing) = self.agents.get_mut(&spec.agent_id) {
            existing.label = label;
            existing.provider = spec.provider;
            existing.model = spec.model;
            existing.effort = spec.effort;
            existing.app_branch = spec.app_branch;
            existing.session = CortexSession::Bound(spec.session);
            return;
        }

        let archetype = DefaultAgent::NAME;
        let actor_path = colony_agent_path(&self.supervisor, archetype.clone(), u64::from(spec.agent_id.raw()));
        let record = AgentRecord {
            agent_id: spec.agent_id,
            actor_path,
            archetype,
            label,
            lifetime: AgentLifetime::Persistent,
            status: AgentStatus::Resting,
            status_detail: Str::empty(),
            pause_hold: PauseHold::Released,
            archive_state: ArchiveState::Active,
            provider: spec.provider,
            model: spec.model,
            effort: spec.effort,
            app_branch: spec.app_branch,
            code_source: CodeSource::Inherit,
            last_known_good_wasm: KnownGoodWasm::None,
            ephemeral_timer: EphemeralTimerState::Inactive,
            session: CortexSession::Bound(spec.session),
            parent: AgentParent::Root,
            origin: AgentOrigin::Roster,
        };
        self.agents.insert(spec.agent_id, record);
    }

    /// Rotates a durable Desk agent onto a new generation [`SessionId`], branch, and provider/model/effort config.
    pub fn sync_desk_generation(
        &mut self,
        agent_id: AgentId,
        session: SessionId,
        app_branch: HeadRef,
        provider: AgentProfileName,
        model: ModelSelection,
        effort: EffortSelection,
    ) {
        self.next_id = self.next_id.max(agent_id.raw().saturating_add(1));
        for record in self.agents.values_mut() {
            if record.agent_id != agent_id && record.session.matches(&session) {
                record.session = CortexSession::Unbound;
            }
        }
        if let Some(existing) = self.agents.get_mut(&agent_id) {
            existing.app_branch = app_branch;
            existing.provider = provider;
            existing.model = model;
            existing.effort = effort;
            existing.session = CortexSession::Bound(session);
            if existing.is_active() && matches!(existing.status, AgentStatus::Thinking | AgentStatus::Error) {
                existing.status = AgentStatus::Resting;
                existing.status_detail = Str::empty();
            }
            return;
        }
        self.sync_desk_agent(DeskAgentSpec {
            agent_id,
            label: Str::empty(),
            provider,
            model,
            effort,
            app_branch,
            session,
        });
    }

    /// Updates a durable Desk agent's provider, model, and effort metadata in place.
    pub fn sync_desk_config(
        &mut self,
        agent_id: AgentId,
        provider: AgentProfileName,
        model: ModelSelection,
        effort: EffortSelection,
    ) -> bool {
        let Some(existing) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        existing.provider = provider;
        existing.model = model;
        existing.effort = effort;
        true
    }

    /// Allocates and registers a child agent under `parent`, inheriting `parent`'s locked provider, model, and effort.
    pub fn spawn_child(&mut self, parent: AgentId, spec: SpawnAgentSpec) -> Result<AgentId, RosterError> {
        if spec.label.as_str().trim().is_empty() {
            return Err(RosterError::EmptyLabel);
        }

        let (parent_path, parent_depth, parent_status, parent_paused, parent_archived, provider, model, effort) = {
            let Some(record) = self.agents.get(&parent) else {
                return Err(RosterError::UnknownAgent(parent));
            };
            (
                record.actor_path.clone(),
                self.depth_of(parent),
                record.status,
                record.is_paused(),
                record.is_archived(),
                record.provider.clone(),
                record.model.clone(),
                record.effort,
            )
        };

        if parent_archived || parent_paused {
            return Err(RosterError::ParentNotSpawnable { parent, status: parent_status, archived: parent_archived });
        }
        if parent_depth >= self.max_depth {
            return Err(RosterError::MaxDepthExceeded { parent, parent_depth, max_depth: self.max_depth });
        }

        let child_id = self.alloc_id();
        let archetype = normalize_archetype(spec.archetype);
        let actor_path = colony_agent_path(&parent_path, archetype.clone(), u64::from(child_id.raw()));
        let child = AgentRecord {
            agent_id: child_id,
            actor_path,
            archetype,
            label: spec.label,
            lifetime: spec.lifetime,
            status: AgentStatus::Resting,
            status_detail: Str::empty(),
            pause_hold: PauseHold::Released,
            archive_state: ArchiveState::Active,
            provider,
            model,
            effort,
            app_branch: HeadRef::DeskAgent(child_id),
            code_source: CodeSource::Inherit,
            last_known_good_wasm: KnownGoodWasm::None,
            ephemeral_timer: EphemeralTimerState::Inactive,
            session: CortexSession::Unbound,
            parent: AgentParent::ChildOf(parent),
            origin: AgentOrigin::Roster,
        };

        self.agents.insert(child_id, child);
        Ok(child_id)
    }

    /// Registers a dynamically spawned WASM sub-actor beneath `parent` at its exact logical `actor_path`.
    pub fn register_dynamic_child(
        &mut self,
        parent: AgentId,
        actor_path: ActorPath,
        archetype: KindName,
        label: Str,
        min_next_id: u32,
    ) -> Result<AgentId, RosterError> {
        let Some(parent_record) = self.agents.get(&parent) else {
            return Err(RosterError::UnknownAgent(parent));
        };
        let provider = parent_record.provider.clone();
        let model = parent_record.model.clone();
        let effort = parent_record.effort;

        self.next_id = self.next_id.max(min_next_id);
        let child_id = self.alloc_id();
        let logical = logical_actor_path(&actor_path);
        let archetype = normalize_archetype(archetype);
        let display_label = if label.as_str().trim().is_empty() {
            Str::copy_str(archetype.as_str())
        } else {
            label
        };

        let child = AgentRecord {
            agent_id: child_id,
            actor_path: logical,
            archetype,
            label: display_label,
            lifetime: AgentLifetime::Ephemeral,
            status: AgentStatus::Resting,
            status_detail: Str::empty(),
            pause_hold: PauseHold::Released,
            archive_state: ArchiveState::Active,
            provider,
            model,
            effort,
            app_branch: HeadRef::DeskAgent(child_id),
            code_source: CodeSource::Inherit,
            last_known_good_wasm: KnownGoodWasm::None,
            ephemeral_timer: EphemeralTimerState::Inactive,
            session: CortexSession::Unbound,
            parent: AgentParent::ChildOf(parent),
            origin: AgentOrigin::DynamicChild,
        };

        self.agents.insert(child_id, child);
        Ok(child_id)
    }

    /// Removes a terminated dynamically spawned WASM child (and any dynamic descendants) from [`AgentRoster`].
    pub fn remove_dynamic_child(&mut self, agent_id: AgentId) -> Vec<AgentId> {
        if !self.agents.get(&agent_id).is_some_and(AgentRecord::is_dynamic_child) {
            return Vec::new();
        }
        let mut stack = vec![agent_id];
        let mut removed = Vec::new();
        while let Some(id) = stack.pop() {
            if !self.agents.get(&id).is_some_and(AgentRecord::is_dynamic_child) {
                continue;
            }
            for child in self.children_of(id) {
                stack.push(child);
            }
            self.agents.remove(&id);
            if self.selected == SelectedAgent::Selected(id) {
                self.selected = SelectedAgent::None;
            }
            removed.push(id);
        }
        removed
    }

    /// Renames an agent's human-readable label without changing its [`AgentId`] or [`ActorPath`].
    pub fn rename(&mut self, agent_id: AgentId, label: Str) -> Result<(), RosterError> {
        if label.as_str().trim().is_empty() {
            return Err(RosterError::EmptyLabel);
        }
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        record.label = label;
        Ok(())
    }

    /// Updates model and/or reasoning effort within an agent's locked provider, refusing any provider change.
    pub fn update_model_and_effort(
        &mut self,
        agent_id: AgentId,
        expected_provider: &ProviderConstraint,
        model: ModelUpdate,
        effort: EffortUpdate,
    ) -> Result<(), RosterError> {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        if let ProviderConstraint::Expect(requested) = expected_provider {
            if *requested != record.provider {
                return Err(RosterError::ProviderLocked {
                    agent: agent_id,
                    locked: record.provider.clone(),
                    requested: requested.clone(),
                });
            }
        }
        if let ModelUpdate::Set(new_model) = model {
            record.model = ModelSelection::Explicit(new_model);
        }
        if let EffortUpdate::Set(new_effort) = effort {
            record.effort = EffortSelection::Explicit(new_effort);
        }
        Ok(())
    }

    /// Records the live logical [`ActorPath`] for `agent_id` (stripping any ADR-0076 generation segment).
    pub fn bind_actor(&mut self, agent_id: AgentId, actor_path: ActorPath) -> Result<(), RosterError> {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        record.actor_path = logical_actor_path(&actor_path);
        Ok(())
    }

    /// Associates durable ACP `session` with `agent_id`.
    pub fn bind_session(&mut self, agent_id: AgentId, session: SessionId) -> Result<(), RosterError> {
        for record in self.agents.values_mut() {
            if record.session.matches(&session) {
                record.session = CortexSession::Unbound;
            }
        }
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        record.session = CortexSession::Bound(session);
        Ok(())
    }

    /// Records the status `agent_id` reports of itself, starting or cancelling its ephemeral auto-archive timer as
    /// needed.
    ///
    /// An agent held paused stays so until [`Self::resume_subtree`] or [`Self::wake_agent`] releases it: what it
    /// reports of work it did before the pause reached it is dropped, unless it is `Paused` or `Done`.
    ///
    /// Returns `Some(deadline_millis)` when an unselected ephemeral agent newly enters `Done` under a timed policy.
    pub fn report_status(
        &mut self,
        agent_id: AgentId,
        status: AgentStatus,
        detail: Str,
        now_millis: u64,
    ) -> Result<Option<u64>, RosterError> {
        let is_selected = self.selected == SelectedAgent::Selected(agent_id);
        let policy = self.ephemeral_policy;
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        if record.is_archived() {
            return Err(RosterError::AgentArchived(agent_id));
        }

        // The agent's report and its pause cross in the mail, so a report made before the pause can arrive after it.
        let is_held = record.is_held();
        let is_at_rest = matches!(status, AgentStatus::Paused | AgentStatus::Done);
        if is_held && !is_at_rest {
            return Ok(None);
        }

        record.status = status;
        record.status_detail = detail;

        if record.lifetime == AgentLifetime::Ephemeral && status == AgentStatus::Done {
            match policy {
                EphemeralArchivePolicy::Manual => {
                    record.ephemeral_timer = EphemeralTimerState::Inactive;
                    return Ok(None);
                }
                EphemeralArchivePolicy::AfterSeconds(seconds) => {
                    if is_selected {
                        record.ephemeral_timer = EphemeralTimerState::HeldBySelection;
                        return Ok(None);
                    }
                    let deadline_millis = now_millis.saturating_add(seconds.saturating_mul(1_000));
                    record.ephemeral_timer = EphemeralTimerState::Counting { deadline_millis };
                    return Ok(Some(deadline_millis));
                }
            }
        }

        record.ephemeral_timer = EphemeralTimerState::Inactive;
        Ok(None)
    }

    /// Marks an active, non-paused agent as [`AgentStatus::Thinking`] when an LLM turn starts.
    ///
    /// Returns `true` when the agent's recorded status, detail, or ephemeral timer changed.
    pub fn mark_turn_started(&mut self, agent_id: AgentId) -> bool {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        if record.is_archived() || record.is_paused() {
            return false;
        }
        let changed = record.status != AgentStatus::Thinking
            || !record.status_detail.is_empty()
            || record.ephemeral_timer != EphemeralTimerState::Inactive;
        record.status = AgentStatus::Thinking;
        record.status_detail = Str::empty();
        record.ephemeral_timer = EphemeralTimerState::Inactive;
        changed
    }

    /// Settles an active agent's status after a journaled turn completes or faults, preserving `Paused`, archived
    /// state, and explicit `Done` transitions when settling back to `Resting`.
    ///
    /// Returns `true` when the agent's recorded status or detail changed.
    pub fn finish_turn(&mut self, agent_id: AgentId, status: AgentStatus, detail: Str) -> bool {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        if record.is_archived() || record.is_paused() {
            return false;
        }
        if status == AgentStatus::Resting && record.status == AgentStatus::Done {
            return false;
        }
        let changed = record.status != status || record.status_detail != detail;
        record.status = status;
        record.status_detail = detail;
        changed
    }

    /// Clears [`AgentStatus::Thinking`] back to [`AgentStatus::Resting`] on cancellation, interruption, or hibernation
    /// without overwriting `Paused`, `Error`, `Done`, or other non-thinking states.
    ///
    /// Returns `true` when the agent transitioned out of [`AgentStatus::Thinking`].
    pub fn clear_thinking(&mut self, agent_id: AgentId) -> bool {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        if record.is_archived() || record.status != AgentStatus::Thinking {
            return false;
        }
        record.status = AgentStatus::Resting;
        record.status_detail = Str::empty();
        true
    }

    /// Updates the currently selected agent, resetting and holding any `Done` ephemeral countdown while selected and
    /// restarting a fresh countdown when deselected.
    ///
    /// Returns `Some((deselected_id, deadline_millis))` if deselecting an ephemeral `Done` agent started a new timer.
    pub fn select_agent(&mut self, next: SelectedAgent, now_millis: u64) -> Option<(AgentId, u64)> {
        let previous = self.selected;
        if previous == next {
            return None;
        }
        self.selected = next;

        if let SelectedAgent::Selected(id) = next {
            if let Some(record) = self.agents.get_mut(&id) {
                if record.is_active()
                    && record.lifetime == AgentLifetime::Ephemeral
                    && record.status == AgentStatus::Done
                {
                    record.ephemeral_timer = EphemeralTimerState::HeldBySelection;
                }
            }
        }

        if let SelectedAgent::Selected(prev_id) = previous {
            if let EphemeralArchivePolicy::AfterSeconds(seconds) = self.ephemeral_policy {
                if let Some(record) = self.agents.get_mut(&prev_id) {
                    if record.is_active()
                        && record.lifetime == AgentLifetime::Ephemeral
                        && record.status == AgentStatus::Done
                    {
                        let deadline_millis = now_millis.saturating_add(seconds.saturating_mul(1_000));
                        record.ephemeral_timer = EphemeralTimerState::Counting { deadline_millis };
                        return Some((prev_id, deadline_millis));
                    }
                }
            }
        }

        None
    }

    /// Promotes an ephemeral agent to [`AgentLifetime::Persistent`] (`Keep`), cancelling its auto-archive timer.
    pub fn keep_agent(&mut self, agent_id: AgentId) -> Result<(), RosterError> {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        record.lifetime = AgentLifetime::Persistent;
        record.ephemeral_timer = EphemeralTimerState::Inactive;
        Ok(())
    }

    /// Archives any unselected `Done` ephemeral agents whose countdown expired at or before `now_millis`.
    pub fn sweep_ephemeral_archives(&mut self, now_millis: u64) -> Vec<AgentId> {
        let expired: Vec<AgentId> = self
            .agents
            .values()
            .filter(|record| {
                record.is_active()
                    && record.lifetime == AgentLifetime::Ephemeral
                    && record.status == AgentStatus::Done
                    && self.selected != SelectedAgent::Selected(record.agent_id)
                    && matches!(
                        record.ephemeral_timer,
                        EphemeralTimerState::Counting { deadline_millis } if deadline_millis <= now_millis
                    )
            })
            .map(|record| record.agent_id)
            .collect();

        let mut archived = Vec::new();
        for id in expired {
            if let Ok(ids) = self.archive_subtree(id) {
                archived.extend(ids);
            }
        }
        archived
    }

    /// Returns `root` and all active descendants whose [`ActorPath`] lies beneath `root`'s path.
    pub fn active_subtree(&self, root: AgentId) -> Result<Vec<AgentId>, RosterError> {
        let Some(root_record) = self.agents.get(&root) else {
            return Err(RosterError::UnknownAgent(root));
        };
        let root_path = root_record.actor_path.clone();
        Ok(self
            .agents
            .values()
            .filter(|record| {
                record.is_active() && (record.agent_id == root || record.actor_path.is_beneath(&root_path))
            })
            .map(|record| record.agent_id)
            .collect())
    }

    /// Pauses `root` and all active descendants derived from [`ActorPath::is_beneath`].
    pub fn pause_subtree(&mut self, root: AgentId, reason: Str) -> Result<Vec<AgentId>, RosterError> {
        let targets = self.active_subtree(root)?;
        for &id in &targets {
            if let Some(record) = self.agents.get_mut(&id) {
                record.pause_hold = PauseHold::Held;
                record.status = AgentStatus::Paused;
                record.status_detail = reason.clone();
                record.ephemeral_timer = EphemeralTimerState::Inactive;
            }
        }
        Ok(targets)
    }

    /// Resumes `root` and all paused descendants derived from [`ActorPath::is_beneath`].
    pub fn resume_subtree(&mut self, root: AgentId) -> Result<Vec<AgentId>, RosterError> {
        let targets = self.active_subtree(root)?;
        let mut resumed = Vec::new();
        for id in targets {
            if let Some(record) = self.agents.get_mut(&id) {
                if record.is_paused() {
                    record.pause_hold = PauseHold::Released;
                    record.status = AgentStatus::Resting;
                    record.status_detail = Str::empty();
                    resumed.push(id);
                }
            }
        }
        Ok(resumed)
    }

    /// Resumes `agent_id` alone when it is paused, leaving its descendants as they are, and returns it as the one to
    /// wake.
    pub fn wake_agent(&mut self, agent_id: AgentId) -> Result<Vec<AgentId>, RosterError> {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        if record.is_paused() {
            record.pause_hold = PauseHold::Released;
            record.status = AgentStatus::Resting;
            record.status_detail = Str::empty();
        }
        Ok(vec![agent_id])
    }

    /// Holds or releases `agent_id` alone as the journal says it was left, when a restarted colony replays it.
    pub fn replay_pause(&mut self, agent_id: AgentId, paused: bool) {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return;
        };
        if record.is_archived() || record.is_held() == paused {
            return;
        }

        (record.pause_hold, record.status) = if paused {
            (PauseHold::Held, AgentStatus::Paused)
        } else {
            (PauseHold::Released, AgentStatus::Resting)
        };
        record.status_detail = Str::empty();
    }

    /// Returns `root` and all active descendants that should receive `StopTurn`, transitioning any currently
    /// [`AgentStatus::Thinking`] agent in the subtree back to [`AgentStatus::Resting`].
    pub fn stop_turn_subtree(&mut self, root: AgentId) -> Result<Vec<AgentId>, RosterError> {
        let targets = self.active_subtree(root)?;
        for &id in &targets {
            self.clear_thinking(id);
        }
        Ok(targets)
    }

    /// Marks `root` and its active descendants archived in metadata (live actor teardown is owned by Aethereal's
    /// native `turn.terminate_child` cascade).
    pub fn archive_subtree(&mut self, root: AgentId) -> Result<Vec<AgentId>, RosterError> {
        let targets = self.active_subtree(root)?;
        for &id in &targets {
            if let Some(record) = self.agents.get_mut(&id) {
                record.archive_state = if id == root {
                    ArchiveState::ArchivedDirectly
                } else {
                    ArchiveState::ArchivedWithParent(root)
                };
                record.pause_hold = PauseHold::Released;
                record.status = AgentStatus::Done;
                record.ephemeral_timer = EphemeralTimerState::Inactive;
            }
            if self.selected == SelectedAgent::Selected(id) {
                self.selected = SelectedAgent::None;
            }
        }
        Ok(targets)
    }

    /// Restores an archived agent as [`AgentLifetime::Persistent`] (`Active`), optionally restoring descendants
    /// archived in the same parent cascade.
    pub fn restore_agent(&mut self, agent_id: AgentId, restore_subtree: bool) -> Result<Vec<AgentId>, RosterError> {
        let Some(root_record) = self.agents.get(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        if root_record.is_active() {
            return Err(RosterError::NotArchived(agent_id));
        }

        let root_path = root_record.actor_path.clone();
        let mut restored = vec![agent_id];
        if restore_subtree {
            for record in self.agents.values() {
                if record.agent_id != agent_id
                    && record.actor_path.is_beneath(&root_path)
                    && record.archive_state == ArchiveState::ArchivedWithParent(agent_id)
                {
                    restored.push(record.agent_id);
                }
            }
        }

        for &id in &restored {
            if let Some(record) = self.agents.get_mut(&id) {
                record.archive_state = ArchiveState::Active;
                record.lifetime = AgentLifetime::Persistent;
                record.status = AgentStatus::Resting;
                record.status_detail = Str::empty();
                record.ephemeral_timer = EphemeralTimerState::Inactive;
            }
        }
        Ok(restored)
    }

    fn alloc_id(&mut self) -> AgentId {
        let id = AgentId::new(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }
}

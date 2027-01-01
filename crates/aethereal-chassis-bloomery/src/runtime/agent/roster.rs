//! Typed `AgentId` supervision tree, lifetime and ephemeral auto-archive timers, provider locking, and subtree
//! cascades (Bloomery ADR-0005 §2.5, §2.7).

use aethereal_bloomery_acp::ThoughtLevel;
use aethereal_bloomery_agent::{AgentLifetime, AgentStatus, CodeSource, SpawnAgentSpec};
use aethereal_bloomery_agents::DefaultAgent;
use aethereal_bloomery_journal::{AgentId, Blob, HeadRef, Ref};
use aethereal_bloomery_llm::{AgentProfileName, ModelId, SessionId};
use aethereal_data::{ActorPath, Kind, KindName, Plain, Str, text};
use core::fmt;
use std::collections::{BTreeMap, BTreeSet};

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

/// Supervision-tree lineage of one agent in [`AgentRoster`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.agent_lineage")]
pub enum AgentLineage {
    /// Top-level root agent at depth `0` with no supervising parent.
    #[default]
    Root,
    /// Child agent spawned directly under `parent`.
    Child { parent: AgentId },
}

impl AgentLineage {
    /// Direct supervising parent identifier when [`Self::Child`].
    #[must_use]
    pub const fn parent_id(self) -> Option<AgentId> {
        match self {
            Self::Root => None,
            Self::Child { parent } => Some(parent),
        }
    }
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

    /// Root ancestor of the archive cascade when [`Self::ArchivedWithParent`].
    #[must_use]
    pub const fn archived_with_parent(self) -> Option<AgentId> {
        match self {
            Self::Active | Self::ArchivedDirectly => None,
            Self::ArchivedWithParent(parent) => Some(parent),
        }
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
    /// Use a specific reasoning effort level within the locked provider.
    Explicit(ThoughtLevel),
}

impl EffortSelection {
    /// Explicit reasoning effort level when [`Self::Explicit`].
    #[must_use]
    pub const fn effort(self) -> Option<ThoughtLevel> {
        match self {
            Self::ProviderDefault => None,
            Self::Explicit(effort) => Some(effort),
        }
    }
}

/// Last-known-good compiled `.wasm` blob retained for rollback across self-edit compile failures.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.known_good_wasm")]
pub enum KnownGoodWasm {
    /// No verified `.wasm` build has been recorded yet for this agent.
    #[default]
    None,
    /// Last verified `.wasm` blob safe to retain on compile failure.
    Verified(Ref<Blob>),
}

impl KnownGoodWasm {
    /// Verified `.wasm` blob reference when [`Self::Verified`].
    #[must_use]
    pub const fn blob(self) -> Option<Ref<Blob>> {
        match self {
            Self::None => None,
            Self::Verified(blob) => Some(blob),
        }
    }
}

/// Binding between an agent record and its durable ACP cortex [`SessionId`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.cortex_session")]
pub enum CortexSession {
    /// No durable ACP session is attached to this agent yet.
    #[default]
    Detached,
    /// Attached to this durable ACP [`SessionId`].
    Attached(SessionId),
}

impl CortexSession {
    /// Attached ACP [`SessionId`] when [`Self::Attached`].
    #[must_use]
    pub const fn session_id(&self) -> Option<&SessionId> {
        match self {
            Self::Detached => None,
            Self::Attached(session) => Some(session),
        }
    }

    /// Returns `true` when attached to `session`.
    #[must_use]
    pub fn matches(&self, session: &SessionId) -> bool {
        matches!(self, Self::Attached(attached) if attached == session)
    }
}

/// Binding between an agent record and its live registered [`ActorPath`] on `AgentBus`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.bound_actor_path")]
pub enum BoundActorPath {
    /// No live actor path is currently bound to this agent.
    #[default]
    Unbound,
    /// Bound to this live registered [`ActorPath`].
    Bound(ActorPath),
}

impl BoundActorPath {
    /// Bound [`ActorPath`] when [`Self::Bound`].
    #[must_use]
    pub const fn actor_path(&self) -> Option<&ActorPath> {
        match self {
            Self::Unbound => None,
            Self::Bound(path) => Some(path),
        }
    }

    /// Returns `true` when bound to a live actor path.
    #[must_use]
    pub const fn is_bound(&self) -> bool {
        matches!(self, Self::Bound(_))
    }

    /// Returns `true` when bound to `path`.
    #[must_use]
    pub fn matches(&self, path: &ActorPath) -> bool {
        matches!(self, Self::Bound(bound) if bound == path)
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

/// Durable supervision-tree record for one agent in the colony (Bloomery ADR-0005 §2.5–2.7).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.agent_record")]
pub struct AgentRecord {
    /// Stable typed identifier used for all routing, tool calls, and supervision.
    pub agent_id: AgentId,
    /// Supervision-tree lineage (`Root` or `Child { parent }`).
    pub lineage: AgentLineage,
    /// Direct child agents spawned under this agent in creation order.
    pub children: Vec<AgentId>,
    /// Supervision tree depth (`0` for root agents, `parent.depth + 1` for children).
    pub depth: u16,
    /// Qualified Aethereal actor kind name of this agent's archetype.
    pub archetype: KindName,
    /// Mutable human-readable display label.
    pub label: Str,
    /// Persistent or ephemeral lifetime policy.
    pub lifetime: AgentLifetime,
    /// Live execution status.
    pub status: AgentStatus,
    /// Short optional status detail or error diagnostic.
    pub status_detail: Str,
    /// Archival state (`Active`, `ArchivedDirectly`, or `ArchivedWithParent(root)`).
    pub archive_state: ArchiveState,
    /// LLM provider profile locked at creation (cannot be changed after spawn).
    pub provider: AgentProfileName,
    /// Mutable model choice within the locked `provider`.
    pub model: ModelSelection,
    /// Mutable reasoning effort within the locked `provider`.
    pub effort: EffortSelection,
    /// Isolated application working branch (`OwnedBranch`, Bloomery ADR-0001).
    pub app_branch: HeadRef,
    /// Local `#[agent]` Rust code source (`Branch` permitted strictly on `Persistent` agents).
    pub code_source: CodeSource,
    /// Last-known-good compiled `.wasm` blob retained across self-edit compile failures.
    pub last_known_good_wasm: KnownGoodWasm,
    /// Ephemeral auto-archive countdown state.
    pub ephemeral_timer: EphemeralTimerState,
    /// Linked durable ACP session binding.
    pub session: CortexSession,
    /// Bound live actor path registered on `AgentBus`.
    pub actor_path: BoundActorPath,
}

impl AgentRecord {
    /// Locked LLM provider profile bound at creation.
    #[must_use]
    pub const fn provider(&self) -> &AgentProfileName {
        &self.provider
    }

    /// Whether this agent is live (not archived).
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.archive_state.is_active()
    }

    /// Whether this agent is archived (directly or as part of a parent cascade).
    #[must_use]
    pub const fn is_archived(&self) -> bool {
        self.archive_state.is_archived()
    }
}

/// Why a supervision-tree mutation on [`AgentRoster`] was refused.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.roster_error")]
pub enum RosterError {
    /// No agent exists with this [`AgentId`].
    UnknownAgent(AgentId),
    /// The label supplied for creation or rename is empty.
    EmptyLabel,
    /// Spawning a child under `parent` would exceed `max_depth`.
    MaxDepthExceeded { parent: AgentId, depth: u16, max_depth: u16 },
    /// An archived or paused parent cannot spawn new children.
    ParentUnavailable { parent: AgentId, reason: Str },
    /// Ephemeral agents strictly inherit code branches and cannot own a local `codeBranch`.
    EphemeralCodeBranchForbidden { agent: AgentId },
    /// Attempting to change an agent's locked LLM provider after creation is forbidden.
    ProviderLocked { agent: AgentId, locked: AgentProfileName, requested: AgentProfileName },
}

impl fmt::Display for RosterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAgent(id) => write!(f, "unknown agent {id}"),
            Self::EmptyLabel => f.write_str("agent label must not be empty"),
            Self::MaxDepthExceeded { parent, depth, max_depth } => {
                write!(f, "spawning under {parent} at depth {depth} exceeds max_depth {max_depth}")
            }
            Self::ParentUnavailable { parent, reason } => {
                write!(f, "parent agent {parent} cannot spawn children: {reason}")
            }
            Self::EphemeralCodeBranchForbidden { agent } => {
                write!(f, "ephemeral agent {agent} cannot own a codeBranch")
            }
            Self::ProviderLocked { agent, locked, requested } => {
                write!(f, "agent {agent} provider is locked to `{locked}` and cannot switch to `{requested}`")
            }
        }
    }
}

/// Authoritative colony supervision tree managing all agents, lifetimes, timers, and subtree cascades.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.roster")]
pub struct AgentRoster {
    agents: BTreeMap<AgentId, AgentRecord>,
    next_id: AgentId,
    max_depth: u16,
    ephemeral_policy: EphemeralArchivePolicy,
    selected: SelectedAgent,
}

impl Default for AgentRoster {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_SPAWN_DEPTH, EphemeralArchivePolicy::default())
    }
}

impl AgentRoster {
    /// Creates an empty supervision tree with `max_depth` and `ephemeral_policy`.
    #[must_use]
    pub const fn new(max_depth: u16, ephemeral_policy: EphemeralArchivePolicy) -> Self {
        Self {
            agents: BTreeMap::new(),
            next_id: AgentId::new(1),
            max_depth,
            ephemeral_policy,
            selected: SelectedAgent::None,
        }
    }

    /// Configured maximum supervision depth for child spawning.
    #[must_use]
    pub const fn max_depth(&self) -> u16 {
        self.max_depth
    }

    /// Currently selected/focused [`AgentId`], if any.
    #[must_use]
    pub const fn selected_agent(&self) -> Option<AgentId> {
        self.selected.agent_id()
    }

    /// Updates the maximum supervision depth for future child spawns.
    pub fn set_max_depth(&mut self, max_depth: u16) {
        self.max_depth = max_depth;
    }

    /// Configured ephemeral auto-archive policy.
    #[must_use]
    pub const fn ephemeral_policy(&self) -> EphemeralArchivePolicy {
        self.ephemeral_policy
    }

    /// Updates the ephemeral auto-archive policy.
    pub fn set_ephemeral_policy(&mut self, policy: EphemeralArchivePolicy) {
        self.ephemeral_policy = policy;
    }

    /// Currently selected/focused agent state.
    #[must_use]
    pub const fn selected(&self) -> SelectedAgent {
        self.selected
    }

    /// Looks up an agent record by its typed [`AgentId`].
    #[must_use]
    pub fn get(&self, id: AgentId) -> Option<&AgentRecord> {
        self.agents.get(&id)
    }

    /// Mutable lookup for internal runtime modules.
    pub fn get_mut(&mut self, id: AgentId) -> Option<&mut AgentRecord> {
        self.agents.get_mut(&id)
    }

    /// Iterates over all agent records in deterministic [`AgentId`] order.
    pub fn iter(&self) -> impl Iterator<Item = &AgentRecord> {
        self.agents.values()
    }

    /// Looks up an agent by its bound live [`ActorPath`].
    #[must_use]
    pub fn find_by_actor_path(&self, actor_path: &ActorPath) -> Option<AgentId> {
        self.agents.values().find(|record| record.actor_path.matches(actor_path)).map(|record| record.agent_id)
    }

    /// Looks up an agent by its bound [`SessionId`].
    #[must_use]
    pub fn find_by_session(&self, session: &SessionId) -> Option<AgentId> {
        self.agents.values().find(|record| record.session.matches(session)).map(|record| record.agent_id)
    }

    /// Registers a new top-level root agent at depth `0`.
    pub fn spawn_root(&mut self, spec: RootAgentSpec) -> Result<AgentId, RosterError> {
        if spec.label.as_str().trim().is_empty() {
            return Err(RosterError::EmptyLabel);
        }

        let agent_id = self.next_id;
        if spec.lifetime == AgentLifetime::Ephemeral && matches!(spec.code_source, CodeSource::Branch(_)) {
            return Err(RosterError::EphemeralCodeBranchForbidden { agent: agent_id });
        }

        self.next_id = agent_id.next();
        let record = AgentRecord {
            agent_id,
            lineage: AgentLineage::Root,
            children: Vec::new(),
            depth: 0,
            archetype: spec.archetype,
            label: spec.label,
            lifetime: spec.lifetime,
            status: AgentStatus::Resting,
            status_detail: Str::empty(),
            archive_state: ArchiveState::Active,
            provider: spec.provider,
            model: spec.model,
            effort: spec.effort,
            app_branch: HeadRef::DeskAgent(agent_id),
            code_source: spec.code_source,
            last_known_good_wasm: KnownGoodWasm::None,
            ephemeral_timer: EphemeralTimerState::Inactive,
            session: CortexSession::Detached,
            actor_path: BoundActorPath::Unbound,
        };
        self.agents.insert(agent_id, record);

        Ok(agent_id)
    }

    /// Spawns a child agent under `parent`, inheriting the parent's locked LLM provider and enforcing `max_depth`.
    pub fn spawn_child(&mut self, parent: AgentId, spec: SpawnAgentSpec) -> Result<AgentId, RosterError> {
        if spec.label.as_str().trim().is_empty() {
            return Err(RosterError::EmptyLabel);
        }

        let Some(parent_record) = self.agents.get(&parent) else {
            return Err(RosterError::UnknownAgent(parent));
        };
        if parent_record.is_archived() {
            return Err(RosterError::ParentUnavailable {
                parent,
                reason: Str::from_static("parent agent is archived"),
            });
        }
        if parent_record.status == AgentStatus::Paused {
            return Err(RosterError::ParentUnavailable { parent, reason: Str::from_static("parent agent is paused") });
        }

        let depth = parent_record.depth.saturating_add(1);
        if depth > self.max_depth {
            return Err(RosterError::MaxDepthExceeded { parent, depth, max_depth: self.max_depth });
        }

        let provider = parent_record.provider.clone();
        let model = parent_record.model.clone();
        let effort = parent_record.effort;
        let agent_id = self.next_id;
        self.next_id = agent_id.next();

        let record = AgentRecord {
            agent_id,
            lineage: AgentLineage::Child { parent },
            children: Vec::new(),
            depth,
            archetype: spec.archetype,
            label: spec.label,
            lifetime: spec.lifetime,
            status: AgentStatus::Resting,
            status_detail: Str::empty(),
            archive_state: ArchiveState::Active,
            provider,
            model,
            effort,
            app_branch: HeadRef::DeskAgent(agent_id),
            code_source: CodeSource::Inherit,
            last_known_good_wasm: KnownGoodWasm::None,
            ephemeral_timer: EphemeralTimerState::Inactive,
            session: CortexSession::Detached,
            actor_path: BoundActorPath::Unbound,
        };
        self.agents.insert(agent_id, record);

        if let Some(parent_mut) = self.agents.get_mut(&parent) {
            parent_mut.children.push(agent_id);
        }

        Ok(agent_id)
    }

    /// Renames `agent_id`'s display label without affecting any internal addressing or routing.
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

    /// Updates mutable `(model, effort)` within `agent_id`'s locked provider. Rejects any provider mismatch.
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
            if requested != &record.provider {
                return Err(RosterError::ProviderLocked {
                    agent: agent_id,
                    locked: record.provider.clone(),
                    requested: requested.clone(),
                });
            }
        }
        if let ModelUpdate::Set(model) = model {
            record.model = ModelSelection::Explicit(model);
        }
        if let EffortUpdate::Set(effort) = effort {
            record.effort = EffortSelection::Explicit(effort);
        }

        Ok(())
    }

    /// Binds `actor_path` to `agent_id`, clearing any stale binding to that path.
    pub fn bind_actor(&mut self, agent_id: AgentId, actor_path: ActorPath) -> Result<(), RosterError> {
        if !self.agents.contains_key(&agent_id) {
            return Err(RosterError::UnknownAgent(agent_id));
        }
        for record in self.agents.values_mut() {
            if record.actor_path.matches(&actor_path) {
                record.actor_path = BoundActorPath::Unbound;
            }
        }
        if let Some(record) = self.agents.get_mut(&agent_id) {
            record.actor_path = BoundActorPath::Bound(actor_path);
        }

        Ok(())
    }

    /// Clears the live actor path binding when `actor_path` terminates.
    pub fn unbind_actor_path(&mut self, actor_path: &ActorPath) -> Option<AgentId> {
        let found = self.find_by_actor_path(actor_path)?;
        if let Some(record) = self.agents.get_mut(&found) {
            record.actor_path = BoundActorPath::Unbound;
        }

        Some(found)
    }

    /// Binds `session` to `agent_id`, clearing any prior agent bound to the same session.
    pub fn bind_session(&mut self, agent_id: AgentId, session: SessionId) -> Result<(), RosterError> {
        if !self.agents.contains_key(&agent_id) {
            return Err(RosterError::UnknownAgent(agent_id));
        }
        for record in self.agents.values_mut() {
            if record.session.matches(&session) {
                record.session = CortexSession::Detached;
            }
        }
        if let Some(record) = self.agents.get_mut(&agent_id) {
            record.session = CortexSession::Attached(session);
        }

        Ok(())
    }

    /// Updates `agent_id`'s execution status, starting or cancelling its ephemeral auto-archive timer as needed.
    ///
    /// Returns the new archive deadline in milliseconds when a countdown begins.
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

        record.status = status;
        record.status_detail = detail;
        if record.is_archived() || record.lifetime != AgentLifetime::Ephemeral {
            record.ephemeral_timer = EphemeralTimerState::Inactive;
            return Ok(None);
        }

        if status != AgentStatus::Done {
            record.ephemeral_timer = EphemeralTimerState::Inactive;
            return Ok(None);
        }

        if is_selected {
            record.ephemeral_timer = EphemeralTimerState::HeldBySelection;
            return Ok(None);
        }

        let deadline = start_countdown(policy, now_millis);
        record.ephemeral_timer = match deadline {
            Some(deadline_millis) => EphemeralTimerState::Counting { deadline_millis },
            None => EphemeralTimerState::Inactive,
        };

        Ok(deadline)
    }

    /// Selects/focuses `next` (`SelectedAgent::Selected(id)` or `SelectedAgent::None`).
    ///
    /// Selecting a `Done` ephemeral agent resets and holds its auto-archive timer; releasing a previously selected
    /// `Done` ephemeral agent restarts a fresh countdown and returns `(released_agent, deadline_millis)` when armed.
    pub fn select_agent(
        &mut self,
        next: SelectedAgent,
        now_millis: u64,
    ) -> Result<Option<(AgentId, u64)>, RosterError> {
        if let SelectedAgent::Selected(target) = next {
            if !self.agents.contains_key(&target) {
                return Err(RosterError::UnknownAgent(target));
            }
        }

        let previous = self.selected;
        if previous == next {
            return Ok(None);
        }

        self.selected = next;
        let mut armed = None;
        let policy = self.ephemeral_policy;
        if let SelectedAgent::Selected(prev_id) = previous {
            if let Some(prev) = self.agents.get_mut(&prev_id) {
                let restart = prev.is_active()
                    && prev.lifetime == AgentLifetime::Ephemeral
                    && prev.status == AgentStatus::Done
                    && prev.ephemeral_timer == EphemeralTimerState::HeldBySelection;
                if restart {
                    let deadline = start_countdown(policy, now_millis);
                    prev.ephemeral_timer = match deadline {
                        Some(deadline_millis) => {
                            armed = Some((prev_id, deadline_millis));
                            EphemeralTimerState::Counting { deadline_millis }
                        }
                        None => EphemeralTimerState::Inactive,
                    };
                }
            }
        }

        if let SelectedAgent::Selected(next_id) = next {
            if let Some(current) = self.agents.get_mut(&next_id) {
                let hold = current.is_active()
                    && current.lifetime == AgentLifetime::Ephemeral
                    && current.status == AgentStatus::Done;
                if hold {
                    current.ephemeral_timer = EphemeralTimerState::HeldBySelection;
                }
            }
        }

        Ok(armed)
    }

    /// Promotes an [`AgentLifetime::Ephemeral`] agent to [`AgentLifetime::Persistent`] (`Keep`), cancelling any
    /// auto-archive timer permanently.
    pub fn keep_agent(&mut self, agent_id: AgentId) -> Result<(), RosterError> {
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return Err(RosterError::UnknownAgent(agent_id));
        };
        record.lifetime = AgentLifetime::Persistent;
        record.ephemeral_timer = EphemeralTimerState::Inactive;

        Ok(())
    }

    /// Archives any unselected `Done` ephemeral agents whose countdown has elapsed by `now_millis`, returning every
    /// newly archived [`AgentId`] (including any active descendants).
    pub fn sweep_ephemeral_archives(&mut self, now_millis: u64) -> Vec<AgentId> {
        let expired: Vec<AgentId> = self
            .agents
            .values()
            .filter_map(|record| {
                if record.is_archived()
                    || record.lifetime != AgentLifetime::Ephemeral
                    || record.status != AgentStatus::Done
                {
                    return None;
                }
                match record.ephemeral_timer {
                    EphemeralTimerState::Counting { deadline_millis } if deadline_millis <= now_millis => {
                        Some(record.agent_id)
                    }
                    EphemeralTimerState::Counting { .. }
                    | EphemeralTimerState::Inactive
                    | EphemeralTimerState::HeldBySelection => None,
                }
            })
            .collect();

        let mut archived = Vec::new();
        for id in expired {
            if let Ok(mut subtree) = self.archive_subtree(id) {
                archived.append(&mut subtree);
            }
        }

        archived
    }

    /// Collects `root` and every active (non-archived) descendant using an explicit work stack (depth-first order).
    pub fn active_subtree(&self, root: AgentId) -> Result<Vec<AgentId>, RosterError> {
        if !self.agents.contains_key(&root) {
            return Err(RosterError::UnknownAgent(root));
        }

        let mut out = Vec::new();
        let mut stack = vec![root];
        let mut visited = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            let Some(record) = self.agents.get(&id) else {
                continue;
            };
            if record.is_archived() {
                continue;
            }
            out.push(id);
            for child in record.children.iter().rev() {
                stack.push(*child);
            }
        }

        Ok(out)
    }

    /// Pauses `root` and all active descendants (Bloomery ADR-0005 §2.7 emergency brake cascade).
    pub fn pause_subtree(&mut self, root: AgentId, reason: Str) -> Result<Vec<AgentId>, RosterError> {
        let affected = self.active_subtree(root)?;
        for id in &affected {
            if let Some(record) = self.agents.get_mut(id) {
                record.status = AgentStatus::Paused;
                record.status_detail = reason.clone();
                record.ephemeral_timer = EphemeralTimerState::Inactive;
            }
        }

        Ok(affected)
    }

    /// Resumes paused agents across `root` and its active subtree back to [`AgentStatus::Resting`].
    pub fn resume_subtree(&mut self, root: AgentId) -> Result<Vec<AgentId>, RosterError> {
        let candidates = self.active_subtree(root)?;
        let mut resumed = Vec::new();
        for id in candidates {
            if let Some(record) = self.agents.get_mut(&id) {
                if record.status == AgentStatus::Paused {
                    record.status = AgentStatus::Resting;
                    record.status_detail = Str::empty();
                    resumed.push(id);
                }
            }
        }

        Ok(resumed)
    }

    /// Returns `root` and all active descendants targeted by a cascading [`AgentControl::StopTurn`](aethereal_bloomery_agent::AgentControl::StopTurn) (ADR-0005 §2.7).
    pub fn stop_turn_subtree(&self, root: AgentId) -> Result<Vec<AgentId>, RosterError> {
        self.active_subtree(root)
    }

    /// Archives `root` and its entire active subtree together (Bloomery ADR-0005 §2.7).
    pub fn archive_subtree(&mut self, root: AgentId) -> Result<Vec<AgentId>, RosterError> {
        let affected = self.active_subtree(root)?;
        for id in &affected {
            if self.selected == SelectedAgent::Selected(*id) {
                self.selected = SelectedAgent::None;
            }
            if let Some(record) = self.agents.get_mut(id) {
                record.archive_state = if *id == root {
                    ArchiveState::ArchivedDirectly
                } else {
                    ArchiveState::ArchivedWithParent(root)
                };
                record.ephemeral_timer = EphemeralTimerState::Inactive;
            }
        }

        Ok(affected)
    }

    /// Unarchives `agent_id` as [`AgentLifetime::Persistent`].
    ///
    /// When `restore_subtree` is `true`, also restores descendants that were archived together with `agent_id`.
    /// When `false` (restoring an individual child), unarchives only `agent_id` as a persistent agent.
    pub fn restore_agent(&mut self, agent_id: AgentId, restore_subtree: bool) -> Result<Vec<AgentId>, RosterError> {
        if !self.agents.contains_key(&agent_id) {
            return Err(RosterError::UnknownAgent(agent_id));
        }

        let mut restored = Vec::new();
        if let Some(record) = self.agents.get_mut(&agent_id) {
            if record.is_archived() {
                record.archive_state = ArchiveState::Active;
                record.lifetime = AgentLifetime::Persistent;
                record.status = AgentStatus::Resting;
                record.status_detail = Str::empty();
                record.ephemeral_timer = EphemeralTimerState::Inactive;
                restored.push(agent_id);
            }
        }

        if !restore_subtree {
            return Ok(restored);
        }

        let mut stack = Vec::new();
        if let Some(root_record) = self.agents.get(&agent_id) {
            for child in root_record.children.iter().rev() {
                stack.push(*child);
            }
        }

        let mut visited = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            let Some(record) = self.agents.get_mut(&id) else {
                continue;
            };
            if record.archive_state == ArchiveState::ArchivedWithParent(agent_id) {
                record.archive_state = ArchiveState::Active;
                record.status = AgentStatus::Resting;
                record.status_detail = Str::empty();
                record.ephemeral_timer = EphemeralTimerState::Inactive;
                restored.push(id);
            }
            for child in record.children.iter().rev() {
                stack.push(*child);
            }
        }

        Ok(restored)
    }

    /// Computes the next earliest active ephemeral countdown deadline across the entire roster, if any.
    #[must_use]
    pub fn next_ephemeral_deadline_millis(&self) -> Option<u64> {
        self.agents
            .values()
            .filter_map(|record| {
                if record.is_archived() {
                    return None;
                }
                match record.ephemeral_timer {
                    EphemeralTimerState::Counting { deadline_millis } => Some(deadline_millis),
                    EphemeralTimerState::Inactive | EphemeralTimerState::HeldBySelection => None,
                }
            })
            .min()
    }
}

fn start_countdown(policy: EphemeralArchivePolicy, now_millis: u64) -> Option<u64> {
    match policy {
        EphemeralArchivePolicy::Manual => None,
        EphemeralArchivePolicy::AfterSeconds(0) => None,
        EphemeralArchivePolicy::AfterSeconds(seconds) => Some(now_millis.saturating_add(seconds.saturating_mul(1000))),
    }
}

/// Formats a concise diagnostic when a supervision-tree rule rejects a spawn or control operation.
#[must_use]
pub fn format_roster_error(error: &RosterError) -> Str {
    text!("{error}")
}

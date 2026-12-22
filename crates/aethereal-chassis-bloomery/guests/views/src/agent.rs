//! Durable multi-agent vocabulary and [`AgentView`] projection for Bloomery.
//!
//! Every agent (Main and background agents alike) runs on its own zero-copy Merkle branch and shares one unified
//! durable model:
//! - Mutable properties ([`AgentRenamed`], [`AgentRescoped`], [`AgentPinned`], [`AgentConfigChanged`])
//! - Orthogonal roster visibility ([`AgentRosterState`]: Sticky + LRU `Active`, `Recent` overflow, explicit `Archived`,
//!   and soft-hidden `Deleted`)
//! - Append-only display timeline ([`AgentTimelineItem`]) that survives `/compact` (`SessionCompacted`) and `gen + 1`
//!   handoffs ([`AgentGenerationOpened`]) without erasing visible history.

use crate::MAIN_SOURCE;
use aethereal_bloomery_journal::{Entry, HeadMoved, Ref, Seq};
use aethereal_bloomery_llm::{
    AgentProfileName, ContentBlock, IdError, MediaRef, ModelId, SessionCancelled, SessionCompacted, SessionFaulted,
    SessionId, ToolCallInput, ToolCallSettled, ToolName, TurnCompleted, TurnStopReason, UserPrompted,
};
use aethereal_bloomery_reactor::view;
use aethereal_bloomery_tree::Commit;
use aethereal_data::{Budget, Evolve, Kind, Plain, Str, from_bytes, text};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// Session ID prefix used by isolated multi-agent sessions (`agent-<id>-g<gen>`).
pub const AGENT_SESSION_PREFIX: &str = "agent-";

/// Default maximum number of non-sticky idle agents kept on the Active bar before spilling to Recent history.
pub const DEFAULT_ACTIVE_LRU_CAP: u32 = 8;

/// Maximum summary preview bytes stored on one timeline tool step.
const MAX_TOOL_SUMMARY_BYTES: usize = 240;

/// Stable numeric identifier for one durable Bloomery agent across all of its session generations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.agent_id")]
pub struct AgentId(pub u64);

impl AgentId {
    /// Reserved root identifier for Main.
    pub const MAIN: Self = Self(0);

    /// Derives the ACP [`SessionId`] for `generation` of this agent (`agent-<id>-g<generation>`).
    ///
    /// # Errors
    ///
    /// Returns [`IdError`] if the formatted identifier exceeds [`SessionId`] bounds.
    pub fn session_id(self, generation: u64) -> Result<SessionId, IdError> {
        SessionId::from_text(text!("{AGENT_SESSION_PREFIX}{}-g{generation}", self.0))
    }
}

/// Whether `session` belongs to a multi-agent session created via [`AgentCreated`] or [`AgentGenerationOpened`].
#[must_use]
pub fn is_agent_session(session: &SessionId) -> bool {
    session.as_str().starts_with(AGENT_SESSION_PREFIX)
}

/// Structural role of an agent. Both `Main` and `Agent` receive the full isolated workbench; `Main` additionally
/// receives agent-orchestration tools (`spawn_agent`, `list_agents`, `read_agent_transcript`) and is sticky on the
/// Active bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_role")]
pub enum AgentRole {
    Main,
    #[default]
    Agent,
}

impl AgentRole {
    /// Lowercase wire/display name for this role.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Agent => "agent",
        }
    }
}

/// Whether an agent belongs to a specific project stage or to the general workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_scope")]
pub enum AgentScope {
    #[default]
    General,
    Project(Str),
}

impl AgentScope {
    /// Parses a user/tool scope string (`None`, empty, `"general"`, or `"workspace"` map to [`Self::General`]).
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Self {
        let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Self::General;
        };
        if trimmed.eq_ignore_ascii_case("general") || trimmed.eq_ignore_ascii_case("workspace") {
            return Self::General;
        }
        Self::Project(Str::copy_str(trimmed))
    }

    /// Short display/wire label for this scope.
    #[must_use]
    pub fn label(&self) -> Str {
        match self {
            Self::General => Str::from_static("general"),
            Self::Project(project) => project.clone(),
        }
    }
}

/// Visibility bucket of an agent in Bloomery's roster.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_roster_state")]
pub enum AgentRosterState {
    #[default]
    Active,
    Recent,
    Archived,
    Deleted,
}

impl AgentRosterState {
    /// Lowercase wire/display name for this bucket.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Recent => "recent",
            Self::Archived => "archived",
            Self::Deleted => "deleted",
        }
    }
}

/// Durable execution phase of an agent's active session generation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_phase")]
pub enum AgentPhase {
    #[default]
    Idle,
    Running,
    Stopped,
    Faulted,
}

impl AgentPhase {
    /// Lowercase wire/display name for this phase.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Faulted => "faulted",
        }
    }
}

/// Model selection for an agent: either the ACP provider's default or an explicit validated [`ModelId`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_model_choice")]
pub enum AgentModelChoice {
    #[default]
    ProviderDefault,
    Explicit(ModelId),
}

impl AgentModelChoice {
    /// Parses an optional raw model identifier (`None`, empty, or `"default"` yields [`Self::ProviderDefault`]).
    ///
    /// # Errors
    ///
    /// Returns [`IdError`] if a non-empty string fails [`ModelId::parse`].
    pub fn parse_optional(raw: Option<&str>) -> Result<Self, IdError> {
        let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(Self::ProviderDefault);
        };
        if trimmed.eq_ignore_ascii_case("default") {
            return Ok(Self::ProviderDefault);
        }
        Ok(Self::Explicit(ModelId::parse(trimmed)?))
    }

    /// Explicit model string, or empty string when [`Self::ProviderDefault`].
    #[must_use]
    pub fn wire_label(&self) -> Str {
        match self {
            Self::ProviderDefault => Str::empty(),
            Self::Explicit(id) => Str::copy_str(id.as_str()),
        }
    }
}

/// Reasoning effort selection for an agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_thought_level")]
pub enum AgentThoughtLevel {
    #[default]
    ProviderDefault,
    Low,
    Medium,
    High,
}

impl AgentThoughtLevel {
    /// Parses a thought-level string (`"low"`, `"medium"`, `"high"`, or `"default"`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
            return Some(Self::ProviderDefault);
        }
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

    /// Lowercase wire name, or `None` when [`Self::ProviderDefault`].
    #[must_use]
    pub const fn explicit_str(self) -> Option<&'static str> {
        match self {
            Self::ProviderDefault => None,
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
        }
    }
}

/// Active provider, model, and reasoning-effort configuration for an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_config")]
pub struct AgentConfig {
    pub profile: AgentProfileName,
    pub model: AgentModelChoice,
    pub thought_level: AgentThoughtLevel,
}

/// Durable journal event creating a new agent and optionally kicking off its initial prompt.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_created")]
pub struct AgentCreated {
    pub agent_id: AgentId,
    pub session: SessionId,
    pub generation: u64,
    pub branch: Str,
    pub role: AgentRole,
    pub scope: AgentScope,
    pub title: Str,
    pub config: AgentConfig,
    pub initial_prompt: Option<Str>,
}

/// Durable journal event renaming an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_renamed")]
pub struct AgentRenamed {
    pub agent_id: AgentId,
    pub title: Str,
}

/// Durable journal event moving an agent between `General` and a `Project(id)` scope.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_rescoped")]
pub struct AgentRescoped {
    pub agent_id: AgentId,
    pub scope: AgentScope,
}

/// Durable journal event pinning or unpinning an agent on the Active bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_pinned")]
pub struct AgentPinned {
    pub agent_id: AgentId,
    pub pinned: bool,
}

/// Durable journal event updating an agent's provider, model, or effort configuration.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_config_changed")]
pub struct AgentConfigChanged {
    pub agent_id: AgentId,
    pub config: AgentConfig,
}

/// Durable journal event moving an agent between `Active`, `Recent`, `Archived`, and `Deleted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_roster_changed")]
pub struct AgentRosterChanged {
    pub agent_id: AgentId,
    pub state: AgentRosterState,
}

/// Durable journal event opening `generation` (`gen + 1`) for an existing agent (for resume, recovery, provider switch,
/// or a fresh Main thread).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_generation_opened")]
pub struct AgentGenerationOpened {
    pub agent_id: AgentId,
    pub session: SessionId,
    pub generation: u64,
    pub branch: Str,
    pub config: AgentConfig,
    pub reason: Str,
}

/// Durable journal event delivering a user prompt to a specific agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_prompted")]
pub struct AgentPrompted {
    pub agent_id: AgentId,
    pub content: Str,
    pub media: Vec<MediaRef>,
}

/// Durable journal event associating a Ready-to-Review patch with the agent whose branch produced it.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_patch_linked")]
pub struct AgentPatchLinked {
    pub agent_id: AgentId,
    pub patch_id: u64,
    pub title: Str,
    pub branch: Str,
}

/// Durable journal event marking a linked Ready-to-Review patch as closed (merged or discarded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.agent_patch_closed")]
pub struct AgentPatchClosed {
    pub agent_id: AgentId,
    pub patch_id: u64,
}

/// One Ready-to-Review patch linked to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_linked_patch")]
pub struct LinkedPatch {
    pub patch_id: u64,
    pub title: Str,
    pub branch: Str,
    pub open: bool,
}

/// One session generation belonging to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_generation")]
pub struct AgentGeneration {
    pub generation: u64,
    pub session: SessionId,
    pub branch: Str,
    pub profile: AgentProfileName,
}

/// One append-only display entry in an agent's transcript timeline.
///
/// Unlike `SessionState::prompt`, which replaces compacted entries with summary messages, [`AgentView`] keeps this
/// timeline strictly append-only across [`SessionCompacted`] and [`AgentGenerationOpened`] so the user can always
/// scroll back through earlier turns above compaction and generation dividers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_timeline_item")]
pub enum AgentTimelineItem {
    UserTurn {
        seq: Seq,
        generation: u64,
        content: Str,
        attachment_count: u32,
    },
    ToolStep {
        seq: Seq,
        generation: u64,
        tool_use_id: Str,
        tool_name: ToolName,
        input: ToolCallInput,
        summary: Str,
        is_error: bool,
    },
    AssistantTurn {
        seq: Seq,
        generation: u64,
        text: Str,
        stop_reason: TurnStopReason,
    },
    CompactionDivider {
        seq: Seq,
        generation: u64,
        through_seq: Seq,
        summary: Str,
    },
    GenerationHandoff {
        seq: Seq,
        from_generation: u64,
        to_generation: u64,
        reason: Str,
    },
    StatusNote {
        seq: Seq,
        generation: u64,
        detail: Str,
    },
}

/// Compact roster summary of one agent answered by [`AgentView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_summary")]
pub struct AgentSummary {
    pub agent_id: AgentId,
    pub role: AgentRole,
    pub scope: AgentScope,
    pub title: Str,
    pub session: SessionId,
    pub generation: u64,
    pub branch: Str,
    pub base_commit: Option<Ref<Commit>>,
    pub phase: AgentPhase,
    pub pinned: bool,
    pub sticky: bool,
    pub roster_state: AgentRosterState,
    pub effective_bucket: AgentRosterState,
    pub config: AgentConfig,
    pub behind_main: bool,
    pub open_patch_count: u32,
    pub last_activity_seq: Seq,
    pub created_at_seq: Seq,
    pub updated_at_seq: Seq,
    pub detail: Str,
}

/// Full detail snapshot for one agent, including its generation history, linked patches, and append-only timeline.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_detail")]
pub struct AgentDetail {
    pub summary: AgentSummary,
    pub generations: Vec<AgentGeneration>,
    pub patches: Vec<LinkedPatch>,
    pub timeline: Vec<AgentTimelineItem>,
}

/// Roster snapshot answered by [`AgentQuery::Roster`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_roster_snapshot")]
pub struct AgentRosterSnapshot {
    pub agents: Vec<AgentSummary>,
}

/// Query asked of [`AgentView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_query")]
pub enum AgentQuery {
    /// Returns all agents with computed Sticky + LRU(`active_lru_cap`) buckets.
    Roster { active_lru_cap: u32, include_deleted: bool },
    /// Returns full detail and the last `max_timeline` append-only timeline entries for one agent (`0` = all).
    ById { agent_id: AgentId, max_timeline: u32 },
    /// Looks up the owning agent for one session generation.
    BySession(SessionId),
}

/// Answer returned by [`AgentView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_answer")]
pub enum AgentAnswer {
    Roster(AgentRosterSnapshot),
    Detail(Option<AgentDetail>),
    Summary(Option<AgentSummary>),
}

/// Internal per-agent state folded by [`AgentView`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct AgentRecord {
    agent_id: AgentId,
    role: AgentRole,
    scope: AgentScope,
    title: Str,
    session: SessionId,
    generation: u64,
    branch: Str,
    base_commit: Option<Ref<Commit>>,
    phase: AgentPhase,
    pinned: bool,
    roster_state: AgentRosterState,
    config: AgentConfig,
    last_activity_seq: Seq,
    created_at_seq: Seq,
    updated_at_seq: Seq,
    detail: Str,
    generations: Vec<AgentGeneration>,
    patches: Vec<LinkedPatch>,
    timeline: Vec<AgentTimelineItem>,
}

impl AgentRecord {
    fn open_patch_count(&self) -> u32 {
        u32::try_from(self.patches.iter().filter(|patch| patch.open).count()).unwrap_or(u32::MAX)
    }

    fn is_sticky(&self) -> bool {
        self.role == AgentRole::Main || self.pinned || self.phase == AgentPhase::Running || self.open_patch_count() > 0
    }

    fn behind_main(&self, main_commit: Option<Ref<Commit>>, branch_commits: &BTreeMap<Str, Ref<Commit>>) -> bool {
        let Some(main) = main_commit else {
            return false;
        };
        let tip = branch_commits.get(&self.branch).copied().or(self.base_commit);
        tip.is_some_and(|commit| commit != main)
    }

    fn summary(
        &self,
        effective_bucket: AgentRosterState,
        main_commit: Option<Ref<Commit>>,
        branch_commits: &BTreeMap<Str, Ref<Commit>>,
    ) -> AgentSummary {
        AgentSummary {
            agent_id: self.agent_id,
            role: self.role,
            scope: self.scope.clone(),
            title: self.title.clone(),
            session: self.session.clone(),
            generation: self.generation,
            branch: self.branch.clone(),
            base_commit: self.base_commit,
            phase: self.phase,
            pinned: self.pinned,
            sticky: self.is_sticky(),
            roster_state: self.roster_state,
            effective_bucket,
            config: self.config.clone(),
            behind_main: self.behind_main(main_commit, branch_commits),
            open_patch_count: self.open_patch_count(),
            last_activity_seq: self.last_activity_seq,
            created_at_seq: self.created_at_seq,
            updated_at_seq: self.updated_at_seq,
            detail: self.detail.clone(),
        }
    }
}

/// Pure durable view folding Bloomery's unified multi-agent lifecycle, roster buckets, and append-only transcripts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentView {
    agents: BTreeMap<AgentId, AgentRecord>,
    by_session: BTreeMap<SessionId, (AgentId, u64)>,
    main_commit: Option<Ref<Commit>>,
    branch_commits: BTreeMap<Str, Ref<Commit>>,
}

impl AgentView {
    /// Returns the next unused non-Main numeric agent identifier (`>= 1`).
    #[must_use]
    pub fn next_agent_id(&self) -> u64 {
        self.agents.keys().map(|id| id.0).max().map_or(1, |max_id| max_id.saturating_add(1).max(1))
    }

    /// Looks up an agent owning feature branch `branch`.
    #[must_use]
    pub fn agent_by_branch(&self, branch: &Str) -> Option<AgentId> {
        self.agents.values().find(|record| &record.branch == branch).map(|record| record.agent_id)
    }

    /// Computes the roster snapshot with Sticky + LRU(`active_lru_cap`) buckets.
    #[must_use]
    pub fn roster(&self, active_lru_cap: u32, include_deleted: bool) -> AgentRosterSnapshot {
        let buckets = self.effective_buckets(active_lru_cap);
        let mut agents = Vec::new();
        for (id, record) in &self.agents {
            let bucket = buckets.get(id).copied().unwrap_or(record.roster_state);
            if bucket == AgentRosterState::Deleted && !include_deleted {
                continue;
            }
            agents.push(record.summary(bucket, self.main_commit, &self.branch_commits));
        }
        AgentRosterSnapshot { agents }
    }

    /// Returns full detail and the last `max_timeline` append-only timeline items for `agent_id` (`0` = all).
    #[must_use]
    pub fn detail(&self, agent_id: AgentId, max_timeline: u32) -> Option<AgentDetail> {
        let buckets = self.effective_buckets(DEFAULT_ACTIVE_LRU_CAP);
        let record = self.agents.get(&agent_id)?;
        let bucket = buckets.get(&agent_id).copied().unwrap_or(record.roster_state);
        let timeline = if max_timeline == 0 {
            record.timeline.clone()
        } else {
            let limit = usize::try_from(max_timeline).unwrap_or(usize::MAX);
            let start = record.timeline.len().saturating_sub(limit);
            record.timeline[start..].to_vec()
        };
        Some(AgentDetail {
            summary: record.summary(bucket, self.main_commit, &self.branch_commits),
            generations: record.generations.clone(),
            patches: record.patches.clone(),
            timeline,
        })
    }

    /// Looks up the owning agent summary for one session generation.
    #[must_use]
    pub fn summary_by_session(&self, session: &SessionId) -> Option<AgentSummary> {
        let (agent_id, _) = self.by_session.get(session)?;
        let record = self.agents.get(agent_id)?;
        let buckets = self.effective_buckets(DEFAULT_ACTIVE_LRU_CAP);
        let bucket = buckets.get(agent_id).copied().unwrap_or(record.roster_state);
        Some(record.summary(bucket, self.main_commit, &self.branch_commits))
    }

    /// Synchronously folds one journal `entry` into this view, returning `true` when state changed.
    pub fn fold_entry(&mut self, entry: &Entry) -> bool {
        match entry.kind_key {
            key if key == AgentCreated::KEY => decode::<AgentCreated>(entry).is_some_and(|e| self.on_created(entry, e)),
            key if key == AgentRenamed::KEY => decode::<AgentRenamed>(entry).is_some_and(|e| self.on_renamed(entry, e)),
            key if key == AgentRescoped::KEY => {
                decode::<AgentRescoped>(entry).is_some_and(|e| self.on_rescoped(entry, e))
            }
            key if key == AgentPinned::KEY => decode::<AgentPinned>(entry).is_some_and(|e| self.on_pinned(entry, e)),
            key if key == AgentConfigChanged::KEY => {
                decode::<AgentConfigChanged>(entry).is_some_and(|e| self.on_config_changed(entry, e))
            }
            key if key == AgentRosterChanged::KEY => {
                decode::<AgentRosterChanged>(entry).is_some_and(|e| self.on_roster_changed(entry, e))
            }
            key if key == AgentGenerationOpened::KEY => {
                decode::<AgentGenerationOpened>(entry).is_some_and(|e| self.on_generation_opened(entry, e))
            }
            key if key == AgentPrompted::KEY => {
                decode::<AgentPrompted>(entry).is_some_and(|e| self.on_agent_prompted(entry, e))
            }
            key if key == AgentPatchLinked::KEY => {
                decode::<AgentPatchLinked>(entry).is_some_and(|e| self.on_patch_linked(entry, e))
            }
            key if key == AgentPatchClosed::KEY => {
                decode::<AgentPatchClosed>(entry).is_some_and(|e| self.on_patch_closed(entry, e))
            }
            key if key == UserPrompted::KEY => {
                decode::<UserPrompted>(entry).is_some_and(|e| self.on_user_prompted(entry, e))
            }
            key if key == ToolCallSettled::KEY => {
                decode::<ToolCallSettled>(entry).is_some_and(|e| self.on_tool_settled(entry, e))
            }
            key if key == TurnCompleted::KEY => {
                decode::<TurnCompleted>(entry).is_some_and(|e| self.on_turn_completed(entry, e))
            }
            key if key == SessionCompacted::KEY => {
                decode::<SessionCompacted>(entry).is_some_and(|e| self.on_compacted(entry, e))
            }
            key if key == SessionCancelled::KEY => {
                decode::<SessionCancelled>(entry).is_some_and(|e| self.on_cancelled(entry, e))
            }
            key if key == SessionFaulted::KEY => {
                decode::<SessionFaulted>(entry).is_some_and(|e| self.on_faulted(entry, e))
            }
            key if key == HeadMoved::KEY => decode::<HeadMoved>(entry).is_some_and(|e| self.on_head_moved(e)),
            _ => false,
        }
    }

    fn effective_buckets(&self, active_lru_cap: u32) -> BTreeMap<AgentId, AgentRosterState> {
        let mut buckets = BTreeMap::new();
        let mut lru_candidates: Vec<(Seq, AgentId)> = Vec::new();
        for (id, record) in &self.agents {
            match record.roster_state {
                AgentRosterState::Deleted => {
                    buckets.insert(*id, AgentRosterState::Deleted);
                }
                AgentRosterState::Archived => {
                    buckets.insert(*id, AgentRosterState::Archived);
                }
                AgentRosterState::Recent => {
                    let bucket = if record.is_sticky() {
                        AgentRosterState::Active
                    } else {
                        AgentRosterState::Recent
                    };
                    buckets.insert(*id, bucket);
                }
                AgentRosterState::Active => {
                    if record.is_sticky() {
                        buckets.insert(*id, AgentRosterState::Active);
                    } else {
                        lru_candidates.push((record.last_activity_seq, *id));
                    }
                }
            }
        }
        lru_candidates.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
        let cap = usize::try_from(active_lru_cap).unwrap_or(usize::MAX);
        for (index, (_, id)) in lru_candidates.into_iter().enumerate() {
            let bucket = if index < cap {
                AgentRosterState::Active
            } else {
                AgentRosterState::Recent
            };
            buckets.insert(id, bucket);
        }
        buckets
    }

    fn touch_activity(record: &mut AgentRecord, entry: &Entry) {
        record.last_activity_seq = record.last_activity_seq.max(entry.seq);
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        if record.roster_state == AgentRosterState::Recent {
            record.roster_state = AgentRosterState::Active;
        }
    }

    fn on_created(&mut self, entry: &Entry, created: AgentCreated) -> bool {
        let generation_entry = AgentGeneration {
            generation: created.generation,
            session: created.session.clone(),
            branch: created.branch.clone(),
            profile: created.config.profile.clone(),
        };
        let initial_phase = if created.initial_prompt.is_some() {
            AgentPhase::Running
        } else {
            AgentPhase::Idle
        };
        let detail = if created.initial_prompt.is_some() {
            text!("Starting on {}", created.branch)
        } else {
            text!("Ready on {}", created.branch)
        };
        let record = AgentRecord {
            agent_id: created.agent_id,
            role: created.role,
            scope: created.scope,
            title: created.title,
            session: created.session.clone(),
            generation: created.generation,
            branch: created.branch,
            base_commit: self.main_commit,
            phase: initial_phase,
            pinned: created.role == AgentRole::Main,
            roster_state: AgentRosterState::Active,
            config: created.config,
            last_activity_seq: entry.seq,
            created_at_seq: entry.seq,
            updated_at_seq: entry.seq,
            detail,
            generations: vec![generation_entry],
            patches: Vec::new(),
            timeline: Vec::new(),
        };
        self.by_session.insert(created.session, (created.agent_id, created.generation));
        self.agents.insert(created.agent_id, record);
        true
    }

    fn on_renamed(&mut self, entry: &Entry, renamed: AgentRenamed) -> bool {
        let Some(record) = self.agents.get_mut(&renamed.agent_id) else {
            return false;
        };
        record.title = renamed.title;
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_rescoped(&mut self, entry: &Entry, rescoped: AgentRescoped) -> bool {
        let Some(record) = self.agents.get_mut(&rescoped.agent_id) else {
            return false;
        };
        record.scope = rescoped.scope;
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_pinned(&mut self, entry: &Entry, pinned: AgentPinned) -> bool {
        let Some(record) = self.agents.get_mut(&pinned.agent_id) else {
            return false;
        };
        record.pinned = pinned.pinned;
        if pinned.pinned && record.roster_state == AgentRosterState::Recent {
            record.roster_state = AgentRosterState::Active;
        }
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_config_changed(&mut self, entry: &Entry, changed: AgentConfigChanged) -> bool {
        let Some(record) = self.agents.get_mut(&changed.agent_id) else {
            return false;
        };
        record.config = changed.config;
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_roster_changed(&mut self, entry: &Entry, changed: AgentRosterChanged) -> bool {
        let Some(record) = self.agents.get_mut(&changed.agent_id) else {
            return false;
        };
        record.roster_state = changed.state;
        if changed.state == AgentRosterState::Active {
            record.last_activity_seq = record.last_activity_seq.max(entry.seq);
        }
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_generation_opened(&mut self, entry: &Entry, opened: AgentGenerationOpened) -> bool {
        let Some(record) = self.agents.get_mut(&opened.agent_id) else {
            return false;
        };
        let from_generation = record.generation;
        record.generation = opened.generation;
        record.session = opened.session.clone();
        record.branch = opened.branch.clone();
        record.config = opened.config.clone();
        record.phase = AgentPhase::Idle;
        record.detail = opened.reason.clone();
        record.generations.push(AgentGeneration {
            generation: opened.generation,
            session: opened.session.clone(),
            branch: opened.branch,
            profile: opened.config.profile,
        });
        record.timeline.push(AgentTimelineItem::GenerationHandoff {
            seq: entry.seq,
            from_generation,
            to_generation: opened.generation,
            reason: opened.reason,
        });
        Self::touch_activity(record, entry);
        self.by_session.insert(opened.session, (opened.agent_id, opened.generation));
        true
    }

    fn on_agent_prompted(&mut self, entry: &Entry, prompted: AgentPrompted) -> bool {
        let Some(record) = self.agents.get_mut(&prompted.agent_id) else {
            return false;
        };
        Self::touch_activity(record, entry);
        true
    }

    fn on_patch_linked(&mut self, entry: &Entry, linked: AgentPatchLinked) -> bool {
        let Some(record) = self.agents.get_mut(&linked.agent_id) else {
            return false;
        };
        if let Some(existing) = record.patches.iter_mut().find(|patch| patch.patch_id == linked.patch_id) {
            existing.open = true;
            existing.title = linked.title;
        } else {
            record.patches.push(LinkedPatch {
                patch_id: linked.patch_id,
                title: linked.title,
                branch: linked.branch,
                open: true,
            });
        }
        Self::touch_activity(record, entry);
        true
    }

    fn on_patch_closed(&mut self, entry: &Entry, closed: AgentPatchClosed) -> bool {
        let Some(record) = self.agents.get_mut(&closed.agent_id) else {
            return false;
        };
        if let Some(existing) = record.patches.iter_mut().find(|patch| patch.patch_id == closed.patch_id) {
            existing.open = false;
        }
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_user_prompted(&mut self, entry: &Entry, prompted: UserPrompted) -> bool {
        let Some((agent_id, generation)) = self.by_session.get(&prompted.session).copied() else {
            return false;
        };
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        record.phase = AgentPhase::Running;
        record.detail = Str::from_static("Running turn");
        record.timeline.push(AgentTimelineItem::UserTurn {
            seq: entry.seq,
            generation,
            content: prompted.content,
            attachment_count: u32::try_from(prompted.attachments.len()).unwrap_or(u32::MAX),
        });
        Self::touch_activity(record, entry);
        true
    }

    fn on_tool_settled(&mut self, entry: &Entry, settled: ToolCallSettled) -> bool {
        let Some((agent_id, generation)) = self.by_session.get(&settled.session).copied() else {
            return false;
        };
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        let summary = truncate_summary(settled.content.as_str(), MAX_TOOL_SUMMARY_BYTES);
        record.detail = text!(
            "{} {}",
            if settled.is_error {
                "Failed"
            } else {
                "Ran"
            },
            settled.tool_name.as_str()
        );
        record.timeline.push(AgentTimelineItem::ToolStep {
            seq: entry.seq,
            generation,
            tool_use_id: settled.tool_use_id,
            tool_name: settled.tool_name,
            input: settled.input,
            summary,
            is_error: settled.is_error,
        });
        Self::touch_activity(record, entry);
        true
    }

    fn on_turn_completed(&mut self, entry: &Entry, completed: TurnCompleted) -> bool {
        let Some((agent_id, generation)) = self.by_session.get(&completed.session).copied() else {
            return false;
        };
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        record.phase = AgentPhase::Idle;
        record.detail = truncate_summary(completed.assistant_text.as_str(), 120);
        if record.detail.is_empty() {
            record.detail = Str::from_static("Completed turn");
        }
        record.timeline.push(AgentTimelineItem::AssistantTurn {
            seq: entry.seq,
            generation,
            text: completed.assistant_text,
            stop_reason: completed.stop_reason,
        });
        Self::touch_activity(record, entry);
        true
    }

    fn on_compacted(&mut self, entry: &Entry, compacted: SessionCompacted) -> bool {
        let Some((agent_id, generation)) = self.by_session.get(&compacted.session).copied() else {
            return false;
        };
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        let summary = compacted
            .summary_messages
            .iter()
            .flat_map(|msg| msg.content.iter())
            .find_map(|block| match block {
                ContentBlock::Text(text) if !text.is_empty() => Some(truncate_summary(text.as_str(), 240)),
                _ => None,
            })
            .unwrap_or_else(|| Str::from_static("Context compacted"));
        record.timeline.push(AgentTimelineItem::CompactionDivider {
            seq: entry.seq,
            generation,
            through_seq: compacted.through_seq,
            summary,
        });
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_cancelled(&mut self, entry: &Entry, cancelled: SessionCancelled) -> bool {
        let Some((agent_id, generation)) = self.by_session.get(&cancelled.session).copied() else {
            return false;
        };
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        if record.session == cancelled.session {
            record.phase = AgentPhase::Stopped;
            record.detail = Str::from_static("Stopped");
        }
        record.timeline.push(AgentTimelineItem::StatusNote {
            seq: entry.seq,
            generation,
            detail: Str::from_static("Session stopped"),
        });
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_faulted(&mut self, entry: &Entry, faulted: SessionFaulted) -> bool {
        let Some((agent_id, generation)) = self.by_session.get(&faulted.session).copied() else {
            return false;
        };
        let Some(record) = self.agents.get_mut(&agent_id) else {
            return false;
        };
        if record.session == faulted.session {
            record.phase = AgentPhase::Faulted;
            record.detail = faulted.detail.clone();
        }
        record.timeline.push(AgentTimelineItem::StatusNote { seq: entry.seq, generation, detail: faulted.detail });
        record.updated_at_seq = record.updated_at_seq.max(entry.seq);
        true
    }

    fn on_head_moved(&mut self, moved: HeadMoved) -> bool {
        let Some(commit) = moved.to.typed::<Commit>() else {
            return false;
        };
        if moved.symbol == MAIN_SOURCE.symbol() {
            self.main_commit = Some(commit);
            return !self.agents.is_empty();
        }
        let branch_name = Str::copy_str(moved.symbol.as_str());
        self.branch_commits.insert(branch_name.clone(), commit);
        if self.main_commit == Some(commit) {
            for record in self.agents.values_mut() {
                if record.branch == branch_name {
                    record.base_commit = Some(commit);
                }
            }
        }
        self.agents.values().any(|record| record.branch == branch_name)
    }
}

#[view(
    name = "bloomery.agents",
    doc = "Tracks Bloomery agents, Sticky+LRU roster buckets, linked patches, and append-only display transcripts.",
    query = AgentQuery,
    answer = AgentAnswer,
)]
impl AgentView {
    #[query]
    fn query(&self, query: &AgentQuery) -> Result<AgentAnswer> {
        match query {
            AgentQuery::Roster { active_lru_cap, include_deleted } => {
                Ok(AgentAnswer::Roster(self.roster(*active_lru_cap, *include_deleted)))
            }
            AgentQuery::ById { agent_id, max_timeline } => {
                Ok(AgentAnswer::Detail(self.detail(*agent_id, *max_timeline)))
            }
            AgentQuery::BySession(session) => Ok(AgentAnswer::Summary(self.summary_by_session(session))),
        }
    }

    #[on]
    fn handle_created(&mut self, ev: AgentCreated, entry: &Entry) -> Result<()> {
        let _ = self.on_created(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_renamed(&mut self, ev: AgentRenamed, entry: &Entry) -> Result<()> {
        let _ = self.on_renamed(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_rescoped(&mut self, ev: AgentRescoped, entry: &Entry) -> Result<()> {
        let _ = self.on_rescoped(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_pinned(&mut self, ev: AgentPinned, entry: &Entry) -> Result<()> {
        let _ = self.on_pinned(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_config_changed(&mut self, ev: AgentConfigChanged, entry: &Entry) -> Result<()> {
        let _ = self.on_config_changed(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_roster_changed(&mut self, ev: AgentRosterChanged, entry: &Entry) -> Result<()> {
        let _ = self.on_roster_changed(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_generation_opened(&mut self, ev: AgentGenerationOpened, entry: &Entry) -> Result<()> {
        let _ = self.on_generation_opened(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_agent_prompted(&mut self, ev: AgentPrompted, entry: &Entry) -> Result<()> {
        let _ = self.on_agent_prompted(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_patch_linked(&mut self, ev: AgentPatchLinked, entry: &Entry) -> Result<()> {
        let _ = self.on_patch_linked(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_patch_closed(&mut self, ev: AgentPatchClosed, entry: &Entry) -> Result<()> {
        let _ = self.on_patch_closed(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_user_prompted(&mut self, ev: UserPrompted, entry: &Entry) -> Result<()> {
        let _ = self.on_user_prompted(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_tool_settled(&mut self, ev: ToolCallSettled, entry: &Entry) -> Result<()> {
        let _ = self.on_tool_settled(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_turn_completed(&mut self, ev: TurnCompleted, entry: &Entry) -> Result<()> {
        let _ = self.on_turn_completed(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_compacted(&mut self, ev: SessionCompacted, entry: &Entry) -> Result<()> {
        let _ = self.on_compacted(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_cancelled(&mut self, ev: SessionCancelled, entry: &Entry) -> Result<()> {
        let _ = self.on_cancelled(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_faulted(&mut self, ev: SessionFaulted, entry: &Entry) -> Result<()> {
        let _ = self.on_faulted(entry, ev);
        Ok(())
    }

    #[on]
    fn handle_head_moved(&mut self, ev: HeadMoved) -> Result<()> {
        let _ = self.on_head_moved(ev);
        Ok(())
    }
}

fn decode<T: Plain>(entry: &Entry) -> Option<T> {
    let mut budget = Budget::new(entry.payload.len().saturating_mul(4).max(4096));
    from_bytes(&entry.payload, &mut budget).ok()
}

fn truncate_summary(raw: &str, max_bytes: usize) -> Str {
    let trimmed = raw.trim();
    if trimmed.len() <= max_bytes {
        return Str::copy_str(trimmed);
    }
    let mut end = max_bytes.saturating_sub(1);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    text!("{}…", &trimmed[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::Cause;
    use aethereal_bloomery_llm::{Message, Role};
    use aethereal_data::{KindId, to_bytes};

    fn make_entry<T: Kind + Plain>(seq: u64, value: &T) -> Entry {
        Entry {
            seq: Seq::new(seq),
            kind_key: T::KEY,
            kind_id: KindId::of::<T>(),
            payload: to_bytes(value).expect("encode test event"),
            citations: Vec::new(),
            cause: Cause::Seed,
            recorded_at_millis: 0,
        }
    }

    fn default_config() -> AgentConfig {
        AgentConfig {
            profile: AgentProfileName::parse("agy").expect("profile"),
            model: AgentModelChoice::ProviderDefault,
            thought_level: AgentThoughtLevel::ProviderDefault,
        }
    }

    fn create_agent(view: &mut AgentView, seq: u64, id: u64, role: AgentRole, title: &str) {
        let agent_id = AgentId(id);
        let session = agent_id.session_id(1).expect("session");
        let event = AgentCreated {
            agent_id,
            session,
            generation: 1,
            branch: text!("branch/desk-agent-{id}"),
            role,
            scope: AgentScope::General,
            title: Str::copy_str(title),
            config: default_config(),
            initial_prompt: None,
        };
        assert!(view.fold_entry(&make_entry(seq, &event)));
    }

    #[test]
    fn sticky_and_lru_buckets_preserve_pinned_running_and_open_patch_agents() {
        let mut view = AgentView::default();
        create_agent(&mut view, 1, 0, AgentRole::Main, "Main");
        create_agent(&mut view, 2, 1, AgentRole::Agent, "Oldest Idle");
        create_agent(&mut view, 3, 2, AgentRole::Agent, "Pinned Idle");
        create_agent(&mut view, 4, 3, AgentRole::Agent, "Patch Holder");
        create_agent(&mut view, 5, 4, AgentRole::Agent, "Newest Idle");

        assert!(view.fold_entry(&make_entry(6, &AgentPinned { agent_id: AgentId(2), pinned: true })));
        assert!(view.fold_entry(&make_entry(
            7,
            &AgentPatchLinked {
                agent_id: AgentId(3),
                patch_id: 9,
                title: Str::from_static("Fix layout"),
                branch: Str::from_static("branch/desk-agent-3"),
            },
        )));

        let roster = view.roster(1, false);
        let bucket = |id: u64| {
            roster.agents.iter().find(|agent| agent.agent_id == AgentId(id)).map(|agent| agent.effective_bucket)
        };
        assert_eq!(bucket(0), Some(AgentRosterState::Active), "Main is always sticky");
        assert_eq!(bucket(2), Some(AgentRosterState::Active), "Pinned agent is sticky");
        assert_eq!(bucket(3), Some(AgentRosterState::Active), "Open patch holder is sticky");
        assert_eq!(bucket(4), Some(AgentRosterState::Active), "Newest idle fits LRU cap of 1");
        assert_eq!(bucket(1), Some(AgentRosterState::Recent), "Older idle spills to Recent");

        assert!(view.fold_entry(&make_entry(8, &AgentPatchClosed { agent_id: AgentId(3), patch_id: 9 })));
        assert!(view.fold_entry(&make_entry(
            9,
            &AgentRosterChanged { agent_id: AgentId(4), state: AgentRosterState::Archived },
        )));
        assert!(view.fold_entry(&make_entry(
            10,
            &AgentRosterChanged { agent_id: AgentId(1), state: AgentRosterState::Deleted },
        )));

        let roster_after = view.roster(1, false);
        assert!(roster_after.agents.iter().all(|agent| agent.agent_id != AgentId(1)));
        let archived = roster_after.agents.iter().find(|agent| agent.agent_id == AgentId(4)).expect("archived");
        assert_eq!(archived.effective_bucket, AgentRosterState::Archived);
    }

    #[test]
    fn append_only_timeline_preserves_turns_across_compaction_and_generation_handoff() {
        let mut view = AgentView::default();
        create_agent(&mut view, 1, 7, AgentRole::Agent, "Polish Markdown");
        let gen1 = AgentId(7).session_id(1).expect("gen1");
        let gen2 = AgentId(7).session_id(2).expect("gen2");

        assert!(view.fold_entry(&make_entry(
            2,
            &UserPrompted {
                session: gen1.clone(),
                content: Str::from_static("Render tables in Review"),
                attachments: Vec::new(),
            },
        )));
        assert!(view.fold_entry(&make_entry(
            3,
            &TurnCompleted {
                session: gen1.clone(),
                stop_reason: TurnStopReason::EndTurn,
                assistant_text: Str::from_static("Added table renderer"),
                slots: BTreeMap::new(),
            },
        )));
        assert!(view.fold_entry(&make_entry(
            4,
            &SessionCompacted {
                session: gen1,
                summary_messages: vec![Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text(Str::from_static("Summary: rendered markdown tables"))],
                }],
                through_seq: Seq::new(3),
            },
        )));
        assert!(view.fold_entry(&make_entry(
            5,
            &AgentGenerationOpened {
                agent_id: AgentId(7),
                session: gen2,
                generation: 2,
                branch: Str::from_static("branch/desk-agent-7"),
                config: default_config(),
                reason: Str::from_static("Switched provider"),
            },
        )));

        let detail = view.detail(AgentId(7), 0).expect("detail");
        assert_eq!(detail.generations.len(), 2);
        assert_eq!(detail.timeline.len(), 4);
        assert!(matches!(detail.timeline[0], AgentTimelineItem::UserTurn { generation: 1, .. }));
        assert!(matches!(detail.timeline[1], AgentTimelineItem::AssistantTurn { generation: 1, .. }));
        assert!(matches!(detail.timeline[2], AgentTimelineItem::CompactionDivider { .. }));
        assert!(matches!(
            detail.timeline[3],
            AgentTimelineItem::GenerationHandoff { from_generation: 1, to_generation: 2, .. }
        ));
    }
}

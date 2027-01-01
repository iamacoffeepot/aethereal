//! Unified Colony Workbench state, lifecycle iconography, attention bubbling, hierarchy trail,
//! code-source inheritance, strict project-only move invariants, `/` direct tool invocation, and
//! colony guardrails for [`Desk`](crate::Desk) (Bloomery ADR-0007).

use crate::Desk;
use crate::DeskNode;
use crate::desk_state::{ActiveAgent, InlineAgentRename, SessionModelChoice};
use crate::items::{
    DRAFT_TAB_TAG, DrawerTab, EffortLevel, NewAgentArchetypeItem, NewAgentContinueItem, StageLens, stage_display_name,
};
use crate::view::ProjectsSidebarNode;
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_desk_ui::marks;
use aethereal_bloomery_desk_ui::styles::{self, WorkbenchTheme};
use aethereal_bloomery_desk_ui::thread::ChatPatchRef;
use aethereal_bloomery_stage::{
    AgentControl, AgentId, AgentLifetime, AgentStatus, ColonyDeskDirective, HeadRef, PaneId, ProjectId,
    ProjectRosterState, StageAgentAction, StageAgentPhase, StageAgentRoster, StageAgentScope, StageAgentSummary,
    StageBusCommand, StageColonyAction, StageId, StageTabId, StageThoughtLevel, StageViewerAction,
};
use aethereal_data::{Plain, Str, text};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::{ItemKey, SvgSource};

/// High-bit tag identifying agent rows inside `colony_children_list` keys.
pub const COLONY_AGENT_ROW_KEY_TAG: u64 = 3_u64 << 56;

/// Zero-color-collision agent lifecycle state (Bloomery ADR-0007 §2.3).
///
/// Selection owns row background and bright label ink exclusively; icon color and stroke own lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.agent_lifecycle_state")]
pub enum AgentLifecycleState {
    /// Idle at 0 tokens (muted neutral gray).
    #[default]
    Resting,
    /// Deterministic 0-token Rust reflex handler active (teal pulse).
    Reflex,
    /// LLM cortex turn active (amber arc).
    Thinking,
    /// Escalated and awaiting input from `Human` (rose bold core).
    NeedsYou,
    /// Ephemeral agent finished and counting down to auto-archive (muted green check).
    Done { remaining_seconds: u32 },
    /// Explicitly paused by the user (dim dashed hollow ring).
    Paused,
    /// Compile or runtime fault (red exclamation).
    Error,
}

/// Collapsed attention bubbling priority (`Error > NeedsYou > Thinking`, Bloomery ADR-0007 §2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.desk.attention_level")]
pub enum AttentionLevel {
    Thinking,
    NeedsYou,
    Error,
}

impl AttentionLevel {
    /// Quiet status dot color for a collapsed parent agent, collapsed project, or collapsed Projects sidebar toggle.
    #[must_use]
    pub fn colour(self, theme: WorkbenchTheme) -> Colour {
        let palette = styles::chrome(theme);
        match self {
            Self::Thinking => palette.dot_working,
            Self::NeedsYou => palette.status_needs_you,
            Self::Error => palette.dot_danger,
        }
    }

    /// Short human-readable description for tooltips and diagnostics.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Thinking => "Agent thinking",
            Self::NeedsYou => "Agent needs your input",
            Self::Error => "Agent faulted",
        }
    }
}

impl AgentLifecycleState {
    /// Maps this lifecycle state into its collapsed-tree attention bubbling priority, if any.
    #[must_use]
    pub const fn attention_level(self) -> Option<AttentionLevel> {
        match self {
            Self::Thinking => Some(AttentionLevel::Thinking),
            Self::NeedsYou => Some(AttentionLevel::NeedsYou),
            Self::Error => Some(AttentionLevel::Error),
            Self::Resting | Self::Reflex | Self::Done { .. } | Self::Paused => None,
        }
    }

    /// Short sentence-case status label for recent-agent rows.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Resting => "Resting",
            Self::Reflex => "Reflex",
            Self::Thinking => "Thinking",
            Self::NeedsYou => "Needs you",
            Self::Done { .. } => "Done",
            Self::Paused => "Paused",
            Self::Error => "Error",
        }
    }

    /// Concise human-friendly tooltip copy explaining this lifecycle state and persistence mode.
    #[must_use]
    pub const fn tooltip_label(self, persistence: AgentPersistence) -> &'static str {
        match self {
            Self::Thinking => "Thinking — working on a turn",
            Self::Reflex => "Reflex — running 0-token Rust actor hooks",
            Self::NeedsYou => "Needs you — waiting for your input",
            Self::Paused => "Paused — turn execution paused",
            Self::Error => "Error — last turn or actor faulted",
            Self::Done { .. } => "Done — completed",
            Self::Resting => match persistence {
                AgentPersistence::Persistent => "Persistent — stays alive across turns",
                AgentPersistence::Ephemeral => "Ephemeral — auto-archives after idle",
            },
        }
    }

    /// Targeted animation mode for this lifecycle state (`Spin` for Thinking, `Pulse` for Reflex, `Static` otherwise).
    #[must_use]
    pub const fn motion(self) -> marks::MarkMotion {
        match self {
            Self::Thinking => marks::MarkMotion::Spin,
            Self::Reflex => marks::MarkMotion::Pulse,
            Self::Resting | Self::NeedsYou | Self::Done { .. } | Self::Paused | Self::Error => {
                marks::MarkMotion::Static
            }
        }
    }

    /// Monochrome glyph paired with persistence (`⊙` persistent vs `○` ephemeral, plus dedicated Done/Paused/Error marks).
    #[must_use]
    pub fn icon(self, persistence: AgentPersistence) -> SvgSource {
        match self {
            Self::Thinking => marks::agent_thinking(),
            Self::Done { .. } => marks::agent_done(),
            Self::Paused => marks::agent_paused(),
            Self::Error => marks::agent_error(),
            Self::Resting | Self::Reflex | Self::NeedsYou => match persistence {
                AgentPersistence::Persistent => marks::agent_persistent(),
                AgentPersistence::Ephemeral => marks::agent_ephemeral(),
            },
        }
    }

    /// Zero-color-collision icon tint for this lifecycle state under `theme`.
    #[must_use]
    pub fn colour(self, theme: WorkbenchTheme) -> Colour {
        let palette = styles::chrome(theme);
        match self {
            Self::Resting => palette.ink_muted,
            Self::Reflex => palette.status_reflex,
            Self::Thinking => palette.dot_working,
            Self::NeedsYou => palette.status_needs_you,
            Self::Done { .. } => palette.dot_ready,
            Self::Paused => palette.disabled_ink,
            Self::Error => palette.dot_danger,
        }
    }

    /// Optional trailing compact countdown text (shown only for `Done` ephemeral agents).
    #[must_use]
    pub fn countdown_label(self) -> Str {
        match self {
            Self::Done { remaining_seconds } => format_compact_duration_seconds(remaining_seconds),
            _ => Str::empty(),
        }
    }

    /// Concise status text for tooltips and secondary metadata.
    #[must_use]
    pub const fn status_label(self) -> &'static str {
        match self {
            Self::Resting => "Resting",
            Self::Reflex => "Reflex",
            Self::Thinking => "Thinking",
            Self::NeedsYou => "Needs You",
            Self::Done { .. } => "Done",
            Self::Paused => "Paused",
            Self::Error => "Error",
        }
    }
}

/// Whether a colony agent is persistent (`⊙`) or ephemeral (`○`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.agent_persistence")]
pub enum AgentPersistence {
    #[default]
    Persistent,
    Ephemeral,
}

/// Code inheritance state rendered in Chat's always-visible Code Source strip and the Code Stage header.
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.code_source_state")]
pub enum CodeSourceState {
    /// Inheriting the deployed archetype directly from `engine/main`.
    #[default]
    FollowingMain,
    /// Inheriting a customized parent/ancestor agent's `codeBranch`.
    FollowingAncestor { ancestor_id: AgentId, ancestor_title: Str },
    /// Editing a local per-agent `codeBranch` override that can be promoted upstream.
    LocalOverride { target_label: Str, branch: HeadRef },
}

impl CodeSourceState {
    #[must_use]
    pub const fn is_local_override(&self) -> bool {
        matches!(self, Self::LocalOverride { .. })
    }

    #[must_use]
    pub fn strip_label(&self) -> Str {
        match self {
            Self::FollowingMain => Str::from_static("Following main"),
            Self::FollowingAncestor { ancestor_title, .. } => text!("Following {}", ancestor_title.as_str()),
            Self::LocalOverride { .. } => Str::from_static("Local override"),
        }
    }
}

/// Typed tool offered by an agent for `/` direct 0-token invocation from the Chat composer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.agent_tool_spec")]
pub struct AgentToolSpec {
    pub name: Str,
    pub description: Str,
    pub args_hint: Str,
}

/// Typed colony metadata associated with one agent, ready for Wave 3's live `AgentBus` projection.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.agent_colony_meta")]
pub struct AgentColonyMeta {
    pub agent_id: AgentId,
    pub parent_id: Option<AgentId>,
    pub persistence: AgentPersistence,
    pub lifecycle_override: Option<AgentLifecycleState>,
    pub archetype: Str,
    pub source_file: Str,
    pub source_body: Str,
    pub code_source: CodeSourceState,
    pub offered_tools: Vec<AgentToolSpec>,
}

impl AgentColonyMeta {
    /// Builds default colony metadata for an existing or newly created agent.
    #[must_use]
    pub fn default_for(agent_id: AgentId, archetype: Str, persistence: AgentPersistence) -> Self {
        let slug = sanitize_slug(archetype.as_str());
        let source_file = text!("guests/agents/src/{slug}.rs");
        let source_body = default_agent_source_stub(archetype.as_str());
        Self {
            agent_id,
            parent_id: None,
            persistence,
            lifecycle_override: None,
            archetype,
            source_file,
            source_body,
            code_source: CodeSourceState::FollowingMain,
            offered_tools: Vec::new(),
        }
    }
}

/// Typed node identifier inside the unified left tree used to enforce strict project-only moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.colony_node_id")]
pub enum ColonyNodeId {
    Project(StageId),
    Stage { project: StageId, tab: Option<StageTabId> },
    Agent(AgentId),
}

/// Outcome of attempting to move a Stage or Agent node inside the unified project tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.move_outcome")]
pub enum MoveOutcome {
    Moved { moved_agents: u32 },
    RejectedChildAgent,
    RejectedNonProjectTarget,
    RejectedSameProject,
    NotFound,
}

/// Active tab inside a Project row's scoped `+` creation popover (`Agent | Stage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectCreateTab {
    #[default]
    Agent,
    Stage,
}

/// Ephemeral UI state for the per-project `+` scoped creation popover (`Agent | Stage`).
#[derive(Debug, Clone, Default)]
pub struct ProjectCreatePopoverState {
    pub tab: ProjectCreateTab,
    pub archetype_filter: Str,
    pub stage_filter: Str,
    pub provider: Str,
    pub persistence: AgentPersistence,
}

/// Auto-archive timer for completed ephemeral agents (Settings -> Agents, Bloomery ADR-0007 §2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.ephemeral_auto_archive")]
pub enum EphemeralAutoArchive {
    Minutes5,
    #[default]
    Minutes15,
    Hour1,
    Manual,
}

impl EphemeralAutoArchive {
    #[must_use]
    pub const fn duration_seconds(self) -> Option<u32> {
        match self {
            Self::Minutes5 => Some(300),
            Self::Minutes15 => Some(900),
            Self::Hour1 => Some(3_600),
            Self::Manual => None,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Minutes5 => "5m",
            Self::Minutes15 => "15m",
            Self::Hour1 => "1h",
            Self::Manual => "Manual",
        }
    }
}

/// Per-`(provider, model)` idle-cache TTL option (Settings -> Agents).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.idle_cache_ttl")]
pub enum IdleCacheTtl {
    Minutes5,
    #[default]
    Minutes15,
    Hour1,
}

impl IdleCacheTtl {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Minutes5 => Self::Minutes15,
            Self::Minutes15 => Self::Hour1,
            Self::Hour1 => Self::Minutes5,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Minutes5 => "5m",
            Self::Minutes15 => "15m",
            Self::Hour1 => "1h",
        }
    }
}

/// Per-`(provider, model)` auto-compaction context threshold percentage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.compaction_threshold")]
pub enum CompactionThreshold {
    Off,
    Percent60,
    #[default]
    Percent75,
    Percent85,
}

impl CompactionThreshold {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Percent60,
            Self::Percent60 => Self::Percent75,
            Self::Percent75 => Self::Percent85,
            Self::Percent85 => Self::Off,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Percent60 => "60%",
            Self::Percent75 => "75%",
            Self::Percent85 => "85%",
        }
    }
}

/// One per-`(provider, model)` compaction & idle-cache TTL rule shown in Settings -> Agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCacheTtlRule {
    pub id: u64,
    pub provider: Str,
    pub model: Str,
    pub compaction: CompactionThreshold,
    pub idle_cache_ttl: IdleCacheTtl,
}

/// Colony workbench settings hosted in Settings -> Agents (Bloomery ADR-0007 §2.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColonySettings {
    pub ephemeral_auto_archive: EphemeralAutoArchive,
    pub model_ttl_rules: Vec<ModelCacheTtlRule>,
    pub max_depth: u8,
    pub autonomous_turn_cap: u32,
}

impl Default for ColonySettings {
    fn default() -> Self {
        Self {
            ephemeral_auto_archive: EphemeralAutoArchive::Minutes15,
            model_ttl_rules: vec![
                ModelCacheTtlRule {
                    id: 1,
                    provider: Str::from_static("claude"),
                    model: Str::from_static("claude-sonnet"),
                    compaction: CompactionThreshold::Percent75,
                    idle_cache_ttl: IdleCacheTtl::Minutes5,
                },
                ModelCacheTtlRule {
                    id: 2,
                    provider: Str::from_static("gemini"),
                    model: Str::from_static("gemini-pro"),
                    compaction: CompactionThreshold::Percent85,
                    idle_cache_ttl: IdleCacheTtl::Minutes15,
                },
            ],
            max_depth: 4,
            autonomous_turn_cap: 16,
        }
    }
}

/// View projection for one per-`(provider, model)` TTL row inside Settings -> Agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTtlRowItem {
    pub id: u64,
    pub target_label: Str,
    pub compaction_label: Str,
    pub ttl_label: Str,
}

/// View projection for one archetype option inside the per-project `+` creation popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchetypeOptionItem {
    pub id: u64,
    pub name: Str,
    pub description: Str,
    pub project_index: u64,
}

/// View projection for one provider option inside the per-project `+` creation popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateProviderChipItem {
    pub id: u64,
    pub label: Str,
    pub active: bool,
}

/// View projection for one deployed stage option inside the per-project `+` creation popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedStageOptionItem {
    pub id: u64,
    pub label: Str,
}

/// View projection for one child Stage or Agent row beneath an expanded Project in the unified left tree.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools, reason = "flat declarative view! projection item")]
pub struct ColonyTreeChildItem {
    pub key: u64,
    pub is_stage: bool,
    pub is_agent: bool,
    pub stage_tab_id: u64,
    pub agent_id: u64,
    pub project_index: u64,
    pub title: Str,
    pub selected: bool,
    pub indent_pixels: f32,
    pub show_guide: bool,
    pub has_children: bool,
    pub expanded: bool,
    pub icon: SvgSource,
    pub icon_colour: Colour,
    pub motion: marks::MarkMotion,
    pub status_tooltip: Str,
    pub show_attention_dot: bool,
    pub attention_dot_colour: Colour,
    pub meta: Str,
    pub has_meta: bool,
    pub can_keep: bool,
    pub is_running: bool,
    pub is_paused: bool,
    pub can_move: bool,
    pub renaming: bool,
}

/// View projection for one destination project option inside a Stage or root Agent's right-click `"Move to"` menu.
#[derive(Debug, Clone)]
pub struct ColonyMoveTargetItem {
    pub project_index: u64,
    pub label: Str,
}

/// View projection for one archived agent row inside the searchable left-sidebar Archive footer.
#[derive(Debug, Clone)]
pub struct ArchivedAgentItem {
    pub id: u64,
    pub title: Str,
    pub scope_label: Str,
    pub active: bool,
}

/// View projection for one row in the Chat header's searchable full-colony Agent tree switcher popover.
#[derive(Debug, Clone)]
pub struct AgentSwitcherRowItem {
    pub key: u64,
    pub is_header: bool,
    pub agent_id: u64,
    pub label: Str,
    pub scope_meta: Str,
    pub has_meta: bool,
    pub indent_pixels: f32,
    pub active: bool,
    pub icon: SvgSource,
    pub icon_colour: Colour,
    pub motion: marks::MarkMotion,
}

/// View projection for one clickable ancestor, sibling, or child agent inside the hierarchy trail popovers.
#[derive(Debug, Clone)]
pub struct HierarchyAgentOption {
    pub id: u64,
    pub title: Str,
    pub active: bool,
    pub icon: SvgSource,
    pub icon_colour: Colour,
    pub motion: marks::MarkMotion,
}

/// View projection for one `/` direct tool invocation autocomplete suggestion above the Chat composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashToolSuggestionItem {
    pub id: u64,
    pub slash_name: Str,
    pub description: Str,
    pub insert_text: Str,
    pub selected: bool,
}

/// Typed colony projection and mailbox command delivered to [`Desk`] (bridged cleanly until Wave 3 `AgentBus` cutover).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.colony_command")]
pub enum ColonyCommand {
    /// Registers or updates typed colony metadata (parent, persistence, lifecycle, code source, tools) for one agent.
    UpsertAgentMeta(AgentColonyMeta),
    /// Delivers a `Needs You` message alert into `Human`'s `Inbox`.
    PushInboxMessage { sender_id: Option<AgentId>, sender_name: Str, project: StageId, title: Str, summary: Str },
    /// Delivers a `CompileError` diagnostic into `Human`'s `Inbox`.
    PushInboxCompileError {
        sender_id: Option<AgentId>,
        sender_name: Str,
        project: StageId,
        file_path: Str,
        diagnostic: Str,
    },
    /// Delivers a `CircuitBreaker` autonomous turn-cap alert into `Human`'s `Inbox`.
    PushInboxCircuitBreaker {
        sender_id: Option<AgentId>,
        sender_name: Str,
        project: StageId,
        turns_used: u32,
        turn_cap: u32,
    },
    /// Appends peer-agent mail (`from <sender>`) with optional clickable typed `Patch` chips to the active thread.
    PushPeerMessage { sender: Str, body: Str, patch_refs: Vec<ChatPatchRef>, now_seconds: u64 },
    /// Appends a subscribed-event trigger message (`on <event>`) to the active thread.
    PushTriggerMessage { event: Str, body: Str, patch_refs: Vec<ChatPatchRef>, now_seconds: u64 },
    /// Moves a tree node obeying the strict project-only move invariant (records [`Desk::last_move_outcome`]).
    MoveNode { source: ColonyNodeId, target: ColonyNodeId },
    /// Explicitly selects an [`ActiveAgent`] target in the right Chat dock.
    SelectAgent(ActiveAgent),
}

/// Persisted `(profile, model, effort)` selection per agent so switching projects/agents never reverts it silently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAgentConfig {
    pub profile: Str,
    pub model: SessionModelChoice,
    pub effort: EffortLevel,
}

/// Tracks a freshly spawned agent so `Desk` selects it as soon as its `StageAgentSummary` lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCreatedAgent {
    pub prev_max_id: u32,
    pub title: Str,
    pub archetype: Str,
    pub scope: StageAgentScope,
    pub persistence: AgentPersistence,
}

/// Two-choice confirmation dialog state for deleting a project folder.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum DeleteProjectPrompt {
    #[default]
    Closed,
    Confirming {
        project: ProjectId,
        title: Str,
    },
}

/// Ephemeral colony workbench state owned inside `Desk::drawer_cache`.
#[derive(Debug, Default)]
pub struct ColonyWorkbenchState {
    pub agent_meta: Vec<AgentColonyMeta>,
    pub collapsed_agents: Vec<AgentId>,
    pub create_popover: ProjectCreatePopoverState,
    pub archive_search: Str,
    pub switcher_search: Str,
    pub pending_select_created_agent: Option<PendingCreatedAgent>,
    pub confirm_delete_archived_project: Option<ProjectId>,
    pub delete_project_prompt: DeleteProjectPrompt,
    pub new_agent_archetype: Str,
    pub saved_agent_configs: Vec<(AgentId, SavedAgentConfig)>,
    pub open_code_agent: Option<AgentId>,
    pub settings: ColonySettings,
    pub move_feedback: Str,
    pub last_move_outcome: Option<MoveOutcome>,
    pub slash_palette_selected: usize,
    pub slash_palette_dismissed: bool,
}

impl ColonyWorkbenchState {
    #[must_use]
    pub fn meta_for(&self, agent_id: AgentId) -> Option<&AgentColonyMeta> {
        self.agent_meta.iter().find(|entry| entry.agent_id == agent_id)
    }

    pub fn meta_for_mut(&mut self, agent_id: AgentId) -> &mut AgentColonyMeta {
        if let Some(pos) = self.agent_meta.iter().position(|entry| entry.agent_id == agent_id) {
            return &mut self.agent_meta[pos];
        }
        self.agent_meta.push(AgentColonyMeta::default_for(
            agent_id,
            Str::from_static("DefaultAgent"),
            AgentPersistence::Persistent,
        ));
        let last = self.agent_meta.len().saturating_sub(1);
        &mut self.agent_meta[last]
    }

    pub fn set_meta(&mut self, meta: AgentColonyMeta) {
        if let Some(slot) = self.agent_meta.iter_mut().find(|entry| entry.agent_id == meta.agent_id) {
            *slot = meta;
        } else {
            self.agent_meta.push(meta);
        }
    }

    #[must_use]
    pub fn is_agent_collapsed(&self, agent_id: AgentId) -> bool {
        self.collapsed_agents.contains(&agent_id)
    }

    pub fn toggle_agent_collapsed(&mut self, agent_id: AgentId) {
        if let Some(pos) = self.collapsed_agents.iter().position(|id| *id == agent_id) {
            self.collapsed_agents.remove(pos);
        } else {
            self.collapsed_agents.push(agent_id);
        }
    }

    #[must_use]
    pub fn saved_agent_config(&self, agent_id: AgentId) -> Option<&SavedAgentConfig> {
        self.saved_agent_configs.iter().find(|(id, _)| *id == agent_id).map(|(_, cfg)| cfg)
    }

    pub fn save_agent_config(
        &mut self,
        agent_id: AgentId,
        profile: Str,
        model: SessionModelChoice,
        effort: EffortLevel,
    ) {
        let next = SavedAgentConfig { profile, model, effort };
        if let Some((_, slot)) = self.saved_agent_configs.iter_mut().find(|(id, _)| *id == agent_id) {
            *slot = next;
        } else {
            self.saved_agent_configs.push((agent_id, next));
        }
    }
}

/// Curated built-in colony agent archetypes `(name, description, system_prompt)` shown in the per-project `+` popover.
pub const COLONY_ARCHETYPES: [(&str, &str, &str); 5] = [
    (
        "DefaultAgent",
        "General-purpose colony agent",
        "You are a general-purpose Bloomery colony agent. Work methodically on your branch, submit verified patches, and report concisely.",
    ),
    (
        "Builder",
        "Compiles, tests, and submits patches",
        "You are a Bloomery Builder agent. Focus on clean implementations, Sabi compilation, tests, and submitting minimal verified patches.",
    ),
    (
        "Reviewer",
        "Audits diffs, compile time, and invariants",
        "You are a Bloomery Reviewer agent. Audit code diffs, invariants, performance, and compile time; surface concrete defects and clear recommendations.",
    ),
    (
        "Watchdog",
        "Monitors builds and subscribes to events",
        "You are a Bloomery Watchdog agent. Monitor build health, stage diagnostics, and subscribed events; escalate actionable failures clearly.",
    ),
    (
        "Researcher",
        "Explores codebases and summarizes findings",
        "You are a Bloomery Researcher agent. Explore the codebase and documentation thoroughly, verify facts against source, and return concise findings.",
    ),
];

impl Desk {
    /// Most recent outcome of [`Self::try_move_colony_node`].
    #[must_use]
    pub fn last_move_outcome(&self) -> Option<MoveOutcome> {
        self.drawer_cache.colony.last_move_outcome
    }

    /// Applies one typed [`ColonyCommand`] delivered to [`Desk`].
    pub fn apply_colony_command(&mut self, command: ColonyCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match command {
            ColonyCommand::UpsertAgentMeta(meta) => self.register_colony_agent_meta(meta),
            ColonyCommand::PushInboxMessage { sender_id, sender_name, project, title, summary } => {
                let _ = self.push_inbox_message(sender_id, sender_name, project, title, summary);
            }
            ColonyCommand::PushInboxCompileError { sender_id, sender_name, project, file_path, diagnostic } => {
                let _ = self.push_inbox_compile_error(sender_id, sender_name, project, file_path, diagnostic);
            }
            ColonyCommand::PushInboxCircuitBreaker { sender_id, sender_name, project, turns_used, turn_cap } => {
                let _ = self.push_inbox_circuit_breaker(sender_id, sender_name, project, turns_used, turn_cap);
            }
            ColonyCommand::PushPeerMessage { sender, body, patch_refs, now_seconds } => {
                self.wall_now_secs = now_seconds;
                let _ = self.thread.from_peer_agent(sender, body, patch_refs, now_seconds);
                self.sync_chat_clock_timer(turn)?;
            }
            ColonyCommand::PushTriggerMessage { event, body, patch_refs, now_seconds } => {
                self.wall_now_secs = now_seconds;
                let _ = self.thread.from_trigger(event, body, patch_refs, now_seconds);
                self.sync_chat_clock_timer(turn)?;
            }
            ColonyCommand::MoveNode { source, target } => {
                let outcome = self.try_move_colony_node(source, target, turn)?;
                self.drawer_cache.colony.last_move_outcome = Some(outcome);
            }
            ColonyCommand::SelectAgent(target) => {
                self.switch_active_agent(target, turn)?;
            }
        }
        Ok(())
    }

    /// Projects live [`StageColonySnapshot`](aethereal_bloomery_stage::StageColonySnapshot) from host `AgentBridge`
    /// into Desk's colony tree metadata, offered `/` tools, settings, and `HumanInbox`.
    pub fn sync_colony_snapshot(&mut self) {
        let colony = self.stage_hub.colony.clone();
        if colony.revision == 0 {
            return;
        }
        if colony.max_spawn_depth > 0 {
            self.drawer_cache.colony.settings.max_depth = colony.max_spawn_depth;
        }
        if colony.max_autonomous_hops > 0 {
            self.drawer_cache.colony.settings.autonomous_turn_cap = colony.max_autonomous_hops;
        }
        self.drawer_cache.colony.settings.ephemeral_auto_archive = match colony.ephemeral_auto_archive_seconds {
            None => EphemeralAutoArchive::Manual,
            Some(secs) if secs <= 300 => EphemeralAutoArchive::Minutes5,
            Some(secs) if secs <= 900 => EphemeralAutoArchive::Minutes15,
            Some(_) => EphemeralAutoArchive::Hour1,
        };

        for agent in &colony.agents {
            let meta = self.drawer_cache.colony.meta_for_mut(agent.agent_id);
            meta.parent_id = agent.parent;
            meta.persistence = match agent.lifetime {
                AgentLifetime::Persistent => AgentPersistence::Persistent,
                AgentLifetime::Ephemeral => AgentPersistence::Ephemeral,
            };
            meta.lifecycle_override = Some(match agent.status {
                AgentStatus::Resting => AgentLifecycleState::Resting,
                AgentStatus::Reflex => AgentLifecycleState::Reflex,
                AgentStatus::Thinking => AgentLifecycleState::Thinking,
                AgentStatus::NeedsYou => AgentLifecycleState::NeedsYou,
                AgentStatus::Done => {
                    let remaining_seconds = agent.done_deadline_millis.map_or(300, |deadline| {
                        let now_millis = self.wall_now_secs.saturating_mul(1000);
                        u32::try_from(deadline.saturating_sub(now_millis) / 1000).unwrap_or(u32::MAX)
                    });
                    AgentLifecycleState::Done { remaining_seconds }
                }
                AgentStatus::Paused => AgentLifecycleState::Paused,
                AgentStatus::Error => AgentLifecycleState::Error,
            });
            if let Some(branch) = &agent.code_branch {
                let target_label = agent
                    .inherited_from
                    .and_then(|aid| colony.agents.iter().find(|a| a.agent_id == aid).map(|a| a.label.clone()))
                    .unwrap_or_else(|| Str::from_static("main"));
                meta.code_source = CodeSourceState::LocalOverride { target_label, branch: branch.clone() };
                meta.source_file = agent.source_file.clone();
            } else if let Some(ancestor_id) = agent.inherited_from {
                let ancestor_title = colony
                    .agents
                    .iter()
                    .find(|a| a.agent_id == ancestor_id)
                    .map_or_else(|| text!("{ancestor_id}"), |a| a.label.clone());
                meta.code_source = CodeSourceState::FollowingAncestor { ancestor_id, ancestor_title };
            } else {
                meta.code_source = CodeSourceState::FollowingMain;
            }
            meta.offered_tools = agent
                .tools
                .iter()
                .map(|tool| AgentToolSpec {
                    name: tool.name.clone(),
                    description: tool.description.clone(),
                    args_hint: Str::empty(),
                })
                .collect();
        }
        self.sync_colony_inbox_entries();
    }

    /// Applies one typed [`ColonyDeskDirective`] sent from `ViewerBridge` (`PatchStage` / `InboxStage`) or
    /// `AgentBridge` (direct `0`-token `/` tool invocation).
    pub fn apply_colony_directive(
        &mut self,
        directive: ColonyDeskDirective,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match directive {
            ColonyDeskDirective::FocusAgentChat { agent_id, from_label } => {
                self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)?;
                self.drawer_tab = DrawerTab::Chat;
                self.queue_open = false;
                if !self.right_panel_open() {
                    self.enter_direct_mode(turn)?;
                }
                if !from_label.is_empty() {
                    self.drawer_cache.inbox.return_bar = crate::inbox::InboxReturnBar::Active { from_label };
                }
            }
            ColonyDeskDirective::FocusAgentCode { agent_id } => {
                self.open_agent_code_stage(turn, u64::from(agent_id.raw()))?;
            }
            ColonyDeskDirective::FocusActorChat { path, from_label } => {
                if let Some(agent_id) =
                    self.stage_hub.colony.agents.iter().find(|agent| agent.path == path).map(|agent| agent.agent_id)
                {
                    self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)?;
                    self.drawer_tab = DrawerTab::Chat;
                    self.queue_open = false;
                    if !self.right_panel_open() {
                        self.enter_direct_mode(turn)?;
                    }
                    if !from_label.is_empty() {
                        self.drawer_cache.inbox.return_bar = crate::inbox::InboxReturnBar::Active { from_label };
                    }
                }
            }
            ColonyDeskDirective::FocusActorCode { path } => {
                if let Some(agent_id) =
                    self.stage_hub.colony.agents.iter().find(|agent| agent.path == path).map(|agent| agent.agent_id)
                {
                    self.open_agent_code_stage(turn, u64::from(agent_id.raw()))?;
                }
            }
            ColonyDeskDirective::OpenHumanCode => {
                self.open_human_code(turn)?;
            }
            ColonyDeskDirective::ToolResult(result) => {
                let now_secs = turn.wall_time().secs();
                self.wall_now_secs = now_secs;
                let status = if result.succeeded {
                    "ok"
                } else {
                    "error"
                };
                self.thread.notice(
                    text!("`/{}` ({status}, 0 tokens): {}", result.tool_name.as_str(), result.output.as_str()),
                    now_secs,
                );
            }
        }
        Ok(())
    }

    fn send_colony_settings_update(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let settings = &self.drawer_cache.colony.settings;
        let ephemeral_auto_archive_seconds = match settings.ephemeral_auto_archive {
            EphemeralAutoArchive::Minutes5 => Some(300),
            EphemeralAutoArchive::Minutes15 => Some(900),
            EphemeralAutoArchive::Hour1 => Some(3600),
            EphemeralAutoArchive::Manual => None,
        };
        let compact_after_tokens = settings.model_ttl_rules.first().map(|r| match r.compaction {
            CompactionThreshold::Percent60 => 60_000,
            CompactionThreshold::Percent75 => 75_000,
            CompactionThreshold::Percent85 => 85_000,
            CompactionThreshold::Off => 0,
        });
        let idle_hibernate_seconds = settings.model_ttl_rules.first().map(|r| match r.idle_cache_ttl {
            IdleCacheTtl::Minutes5 => 300,
            IdleCacheTtl::Minutes15 => 900,
            IdleCacheTtl::Hour1 => 3600,
        });
        self.send_stage_command(
            &StageBusCommand::Colony(StageColonyAction::UpdateSettings {
                max_spawn_depth: settings.max_depth,
                max_autonomous_hops: settings.autonomous_turn_cap,
                ephemeral_auto_archive_seconds,
                compact_after_tokens,
                idle_hibernate_seconds,
            }),
            turn,
        )
    }

    /// Registers or updates colony metadata for `agent_id` (used by live sync and tests).
    pub fn register_colony_agent_meta(&mut self, meta: AgentColonyMeta) {
        self.drawer_cache.colony.set_meta(meta);
    }

    /// Resolves the effective [`AgentLifecycleState`] for `summary`.
    #[must_use]
    pub fn agent_lifecycle_state(&self, summary: &StageAgentSummary) -> AgentLifecycleState {
        if let Some(meta) = self.drawer_cache.colony.meta_for(summary.id) {
            if let Some(explicit) = meta.lifecycle_override {
                if let AgentLifecycleState::Done { .. } = explicit {
                    if self.active_agent.is_agent(summary.id) {
                        if let Some(full) = self.drawer_cache.colony.settings.ephemeral_auto_archive.duration_seconds()
                        {
                            return AgentLifecycleState::Done { remaining_seconds: full };
                        }
                    }
                }
                return explicit;
            }
        }
        match summary.phase {
            StageAgentPhase::Running => AgentLifecycleState::Thinking,
            StageAgentPhase::Faulted => AgentLifecycleState::Error,
            StageAgentPhase::Stopped => AgentLifecycleState::Paused,
            StageAgentPhase::Idle => AgentLifecycleState::Resting,
        }
    }

    /// Resolves the [`AgentPersistence`] (`Persistent` vs `Ephemeral`) for `agent_id`.
    #[must_use]
    pub fn agent_persistence(&self, agent_id: AgentId) -> AgentPersistence {
        self.drawer_cache.colony.meta_for(agent_id).map_or(AgentPersistence::Persistent, |meta| meta.persistence)
    }

    /// Returns the supervising parent agent id for `agent_id`, if this agent is a spawned child.
    #[must_use]
    pub fn agent_parent_id(&self, agent_id: AgentId) -> Option<AgentId> {
        self.drawer_cache.colony.meta_for(agent_id).and_then(|meta| meta.parent_id)
    }

    /// Direct active child agents supervised by `parent_id`.
    #[must_use]
    pub fn direct_child_agents(&self, parent_id: AgentId) -> Vec<&StageAgentSummary> {
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| {
                agent.roster != StageAgentRoster::Archived
                    && agent.roster != StageAgentRoster::Deleted
                    && self.agent_parent_id(agent.id) == Some(parent_id)
            })
            .collect()
    }

    /// Collects `root_id` and all transitive descendants in supervision order (bounded against cycles).
    #[must_use]
    pub fn agent_subtree_ids(&self, root_id: AgentId) -> Vec<AgentId> {
        let mut out = vec![root_id];
        let mut cursor = 0_usize;
        while cursor < out.len() && out.len() < 128 {
            let current = out[cursor];
            cursor += 1;
            for child in self.direct_child_agents(current) {
                if !out.contains(&child.id) {
                    out.push(child.id);
                }
            }
        }
        out
    }

    /// Highest-priority attention level (`Error > NeedsYou > Thinking`) bubbling onto a collapsed parent agent.
    #[must_use]
    pub fn collapsed_agent_attention(&self, agent_id: AgentId) -> Option<AttentionLevel> {
        if !self.drawer_cache.colony.is_agent_collapsed(agent_id) {
            return None;
        }
        let mut highest: Option<AttentionLevel> = None;
        for descendant_id in self.agent_subtree_ids(agent_id).into_iter().skip(1) {
            if let Some(summary) = self.stage_hub.agents.iter().find(|a| a.id == descendant_id) {
                if let Some(level) = self.agent_lifecycle_state(summary).attention_level() {
                    highest = Some(highest.map_or(level, |prev| prev.max(level)));
                }
            }
        }
        highest
    }

    /// Highest-priority attention level bubbling onto a collapsed Project group row.
    #[must_use]
    pub fn collapsed_project_attention(&self, stage: StageId) -> Option<AttentionLevel> {
        if self.is_project_expanded(stage) {
            return None;
        }
        let mut highest: Option<AttentionLevel> = None;
        for agent in &self.stage_hub.agents {
            if matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted) {
                continue;
            }
            if !agent_matches_stage(agent.scope, stage) {
                continue;
            }
            if let Some(level) = self.agent_lifecycle_state(agent).attention_level() {
                highest = Some(highest.map_or(level, |prev| prev.max(level)));
            }
        }
        highest
    }

    /// Highest-priority attention level across the entire colony when the Left `Projects` sidebar is collapsed.
    #[must_use]
    pub fn collapsed_sidebar_attention(&self) -> Option<AttentionLevel> {
        if self.projects_sidebar_open() {
            return None;
        }
        let mut highest: Option<AttentionLevel> = None;
        for agent in &self.stage_hub.agents {
            if matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted) {
                continue;
            }
            if let Some(level) = self.agent_lifecycle_state(agent).attention_level() {
                highest = Some(highest.map_or(level, |prev| prev.max(level)));
            }
        }
        highest
    }

    /// Whether the `Projects` titlebar button should show a bubbled attention dot.
    #[must_use]
    pub fn show_projects_titlebar_attention_dot(&self) -> bool {
        self.collapsed_sidebar_attention().is_some() || self.other_stage_has_activity()
    }

    /// Color of the attention dot on the `Projects` titlebar button (`Error > NeedsYou > Thinking`).
    #[must_use]
    pub fn projects_titlebar_attention_colour(&self) -> Colour {
        self.collapsed_sidebar_attention().map_or_else(|| self.working_dot_colour(), |level| level.colour(self.theme))
    }

    /// Enforces ADR-0007 §2.2 strict project-only move invariant:
    /// Stages and root Agents move strictly between Project groups; dropping onto an Agent or Stage is rejected,
    /// child agents cannot be detached from their parent, and moving a root Agent carries its entire subtree.
    pub fn try_move_colony_node(
        &mut self,
        source: ColonyNodeId,
        target: ColonyNodeId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<MoveOutcome, Fault> {
        let ColonyNodeId::Project(target_stage) = target else {
            self.drawer_cache.colony.move_feedback = Str::from_static("Items can only be moved into a Project group");
            return Ok(MoveOutcome::RejectedNonProjectTarget);
        };
        let target_scope = stage_to_agent_scope(target_stage);

        match source {
            ColonyNodeId::Project(_) => {
                self.drawer_cache.colony.move_feedback = Str::from_static("Projects cannot be nested inside Projects");
                Ok(MoveOutcome::RejectedNonProjectTarget)
            }
            ColonyNodeId::Stage { project, tab } => {
                if project == target_stage {
                    return Ok(MoveOutcome::RejectedSameProject);
                }
                if let Some(tab_id) = tab {
                    if let Some(entry) = self.stage_hub.viewer.open_stages.iter_mut().find(|item| item.tab_id == tab_id)
                    {
                        entry.project = target_stage;
                    }
                    self.send_stage_command(
                        &StageBusCommand::Viewer(StageViewerAction::MoveStageTab { tab_id, project: target_stage }),
                        turn,
                    )?;
                    if self.active_stage_id() == project && self.active_lens == StageLens::StageTab(tab_id) {
                        let next = self.fallback_lens_after_close();
                        self.set_active_lens(next, turn)?;
                    }
                }
                self.ensure_project_expanded(target_stage);
                self.drawer_cache.colony.move_feedback = Str::empty();
                Ok(MoveOutcome::Moved { moved_agents: 0 })
            }
            ColonyNodeId::Agent(agent_id) => {
                if self.agent_parent_id(agent_id).is_some() {
                    self.drawer_cache.colony.move_feedback =
                        Str::from_static("Child agents stay nested under their parent supervisor");
                    return Ok(MoveOutcome::RejectedChildAgent);
                }
                let current_scope = match self.stage_hub.agents.iter().find(|a| a.id == agent_id) {
                    Some(agent) => agent.scope,
                    None => return Ok(MoveOutcome::NotFound),
                };
                if current_scope == target_scope {
                    return Ok(MoveOutcome::RejectedSameProject);
                }
                let subtree = self.agent_subtree_ids(agent_id);
                let mut moved_agents = 0_u32;
                for member_id in subtree {
                    if let Some(summary) = self.stage_hub.agents.iter_mut().find(|a| a.id == member_id) {
                        summary.scope = target_scope;
                        moved_agents += 1;
                    }
                    self.send_stage_command(
                        &StageBusCommand::Agent(StageAgentAction::Rescope { agent_id: member_id, scope: target_scope }),
                        turn,
                    )?;
                }
                self.ensure_project_expanded(target_stage);
                self.drawer_cache.colony.move_feedback = Str::empty();
                Ok(MoveOutcome::Moved { moved_agents })
            }
        }
    }

    /// Whether `project` currently holds any open stage tab, non-blank legacy project stage, live agent, or draft
    /// agent tab (used to skip the confirmation modal when deleting empty project folders).
    #[must_use]
    pub fn project_has_contents(&self, project: ProjectId) -> bool {
        let stage = StageId::Project(project);
        let has_open_stage_tab = self.stage_hub.viewer.open_stages.iter().any(|tab| tab.project == stage);
        let has_legacy_stage = self.stage_hub.stages.iter().any(|entry| entry.id == stage && !entry.is_blank);
        let has_live_agent = self.stage_hub.agents.iter().any(|agent| {
            agent.scope == StageAgentScope::Project(project)
                && !matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted)
        });
        let has_draft_agent = self.draft_agent_tabs.iter().any(|draft| draft.project == stage);
        has_open_stage_tab || has_legacy_stage || has_live_agent || has_draft_agent
    }

    /// Whether `stage` owns either the active open stage tab or the active chat agent (so a collapsed project row
    /// takes the selected fill when hiding an active child).
    #[must_use]
    pub fn project_has_active_child(&self, stage: StageId) -> bool {
        let active_stage_child =
            self.active_stage_id() == stage && matches!(self.active_lens, StageLens::App | StageLens::StageTab(_));
        if active_stage_child {
            return true;
        }
        self.active_agent_summary().is_some_and(|agent| agent_matches_stage(agent.scope, stage))
    }

    /// Deletes a user Project folder only: moves its open stage tabs and root agents (with subtrees) into ungrouped
    /// `General`, then removes the folder itself.
    pub fn delete_project_safely(&mut self, stage: StageId, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let Some(project) = stage.project() else {
            return Ok(false);
        };
        let root_agents: Vec<AgentId> = self
            .stage_hub
            .agents
            .iter()
            .filter(|agent| {
                agent.scope == StageAgentScope::Project(project)
                    && !matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted)
                    && self.agent_parent_id(agent.id).is_none()
            })
            .map(|agent| agent.id)
            .collect();
        let moved_any_agent = !root_agents.is_empty();
        for root_id in root_agents {
            let _ =
                self.try_move_colony_node(ColonyNodeId::Agent(root_id), ColonyNodeId::Project(StageId::Void), turn)?;
        }
        let stage_tabs: Vec<StageTabId> =
            self.stage_hub.viewer.open_stages.iter().filter(|tab| tab.project == stage).map(|tab| tab.tab_id).collect();
        let moved_any_stage = !stage_tabs.is_empty();
        for tab_id in stage_tabs {
            if let Some(tab) = self.stage_hub.viewer.open_stages.iter_mut().find(|item| item.tab_id == tab_id) {
                tab.project = StageId::Void;
            }
            self.send_stage_command(
                &StageBusCommand::Viewer(StageViewerAction::MoveStageTab { tab_id, project: StageId::Void }),
                turn,
            )?;
        }
        if moved_any_agent || moved_any_stage {
            self.ensure_project_expanded(StageId::Void);
        }
        self.set_project_roster(project, ProjectRosterState::Deleted, turn)?;
        if self.active_stage_id() == stage {
            let fallback = self
                .all_project_entries()
                .into_iter()
                .map(|(id, _, _)| id)
                .find(|&id| id != stage && !self.is_stage_archived(id) && !self.is_stage_deleted(id))
                .unwrap_or(StageId::Void);
            self.select_stage(fallback, turn)?;
        }
        Ok(true)
    }

    /// Destructively deletes a user Project folder along with its contents: closes its open stage tabs, archives its
    /// agents, and deletes the project folder.
    pub fn delete_project_with_contents(&mut self, stage: StageId, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let Some(project) = stage.project() else {
            return Ok(false);
        };
        self.stage_hub.viewer.open_stages.retain(|tab| tab.project != stage);
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::CloseProjectStageTabs {
                pane: PaneId::PRIMARY,
                project: stage,
            }),
            turn,
        )?;
        self.archive_project_scoped_agents(project, turn)?;
        self.set_project_roster(project, ProjectRosterState::Deleted, turn)?;
        if self.active_stage_id() == stage {
            let fallback = self
                .all_project_entries()
                .into_iter()
                .map(|(id, _, _)| id)
                .find(|&id| id != stage && !self.is_stage_archived(id) && !self.is_stage_deleted(id))
                .unwrap_or(StageId::Void);
            self.select_stage(fallback, turn)?;
        }
        Ok(true)
    }

    /// Projects child Stages and nested Agents beneath `stage` for the unified left tree.
    /// Returns `(tab_id, disambiguated_label)` pairs (`Pong`, `Pong 2`, …) shared 1-to-1 between the Left Sidebar
    /// tree and Center `LensStrip` stage tabs for `project`.
    #[must_use]
    pub fn disambiguated_stage_tabs_for_project(&self, project: StageId) -> Vec<(StageTabId, Str)> {
        let mut seen_counts: std::collections::BTreeMap<Str, u32> = std::collections::BTreeMap::new();
        self.stage_hub
            .viewer
            .open_stages
            .iter()
            .filter(|tab| tab.project == project)
            .map(|tab| {
                let count = seen_counts.entry(tab.title.clone()).or_insert(0);
                *count = count.saturating_add(1);
                let label = if *count > 1 {
                    text!("{} {}", tab.title.as_str(), *count)
                } else {
                    tab.title.clone()
                };
                (tab.tab_id, label)
            })
            .collect()
    }

    pub fn colony_children_for(&self, stage: StageId, project_index: u64) -> Vec<ColonyTreeChildItem> {
        if !self.is_project_expanded(stage) {
            return Vec::new();
        }
        let mut rows = Vec::new();
        let active_stage = self.active_stage_id();
        let has_move_targets = !self.move_destination_projects_for(stage).is_empty();

        if let Some(project_id) = stage.project() {
            if let Some(st) = self.stage_hub.stages.iter().find(|s| s.id == stage) {
                if !st.is_blank {
                    let selected = active_stage == stage && self.active_lens == StageLens::App;
                    let title = if st.title.is_empty() {
                        project_id.codename()
                    } else {
                        st.title.clone()
                    };
                    rows.push(ColonyTreeChildItem {
                        key: (1_u64 << 56) | u64::from(project_id.number()),
                        is_stage: true,
                        is_agent: false,
                        stage_tab_id: 0,
                        agent_id: 0,
                        project_index,
                        title,
                        selected,
                        indent_pixels: 18.0,
                        show_guide: true,
                        has_children: false,
                        expanded: false,
                        icon: marks::stage_square(),
                        icon_colour: if selected {
                            styles::chrome(self.theme).dot_active
                        } else {
                            styles::chrome(self.theme).ink_muted
                        },
                        motion: marks::MarkMotion::Static,
                        status_tooltip: Str::from_static("Stage — open stage tab"),
                        show_attention_dot: false,
                        attention_dot_colour: Colour::CLEAR,
                        meta: Str::empty(),
                        has_meta: false,
                        can_keep: false,
                        is_running: false,
                        is_paused: false,
                        can_move: false,
                        renaming: false,
                    });
                }
            }
        }

        for (tab_id, title) in self.disambiguated_stage_tabs_for_project(stage) {
            let selected = active_stage == stage && self.active_lens == StageLens::StageTab(tab_id);
            rows.push(ColonyTreeChildItem {
                key: (2_u64 << 56) | tab_id.0,
                is_stage: true,
                is_agent: false,
                stage_tab_id: tab_id.0,
                agent_id: 0,
                project_index,
                title,
                selected,
                indent_pixels: 18.0,
                show_guide: true,
                has_children: false,
                expanded: false,
                icon: marks::stage_square(),
                icon_colour: if selected {
                    styles::chrome(self.theme).dot_active
                } else {
                    styles::chrome(self.theme).ink_muted
                },
                motion: marks::MarkMotion::Static,
                status_tooltip: Str::from_static("Stage — open stage tab"),
                show_attention_dot: false,
                attention_dot_colour: Colour::CLEAR,
                meta: Str::empty(),
                has_meta: false,
                can_keep: false,
                is_running: false,
                is_paused: false,
                can_move: has_move_targets,
                renaming: false,
            });
        }

        let root_agents: Vec<&StageAgentSummary> = self
            .stage_hub
            .agents
            .iter()
            .filter(|agent| {
                !matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted)
                    && agent_matches_stage(agent.scope, stage)
                    && self.agent_parent_id(agent.id).is_none()
            })
            .collect();

        for root in root_agents {
            self.push_agent_tree_rows(root, project_index, 1, has_move_targets, &mut rows);
        }

        rows
    }

    /// All active destination projects (including `General`) other than `current`, excluding archived, deleted, and
    /// rebuilding projects.
    #[must_use]
    pub fn move_destination_projects_for(&self, current: StageId) -> Vec<ColonyMoveTargetItem> {
        self.all_project_entries()
            .into_iter()
            .enumerate()
            .filter_map(|(idx, (id, title, _))| {
                if id == current || self.is_stage_archived(id) || self.is_stage_deleted(id) {
                    return None;
                }
                if id.project().is_some_and(|p| self.is_stage_rebuilding(p)) {
                    return None;
                }
                Some(ColonyMoveTargetItem { project_index: idx as u64, label: title })
            })
            .collect()
    }

    fn push_agent_tree_rows(
        &self,
        agent: &StageAgentSummary,
        project_index: u64,
        depth: u16,
        has_move_targets: bool,
        out: &mut Vec<ColonyTreeChildItem>,
    ) {
        if depth > 8 {
            return;
        }
        let children = self.direct_child_agents(agent.id);
        let has_children = !children.is_empty();
        let expanded = !self.drawer_cache.colony.is_agent_collapsed(agent.id);
        let lifecycle = self.agent_lifecycle_state(agent);
        let persistence = self.agent_persistence(agent.id);
        let attention = self.collapsed_agent_attention(agent.id);
        let countdown = lifecycle.countdown_label();
        let selected = self.active_agent.is_agent(agent.id);
        let indent_pixels = f32::from(depth.min(6)).mul_add(12.0, 6.0);
        let is_root = depth <= 1;

        out.push(ColonyTreeChildItem {
            key: COLONY_AGENT_ROW_KEY_TAG | u64::from(agent.id.raw()),
            is_stage: false,
            is_agent: true,
            stage_tab_id: 0,
            agent_id: u64::from(agent.id.raw()),
            project_index,
            title: agent.title.clone(),
            selected,
            indent_pixels,
            show_guide: depth >= 1,
            has_children,
            expanded,
            icon: lifecycle.icon(persistence),
            icon_colour: lifecycle.colour(self.theme),
            motion: lifecycle.motion(),
            status_tooltip: Str::from_static(lifecycle.tooltip_label(persistence)),
            show_attention_dot: attention.is_some(),
            attention_dot_colour: attention.map_or(Colour::CLEAR, |lvl| lvl.colour(self.theme)),
            has_meta: !countdown.is_empty(),
            meta: countdown,
            can_keep: persistence == AgentPersistence::Ephemeral,
            is_running: matches!(lifecycle, AgentLifecycleState::Thinking),
            is_paused: matches!(lifecycle, AgentLifecycleState::Paused),
            can_move: is_root && has_move_targets,
            renaming: self.agent_rename.is_editing_agent(agent.id),
        });

        if has_children && expanded {
            for child in children {
                self.push_agent_tree_rows(child, project_index, depth + 1, false, out);
            }
        }
    }

    /// Searchable archived agents displayed in the quiet Archive footer.
    #[must_use]
    pub fn archived_agent_items(&self) -> Vec<ArchivedAgentItem> {
        let query = self.drawer_cache.colony.archive_search.as_str().trim().to_ascii_lowercase();
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| agent.roster == StageAgentRoster::Archived)
            .filter(|agent| query.is_empty() || agent.title.as_str().to_ascii_lowercase().contains(query.as_str()))
            .map(|agent| ArchivedAgentItem {
                id: u64::from(agent.id.raw()),
                title: agent.title.clone(),
                scope_label: self.scope_display_label(agent.scope),
                active: self.active_agent.is_agent(agent.id),
            })
            .collect()
    }

    /// Total count of archived agents + archived projects shown in the `Archive (N)` footer button.
    #[must_use]
    pub fn total_archived_count(&self) -> usize {
        let agents = self.stage_hub.agents.iter().filter(|a| a.roster == StageAgentRoster::Archived).count();
        agents + self.archived_project_count()
    }

    #[must_use]
    pub fn has_any_archived_entries(&self) -> bool {
        self.total_archived_count() > 0
    }

    #[must_use]
    pub fn show_archived_drawer(&self) -> bool {
        self.archived_section_open && self.has_any_archived_entries()
    }

    #[must_use]
    pub fn archive_search_string(&self) -> String {
        String::from(self.drawer_cache.colony.archive_search.as_str())
    }

    #[must_use]
    pub fn scope_display_label(&self, scope: StageAgentScope) -> Str {
        match scope {
            StageAgentScope::General => Str::from_static("Top Level"),
            StageAgentScope::Project(project) => stage_display_name(StageId::Project(project), &self.stage_hub.stages),
        }
    }

    /// Active agent title shown inside the Chat header's `<Agent> ▾` switcher button.
    #[must_use]
    pub fn active_agent_switcher_label(&self) -> Str {
        if self.active_agent.is_none() {
            return Str::from_static("Select agent");
        }
        if let Some(draft) = self.active_draft_tab() {
            return draft.title.clone();
        }
        if let Some(agent) = self.active_agent_summary() {
            return agent.title.clone();
        }
        if self.active_agent.is_main() {
            return Str::from_static("Main");
        }
        Str::from_static("Select agent")
    }

    /// Lifecycle icon shown inside the Chat header's `<Agent> ▾` switcher button.
    #[must_use]
    pub fn active_agent_switcher_icon(&self) -> SvgSource {
        if let Some(agent) = self.active_agent_summary() {
            return self.agent_lifecycle_state(agent).icon(self.agent_persistence(agent.id));
        }
        if self.is_waiting() {
            marks::agent_thinking()
        } else {
            marks::agent_persistent()
        }
    }

    /// Targeted animation mode for the Chat header's `<Agent> ▾` switcher icon.
    #[must_use]
    pub fn active_agent_switcher_motion(&self) -> marks::MarkMotion {
        if let Some(agent) = self.active_agent_summary() {
            return self.agent_lifecycle_state(agent).motion();
        }
        if self.is_active_chat_running() {
            marks::MarkMotion::Spin
        } else {
            marks::MarkMotion::Static
        }
    }

    /// Lifecycle icon color shown inside the Chat header's `<Agent> ▾` switcher button.
    #[must_use]
    pub fn active_agent_switcher_icon_colour(&self) -> Colour {
        if let Some(agent) = self.active_agent_summary() {
            return self.agent_lifecycle_state(agent).colour(self.theme);
        }
        if self.is_waiting() {
            styles::chrome(self.theme).dot_working
        } else {
            styles::chrome(self.theme).ink_muted
        }
    }

    /// Tooltip copy explaining the active agent's lifecycle icon inside the Chat header switcher.
    #[must_use]
    pub fn active_agent_switcher_tooltip(&self) -> Str {
        if let Some(agent) = self.active_agent_summary() {
            let lifecycle = self.agent_lifecycle_state(agent);
            let persistence = self.agent_persistence(agent.id);
            return Str::from_static(lifecycle.tooltip_label(persistence));
        }
        let lifecycle = if self.is_waiting() {
            AgentLifecycleState::Thinking
        } else {
            AgentLifecycleState::Resting
        };
        Str::from_static(lifecycle.tooltip_label(AgentPersistence::Persistent))
    }

    /// Whether `scope` belongs to `General` or a currently live (non-archived, non-deleted) project.
    #[must_use]
    pub fn agent_belongs_to_live_scope(&self, scope: StageAgentScope) -> bool {
        match scope {
            StageAgentScope::General => true,
            StageAgentScope::Project(project) => {
                let stage = StageId::Project(project);
                let live_roster = !self.is_stage_archived(stage) && !self.is_stage_deleted(stage);
                let exists = self.all_project_entries().iter().any(|(id, _, _)| *id == stage);
                live_roster && exists
            }
        }
    }

    /// Whether `agent_id` currently has a visible row in the left Projects Sidebar tree.
    #[must_use]
    pub fn is_agent_visible_in_projects_sidebar(&self, agent_id: AgentId) -> bool {
        if !self.projects_sidebar_visible() {
            return false;
        }
        let Some(agent) = self.stage_hub.agents.iter().find(|entry| entry.id == agent_id) else {
            return false;
        };
        if matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted) {
            return false;
        }
        if !self.agent_belongs_to_live_scope(agent.scope) {
            return false;
        }
        let stage = match agent.scope {
            StageAgentScope::General => StageId::Void,
            StageAgentScope::Project(project) => StageId::Project(project),
        };
        if !self.is_project_expanded(stage) {
            return false;
        }
        let mut cursor = self.agent_parent_id(agent_id);
        let mut depth = 0_u8;
        while let Some(parent_id) = cursor {
            if depth >= 8 || self.drawer_cache.colony.is_agent_collapsed(parent_id) {
                return false;
            }
            cursor = self.agent_parent_id(parent_id);
            depth += 1;
        }
        true
    }

    /// Whether the contextual `Keep` hairline button should show in the Chat header (ephemeral active agent).
    #[must_use]
    pub fn show_chat_keep_btn(&self) -> bool {
        self.active_agent_summary().is_some_and(|agent| {
            agent.roster != StageAgentRoster::Archived
                && self.agent_persistence(agent.id) == AgentPersistence::Ephemeral
        })
    }

    /// Whether the contextual `Restore` hairline button should show in the Chat header (archived active agent).
    #[must_use]
    pub fn show_chat_restore_btn(&self) -> bool {
        self.active_agent_summary().is_some_and(|agent| agent.roster == StageAgentRoster::Archived)
    }

    /// Search string inside the Chat header's searchable Agent tree switcher popover.
    #[must_use]
    pub fn agent_switcher_search_string(&self) -> String {
        String::from(self.drawer_cache.colony.switcher_search.as_str())
    }

    /// Full-colony searchable Agent tree rows for the Chat header's `<Agent> ▾` switcher popover.
    #[must_use]
    pub fn agent_switcher_tree_items(&self) -> Vec<AgentSwitcherRowItem> {
        let query = self.drawer_cache.colony.switcher_search.as_str().trim().to_ascii_lowercase();
        let mut out = Vec::new();
        let mut key_seq = 1_u64;

        for (stage_id, project_title, _) in self.all_project_entries() {
            if self.is_stage_archived(stage_id) || self.is_stage_deleted(stage_id) {
                continue;
            }
            let roots: Vec<&StageAgentSummary> = self
                .stage_hub
                .agents
                .iter()
                .filter(|agent| {
                    !matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted)
                        && agent_matches_stage(agent.scope, stage_id)
                        && self.agent_parent_id(agent.id).is_none()
                })
                .collect();
            let mut group_rows = Vec::new();
            for root in roots {
                self.collect_switcher_agent_rows(root, 0, &query, &mut key_seq, &mut group_rows);
            }
            for draft in self.draft_agent_tabs.iter().filter(|d| d.project == stage_id) {
                let matches = query.is_empty() || draft.title.as_str().to_ascii_lowercase().contains(query.as_str());
                if matches {
                    let key = DRAFT_TAB_TAG | draft.id;
                    group_rows.push(AgentSwitcherRowItem {
                        key,
                        is_header: false,
                        agent_id: key,
                        label: draft.title.clone(),
                        has_meta: true,
                        scope_meta: Str::from_static("Draft"),
                        indent_pixels: 6.0,
                        active: self.active_agent == ActiveAgent::Draft(draft.id),
                        icon: marks::agent_ephemeral(),
                        icon_colour: styles::chrome(self.theme).ink_muted,
                        motion: marks::MarkMotion::Static,
                    });
                }
            }
            if !group_rows.is_empty() {
                key_seq += 1;
                out.push(AgentSwitcherRowItem {
                    key: (1_u64 << 50) | key_seq,
                    is_header: true,
                    agent_id: 0,
                    label: project_title,
                    scope_meta: Str::empty(),
                    has_meta: false,
                    indent_pixels: 4.0,
                    active: false,
                    icon: marks::stage_square(),
                    icon_colour: Colour::CLEAR,
                    motion: marks::MarkMotion::Static,
                });
                out.extend(group_rows);
            }
        }

        out
    }

    fn collect_switcher_agent_rows(
        &self,
        agent: &StageAgentSummary,
        depth: u16,
        query: &str,
        key_seq: &mut u64,
        out: &mut Vec<AgentSwitcherRowItem>,
    ) {
        if depth > 8 {
            return;
        }
        let matches = query.is_empty() || agent.title.as_str().to_ascii_lowercase().contains(query);
        let lifecycle = self.agent_lifecycle_state(agent);
        let persistence = self.agent_persistence(agent.id);
        if matches {
            *key_seq += 1;
            let meta = Str::from_static(lifecycle.status_label());
            out.push(AgentSwitcherRowItem {
                key: u64::from(agent.id.raw()),
                is_header: false,
                agent_id: u64::from(agent.id.raw()),
                label: agent.title.clone(),
                has_meta: !matches!(lifecycle, AgentLifecycleState::Resting),
                scope_meta: meta,
                indent_pixels: f32::from(depth.min(6)).mul_add(12.0, 6.0),
                active: self.active_agent.is_agent(agent.id),
                icon: lifecycle.icon(persistence),
                icon_colour: lifecycle.colour(self.theme),
                motion: lifecycle.motion(),
            });
        }
        for child in self.direct_child_agents(agent.id) {
            self.collect_switcher_agent_rows(child, depth + 1, query, key_seq, out);
        }
    }

    /// Builds the ordered ancestor chain `[root, ..., parent, current]` for the active agent.
    #[must_use]
    pub fn active_agent_ancestor_chain(&self) -> Vec<AgentId> {
        let Some(current_id) = self.active_agent.agent_id() else {
            return Vec::new();
        };
        let mut chain = vec![current_id];
        let mut cursor = current_id;
        while let Some(parent_id) = self.agent_parent_id(cursor) {
            if chain.contains(&parent_id) || chain.len() >= 16 {
                break;
            }
            chain.push(parent_id);
            cursor = parent_id;
        }
        chain.reverse();
        chain
    }

    /// Whether the single-line collapsible hierarchy trail should display beneath the Chat header.
    #[must_use]
    pub fn show_agent_hierarchy_trail(&self) -> bool {
        let Some(current_id) = self.active_agent.agent_id() else {
            return false;
        };
        self.agent_parent_id(current_id).is_some() || !self.direct_child_agents(current_id).is_empty()
    }

    #[must_use]
    pub fn hierarchy_show_root(&self) -> bool {
        self.active_agent_ancestor_chain().len() >= 2
    }

    #[must_use]
    pub fn hierarchy_root_id(&self) -> u64 {
        self.active_agent_ancestor_chain().first().map_or(0, |id| u64::from(id.raw()))
    }

    #[must_use]
    pub fn hierarchy_root_label(&self) -> Str {
        self.active_agent_ancestor_chain().first().map_or_else(Str::empty, |id| self.agent_title_by_id(*id))
    }

    /// Whether the hierarchy trail collapses middle ancestors into a clickable `…` popover (depth >= 4).
    #[must_use]
    pub fn hierarchy_has_collapsed_middle(&self) -> bool {
        self.active_agent_ancestor_chain().len() >= 4
    }

    /// Collapsed middle ancestors between `Root` and `Parent` for the clickable `…` popover.
    #[must_use]
    pub fn hierarchy_collapsed_middle_items(&self) -> Vec<HierarchyAgentOption> {
        let chain = self.active_agent_ancestor_chain();
        if chain.len() < 4 {
            return Vec::new();
        }
        chain[1..chain.len() - 2].iter().map(|id| self.hierarchy_option_for(*id)).collect()
    }

    #[must_use]
    pub fn hierarchy_show_parent(&self) -> bool {
        self.active_agent_ancestor_chain().len() >= 3
    }

    #[must_use]
    pub fn hierarchy_parent_id(&self) -> u64 {
        let chain = self.active_agent_ancestor_chain();
        if chain.len() >= 3 {
            u64::from(chain[chain.len() - 2].raw())
        } else {
            0
        }
    }

    #[must_use]
    pub fn hierarchy_parent_label(&self) -> Str {
        let chain = self.active_agent_ancestor_chain();
        if chain.len() >= 3 {
            self.agent_title_by_id(chain[chain.len() - 2])
        } else {
            Str::empty()
        }
    }

    #[must_use]
    pub fn hierarchy_current_label(&self) -> Str {
        self.active_agent_ancestor_chain().last().map_or_else(Str::empty, |id| self.agent_title_by_id(*id))
    }

    /// Siblings of the active agent (for the trailing `›` popover).
    #[must_use]
    pub fn hierarchy_current_siblings(&self) -> Vec<HierarchyAgentOption> {
        let Some(current_id) = self.active_agent.agent_id() else {
            return Vec::new();
        };
        let Some(parent_id) = self.agent_parent_id(current_id) else {
            return Vec::new();
        };
        self.direct_child_agents(parent_id).into_iter().map(|agent| self.hierarchy_option_for(agent.id)).collect()
    }

    /// Direct children of the active agent (for the `[ N children ▾ ]` dropdown).
    #[must_use]
    pub fn hierarchy_direct_children(&self) -> Vec<HierarchyAgentOption> {
        let Some(current_id) = self.active_agent.agent_id() else {
            return Vec::new();
        };
        self.direct_child_agents(current_id).into_iter().map(|agent| self.hierarchy_option_for(agent.id)).collect()
    }

    #[must_use]
    pub fn hierarchy_has_children(&self) -> bool {
        !self.hierarchy_direct_children().is_empty()
    }

    #[must_use]
    pub fn hierarchy_children_label(&self) -> Str {
        let count = self.hierarchy_direct_children().len();
        if count == 1 {
            Str::from_static("1 child")
        } else {
            text!("{count} children")
        }
    }

    fn hierarchy_option_for(&self, id: AgentId) -> HierarchyAgentOption {
        let summary = self.stage_hub.agents.iter().find(|a| a.id == id);
        let lifecycle = summary.map_or(AgentLifecycleState::Resting, |s| self.agent_lifecycle_state(s));
        let persistence = self.agent_persistence(id);
        HierarchyAgentOption {
            id: u64::from(id.raw()),
            title: self.agent_title_by_id(id),
            active: self.active_agent.is_agent(id),
            icon: lifecycle.icon(persistence),
            icon_colour: lifecycle.colour(self.theme),
            motion: lifecycle.motion(),
        }
    }

    #[must_use]
    pub fn agent_title_by_id(&self, id: AgentId) -> Str {
        self.stage_hub
            .agents
            .iter()
            .find(|a| a.id == id)
            .map_or_else(|| text!("Agent {}", id.raw()), |a| a.title.clone())
    }

    /// Always-visible Code Source filename for the active agent (`default_agent.rs`, `watchdog.rs`, etc.).
    #[must_use]
    pub fn active_code_source_file_short(&self) -> Str {
        let full = self.active_code_source_file();
        let short = full.as_str().rsplit('/').next().unwrap_or(full.as_str());
        Str::copy_str(short)
    }

    #[must_use]
    pub fn active_code_source_file(&self) -> Str {
        if let Some(agent_id) = self.active_agent.agent_id() {
            if let Some(meta) = self.drawer_cache.colony.meta_for(agent_id) {
                return meta.source_file.clone();
            }
        }
        Str::from_static("guests/agents/src/default_agent.rs")
    }

    #[must_use]
    pub fn active_code_source_state(&self) -> CodeSourceState {
        if let Some(agent_id) = self.active_agent.agent_id() {
            if let Some(meta) = self.drawer_cache.colony.meta_for(agent_id) {
                return meta.code_source.clone();
            }
        }
        CodeSourceState::FollowingMain
    }

    #[must_use]
    pub fn active_code_source_state_label(&self) -> Str {
        text!("· {}", self.active_code_source_state().strip_label().as_str())
    }

    #[must_use]
    pub fn active_code_source_is_override(&self) -> bool {
        self.active_code_source_state().is_local_override()
    }

    /// Whether the Code Stage tab is currently open in the Center `LensStrip`.
    #[must_use]
    pub fn has_open_code_stage(&self) -> bool {
        self.drawer_cache.colony.open_code_agent.is_some()
    }

    #[must_use]
    pub fn is_code_lens_active(&self) -> bool {
        matches!(self.active_lens, StageLens::Code { .. }) && self.has_open_code_stage()
    }

    #[must_use]
    pub fn show_code_stage_surface(&self) -> bool {
        self.is_code_lens_active()
    }

    #[must_use]
    pub fn code_stage_tab_label(&self) -> Str {
        let Some(agent_id) = self.drawer_cache.colony.open_code_agent else {
            return Str::from_static("Code");
        };
        if let Some(meta) = self.drawer_cache.colony.meta_for(agent_id) {
            let short = meta.source_file.as_str().rsplit('/').next().unwrap_or(meta.source_file.as_str());
            return Str::copy_str(short);
        }
        text!("{}.rs", sanitize_slug(self.agent_title_by_id(agent_id).as_str()))
    }

    #[must_use]
    pub fn code_stage_header_title(&self) -> Str {
        let Some(agent_id) = self.drawer_cache.colony.open_code_agent else {
            return Str::from_static("default_agent.rs");
        };
        self.drawer_cache
            .colony
            .meta_for(agent_id)
            .map_or_else(|| Str::from_static("guests/agents/src/default_agent.rs"), |m| m.source_file.clone())
    }

    #[must_use]
    pub fn code_stage_inheritance_label(&self) -> Str {
        let Some(agent_id) = self.drawer_cache.colony.open_code_agent else {
            return Str::from_static("Following main");
        };
        self.drawer_cache
            .colony
            .meta_for(agent_id)
            .map_or_else(|| Str::from_static("Following main"), |m| m.code_source.strip_label())
    }

    #[must_use]
    pub fn code_stage_is_override(&self) -> bool {
        self.drawer_cache
            .colony
            .open_code_agent
            .and_then(|id| self.drawer_cache.colony.meta_for(id))
            .is_some_and(|m| m.code_source.is_local_override())
    }

    /// Plain-language read-only guidance shown above the `CodeStage` source card.
    #[must_use]
    pub fn code_stage_guidance_label(&self) -> &'static str {
        if self.code_stage_is_override() {
            "Read-only inspector · This agent owns self-edits, hot-swaps, and promotions on its local codeBranch."
        } else {
            "Read-only inspector · Inheriting canonical source until this agent edits its own codeBranch."
        }
    }

    #[must_use]
    pub fn code_stage_body_text(&self) -> Str {
        let Some(agent_id) = self.drawer_cache.colony.open_code_agent else {
            return default_agent_source_stub("DefaultAgent");
        };
        self.drawer_cache
            .colony
            .meta_for(agent_id)
            .map_or_else(|| default_agent_source_stub("DefaultAgent"), |m| m.source_body.clone())
    }

    /// Real offered tools for the active agent (empty unless the agent actually exposes live tools).
    #[must_use]
    pub fn active_agent_offered_tools(&self) -> Vec<AgentToolSpec> {
        if let Some(agent_id) = self.active_agent.agent_id() {
            if let Some(meta) = self.drawer_cache.colony.meta_for(agent_id) {
                return meta.offered_tools.clone();
            }
        }
        Vec::new()
    }

    /// Matching `/` tool autocomplete suggestions when the composer draft starts with `/`.
    #[must_use]
    pub fn slash_tool_suggestions(&self) -> Vec<SlashToolSuggestionItem> {
        let draft = self.state.draft();
        let trimmed = draft.trim_start();
        if !trimmed.starts_with('/') || trimmed.contains('\n') {
            return Vec::new();
        }
        let needle =
            trimmed.strip_prefix('/').unwrap_or("").split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        let mut all = self.active_agent_offered_tools();
        all.push(AgentToolSpec {
            name: Str::from_static("compact"),
            description: Str::from_static("Summarize conversation history"),
            args_hint: Str::empty(),
        });
        all.push(AgentToolSpec {
            name: Str::from_static("hibernate"),
            description: Str::from_static("Pause idle agent subprocess"),
            args_hint: Str::empty(),
        });
        let filtered: Vec<AgentToolSpec> = all
            .into_iter()
            .filter(|spec| needle.is_empty() || spec.name.as_str().to_ascii_lowercase().starts_with(needle.as_str()))
            .take(6)
            .collect();
        let selected_idx = if filtered.is_empty() {
            0
        } else {
            self.drawer_cache.colony.slash_palette_selected.min(filtered.len() - 1)
        };
        filtered
            .into_iter()
            .enumerate()
            .map(|(idx, spec)| SlashToolSuggestionItem {
                id: idx as u64,
                slash_name: text!("/{}", spec.name.as_str()),
                description: spec.description,
                insert_text: if spec.args_hint.is_empty() {
                    text!("/{}", spec.name.as_str())
                } else {
                    text!("/{} ", spec.name.as_str())
                },
                selected: idx == selected_idx,
            })
            .collect()
    }

    #[must_use]
    pub fn show_slash_tool_autocomplete(&self) -> bool {
        !self.drawer_cache.colony.slash_palette_dismissed && !self.slash_tool_suggestions().is_empty()
    }

    /// Moves the keyboard highlight in the `/` slash palette by `delta` with wrap-around.
    pub fn step_slash_palette_selection(&mut self, delta: isize) {
        let count = self.slash_tool_suggestions().len();
        if count == 0 {
            self.drawer_cache.colony.slash_palette_selected = 0;
            return;
        }
        let current = self.drawer_cache.colony.slash_palette_selected.min(count - 1);
        let next = if delta >= 0 {
            (current + usize::try_from(delta).unwrap_or(1)) % count
        } else {
            let step = delta.unsigned_abs() % count;
            (current + count - step) % count
        };
        self.drawer_cache.colony.slash_palette_selected = next;
    }

    /// Dismisses the `/` slash palette until the user edits the composer draft again.
    pub fn dismiss_slash_tool_autocomplete(&mut self) {
        self.drawer_cache.colony.slash_palette_dismissed = true;
    }

    /// Re-enables the `/` slash palette and resets selection whenever the composer draft changes.
    pub fn reset_slash_palette_on_edit(&mut self) {
        self.drawer_cache.colony.slash_palette_dismissed = false;
        self.drawer_cache.colony.slash_palette_selected = 0;
    }

    /// Accepts the keyboard-highlighted `/` suggestion on `Enter` when the draft is a partial prefix or differs from
    /// the highlighted item, closing the palette immediately; returns `false` when the draft is already an exact command
    /// ready to execute.
    pub fn try_accept_slash_palette_on_enter(&mut self) -> bool {
        if !self.show_slash_tool_autocomplete() {
            return false;
        }
        let suggestions = self.slash_tool_suggestions();
        let Some(chosen) = suggestions.iter().find(|item| item.selected).or_else(|| suggestions.first()) else {
            return false;
        };
        let draft = self.state.draft().trim();
        let target = chosen.insert_text.as_str().trim();
        if draft.eq_ignore_ascii_case(target) {
            self.drawer_cache.colony.slash_palette_dismissed = true;
            return false;
        }
        self.state.type_line(String::from(chosen.insert_text.as_str()));
        self.drawer_cache.colony.slash_palette_dismissed = true;
        self.sync_draft_doc();
        self.focus_line();
        true
    }

    /// Dispatches a `/tool_name [args]` direct invocation against the active agent's offered tools at 0 tokens.
    pub fn try_direct_agent_tool_slash_command(&mut self, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let (cmd_name, raw_args) = {
            let trimmed = self.state.draft().trim();
            let Some(rest) = trimmed.strip_prefix('/') else {
                return Ok(false);
            };
            let mut parts = rest.splitn(2, char::is_whitespace);
            let cmd = Str::copy_str(parts.next().unwrap_or("").trim());
            let args = Str::copy_str(parts.next().unwrap_or("").trim());
            (cmd, args)
        };
        if cmd_name.is_empty() {
            return Ok(false);
        }
        let offered = self.active_agent_offered_tools();
        let Some(spec) = offered.into_iter().find(|t| t.name.as_str().eq_ignore_ascii_case(cmd_name.as_str())) else {
            return Ok(false);
        };

        let now_secs = turn.wall_time().secs();
        self.wall_now_secs = now_secs;
        self.state.type_line(String::new());
        self.draft_doc = aethereal_ui::markdown::Document::default();
        self.chat_open = true;
        let args_suffix = if raw_args.is_empty() {
            Str::empty()
        } else {
            text!(" `{}`", raw_args.as_str())
        };
        if let Some(agent_id) = self.active_agent.agent_id() {
            self.send_stage_command(
                &StageBusCommand::Colony(StageColonyAction::InvokeAgentTool {
                    agent_id,
                    tool_name: spec.name.clone(),
                    arguments_json: raw_args,
                }),
                turn,
            )?;
            if self.is_sandbox() {
                self.thread.notice(
                    text!(
                        "Ran `/{}`{args_suffix} directly (0 tokens) — {}.",
                        spec.name.as_str(),
                        spec.description.as_str()
                    ),
                    now_secs,
                );
            }
        }
        Ok(true)
    }

    /// Scoped `+` creation popover view-model getters.
    #[must_use]
    pub fn is_project_create_agent_tab(&self) -> bool {
        matches!(self.drawer_cache.colony.create_popover.tab, ProjectCreateTab::Agent)
    }

    #[must_use]
    pub fn is_project_create_stage_tab(&self) -> bool {
        matches!(self.drawer_cache.colony.create_popover.tab, ProjectCreateTab::Stage)
    }

    #[must_use]
    pub fn project_create_archetype_filter_string(&self) -> String {
        String::from(self.drawer_cache.colony.create_popover.archetype_filter.as_str())
    }

    #[must_use]
    pub fn project_create_stage_filter_string(&self) -> String {
        String::from(self.drawer_cache.colony.create_popover.stage_filter.as_str())
    }

    #[must_use]
    pub fn project_create_provider_chips(&self) -> Vec<CreateProviderChipItem> {
        let profiles: Vec<Str> = if self.stage_hub.available_profiles.is_empty() {
            vec![Str::from_static("agy"), Str::from_static("claude")]
        } else {
            self.stage_hub.available_profiles.clone()
        };
        let active_provider = if self.drawer_cache.colony.create_popover.provider.is_empty() {
            profiles.first().cloned().unwrap_or_else(|| Str::from_static("agy"))
        } else {
            self.drawer_cache.colony.create_popover.provider.clone()
        };
        profiles
            .into_iter()
            .enumerate()
            .map(|(idx, profile)| CreateProviderChipItem {
                id: idx as u64,
                active: profile == active_provider,
                label: crate::agent_config::provider_display_name(profile.as_str()),
            })
            .collect()
    }

    /// Resolves `(archetype_name, system_prompt)` for `requested`, falling back to `DefaultAgent`.
    #[must_use]
    pub fn resolve_archetype_prompt(&self, requested: &Str) -> (Str, Str) {
        let catalog = self.all_create_archetypes();
        if let Some((name, _, prompt)) = catalog.iter().find(|(name, _, _)| *name == *requested) {
            return (name.clone(), prompt.clone());
        }
        catalog.into_iter().next().map_or_else(
            || (Str::from_static("DefaultAgent"), Str::from_static(COLONY_ARCHETYPES[0].2)),
            |(name, _, prompt)| (name, prompt),
        )
    }

    /// Currently selected archetype for the unified New agent (`None` / `Draft`) composer screen.
    #[must_use]
    pub fn selected_new_agent_archetype(&self) -> Str {
        if let Some(draft) = self.active_draft_tab() {
            if !draft.archetype.is_empty() {
                return draft.archetype.clone();
            }
        }
        if !self.drawer_cache.colony.new_agent_archetype.is_empty() {
            return self.drawer_cache.colony.new_agent_archetype.clone();
        }
        Str::from_static("DefaultAgent")
    }

    /// Whether the empty chat screen shows the unified `"New agent"` start screen (`None` or `Draft`).
    #[must_use]
    pub fn is_new_agent_empty_state(&self) -> bool {
        self.active_agent.is_none() || self.active_agent.is_draft()
    }

    /// Whether the empty chat screen shows a minimal existing-agent header (existing live agent with 0 messages).
    #[must_use]
    pub fn is_existing_agent_empty_state(&self) -> bool {
        !self.is_new_agent_empty_state()
    }

    /// Subtitle beneath `"New agent"` on the unified empty chat screen.
    #[must_use]
    pub fn new_agent_subtitle_label(&self) -> Str {
        if self.active_stage_id().is_void() {
            Str::from_static("works on its own branch")
        } else {
            text!("in {} · works on its own branch", self.active_stage_title())
        }
    }

    /// Title shown when an existing live agent has 0 messages.
    #[must_use]
    pub fn existing_agent_empty_title(&self) -> Str {
        self.active_agent_summary().map_or_else(|| Str::from_static("Main"), |agent| agent.title.clone())
    }

    /// Branch line shown when an existing live agent has 0 messages.
    #[must_use]
    pub fn existing_agent_empty_branch(&self) -> Str {
        self.active_agent_summary().map_or_else(|| Str::from_static("engine/main"), |agent| agent.branch.to_ref_name())
    }

    /// First 5 archetypes for the unified New agent `"Start as"` list (`DefaultAgent` displayed as `"General"`).
    #[must_use]
    pub fn new_agent_archetype_items(&self) -> Vec<NewAgentArchetypeItem> {
        let selected_name = self.selected_new_agent_archetype();
        self.all_create_archetypes()
            .into_iter()
            .take(5)
            .enumerate()
            .map(|(index, (raw_name, description, _))| {
                let selected = raw_name == selected_name;
                let display_name = if raw_name.as_str() == "DefaultAgent" {
                    Str::from_static("General")
                } else {
                    raw_name
                };
                NewAgentArchetypeItem { index: index as u64, name: display_name, description, selected }
            })
            .collect()
    }

    /// Up to 3 recent agents (from active project when a project is active, else workspace-wide) for `"Continue"`.
    #[must_use]
    pub fn new_agent_continue_items(&self) -> Vec<NewAgentContinueItem> {
        let active_stage = self.active_stage_id();
        let active_project = active_stage.project();
        self.stage_hub
            .agents
            .iter()
            .rev()
            .filter(|agent| !matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted))
            .filter(|agent| self.agent_belongs_to_live_scope(agent.scope))
            .filter(|agent| match active_project {
                Some(project) => agent.scope == StageAgentScope::Project(project),
                None => true,
            })
            .take(3)
            .map(|agent| {
                let lifecycle = self.agent_lifecycle_state(agent);
                let persistence = self.agent_persistence(agent.id);
                NewAgentContinueItem {
                    id: u64::from(agent.id.raw()),
                    title: agent.title.clone(),
                    status_label: Str::from_static(lifecycle.short_label()),
                    status_tooltip: Str::from_static(lifecycle.tooltip_label(persistence)),
                    icon: lifecycle.icon(persistence),
                    icon_colour: lifecycle.colour(self.theme),
                    motion: lifecycle.motion(),
                }
            })
            .collect()
    }

    /// Whether the 2-choice Delete Project confirmation modal is currently open.
    #[must_use]
    pub fn delete_project_modal_open(&self) -> bool {
        matches!(self.drawer_cache.colony.delete_project_prompt, DeleteProjectPrompt::Confirming { .. })
    }

    /// Heading for the 2-choice Delete Project confirmation modal.
    #[must_use]
    pub fn delete_project_modal_title(&self) -> Str {
        match &self.drawer_cache.colony.delete_project_prompt {
            DeleteProjectPrompt::Confirming { title, .. } => text!("Delete \"{}\"?", title.as_str()),
            DeleteProjectPrompt::Closed => Str::from_static("Delete project?"),
        }
    }

    /// Merged catalog of deployed `#[agent]` definitions and built-in archetypes `(name, description, system_prompt)`.
    #[must_use]
    pub fn all_create_archetypes(&self) -> Vec<(Str, Str, Str)> {
        let mut items: Vec<(Str, Str, Str)> = Vec::new();
        for deployed in &self.stage_hub.colony.deployed_agents {
            let name = if deployed.label.is_empty() {
                Str::copy_str(deployed.actor_kind.as_str())
            } else {
                deployed.label.clone()
            };
            if name.is_empty() {
                continue;
            }
            let prompt = deployed.default_prompt.clone();
            let desc = if prompt.is_empty() {
                Str::from_static("Deployed #[agent]")
            } else {
                let first_line = prompt.as_str().lines().next().unwrap_or("").trim();
                Str::copy_str(first_line)
            };
            if !items.iter().any(|(existing, _, _)| existing.as_str().eq_ignore_ascii_case(name.as_str())) {
                items.push((name, desc, prompt));
            }
        }
        for (name, desc, prompt) in COLONY_ARCHETYPES {
            if !items.iter().any(|(existing, _, _)| existing.as_str().eq_ignore_ascii_case(name)) {
                items.push((Str::from_static(name), Str::from_static(desc), Str::from_static(prompt)));
            }
        }
        items
    }

    /// Clears transient filter strings when popovers close so stale queries never linger on reopen.
    pub fn clear_transient_popover_filters(&mut self) {
        self.drawer_cache.colony.create_popover.archetype_filter = Str::empty();
        self.drawer_cache.colony.create_popover.stage_filter = Str::empty();
        self.drawer_cache.colony.switcher_search = Str::empty();
        self.drawer_cache.colony.confirm_delete_archived_project = None;
    }

    /// Selects a freshly created agent as soon as its summary lands in `stage_hub.agents`.
    pub fn reconcile_pending_created_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(pending) = self.drawer_cache.colony.pending_select_created_agent.clone() else {
            return Ok(());
        };
        let found = self
            .stage_hub
            .agents
            .iter()
            .filter(|a| {
                a.id.raw() > pending.prev_max_id && a.scope == pending.scope && a.roster == StageAgentRoster::Active
            })
            .find(|a| a.title == pending.title)
            .or_else(|| {
                self.stage_hub.agents.iter().find(|a| {
                    a.id.raw() > pending.prev_max_id && a.scope == pending.scope && a.roster == StageAgentRoster::Active
                })
            })
            .map(|a| a.id);
        let Some(agent_id) = found else {
            return Ok(());
        };
        self.drawer_cache.colony.pending_select_created_agent = None;
        if self.drawer_cache.colony.meta_for(agent_id).is_none() {
            let meta = AgentColonyMeta::default_for(agent_id, pending.archetype, pending.persistence);
            self.drawer_cache.colony.set_meta(meta);
        }
        self.drawer_tab = DrawerTab::Chat;
        self.queue_open = false;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)?;
        self.focus_line();
        Ok(())
    }

    #[must_use]
    pub fn project_create_archetype_items(&self, project_index: u64) -> Vec<ArchetypeOptionItem> {
        let filter = self.drawer_cache.colony.create_popover.archetype_filter.as_str().trim().to_ascii_lowercase();
        self.all_create_archetypes()
            .into_iter()
            .enumerate()
            .filter_map(|(idx, (raw_name, desc, _))| {
                let display_name = if raw_name.as_str() == "DefaultAgent" {
                    Str::from_static("General")
                } else {
                    raw_name.clone()
                };
                let matches = filter.is_empty()
                    || raw_name.as_str().to_ascii_lowercase().contains(filter.as_str())
                    || display_name.as_str().to_ascii_lowercase().contains(filter.as_str())
                    || desc.as_str().to_ascii_lowercase().contains(filter.as_str());
                matches.then_some(ArchetypeOptionItem {
                    id: (project_index << 16) | (idx as u64),
                    name: display_name,
                    description: desc,
                    project_index,
                })
            })
            .collect()
    }

    #[must_use]
    pub fn project_create_stage_items(&self, project_index: u64) -> Vec<ScopedStageOptionItem> {
        let filter = self.drawer_cache.colony.create_popover.stage_filter.as_str().trim().to_ascii_lowercase();
        self.deployed_standalone_stage_items()
            .into_iter()
            .filter(|opt| filter.is_empty() || opt.label.as_str().to_ascii_lowercase().contains(filter.as_str()))
            .map(|opt| ScopedStageOptionItem { id: (project_index << 16) | (opt.id & 0xFFFF), label: opt.label })
            .collect()
    }

    /// Settings -> Agents colony controls getters.
    #[must_use]
    pub fn colony_settings(&self) -> &ColonySettings {
        &self.drawer_cache.colony.settings
    }

    #[must_use]
    pub fn is_ephemeral_archive_5m(&self) -> bool {
        self.drawer_cache.colony.settings.ephemeral_auto_archive == EphemeralAutoArchive::Minutes5
    }

    #[must_use]
    pub fn is_ephemeral_archive_15m(&self) -> bool {
        self.drawer_cache.colony.settings.ephemeral_auto_archive == EphemeralAutoArchive::Minutes15
    }

    #[must_use]
    pub fn is_ephemeral_archive_1h(&self) -> bool {
        self.drawer_cache.colony.settings.ephemeral_auto_archive == EphemeralAutoArchive::Hour1
    }

    #[must_use]
    pub fn is_ephemeral_archive_manual(&self) -> bool {
        self.drawer_cache.colony.settings.ephemeral_auto_archive == EphemeralAutoArchive::Manual
    }

    #[must_use]
    pub fn is_colony_max_depth(&self, depth: u8) -> bool {
        self.drawer_cache.colony.settings.max_depth == depth
    }

    #[must_use]
    pub fn is_colony_max_depth_2(&self) -> bool {
        self.is_colony_max_depth(2)
    }

    #[must_use]
    pub fn is_colony_max_depth_4(&self) -> bool {
        self.is_colony_max_depth(4)
    }

    #[must_use]
    pub fn is_colony_max_depth_6(&self) -> bool {
        self.is_colony_max_depth(6)
    }

    #[must_use]
    pub fn is_colony_max_depth_8(&self) -> bool {
        self.is_colony_max_depth(8)
    }

    #[must_use]
    pub fn is_colony_turn_cap(&self, cap: u32) -> bool {
        self.drawer_cache.colony.settings.autonomous_turn_cap == cap
    }

    #[must_use]
    pub fn is_colony_turn_cap_8(&self) -> bool {
        self.is_colony_turn_cap(8)
    }

    #[must_use]
    pub fn is_colony_turn_cap_16(&self) -> bool {
        self.is_colony_turn_cap(16)
    }

    #[must_use]
    pub fn is_colony_turn_cap_32(&self) -> bool {
        self.is_colony_turn_cap(32)
    }

    #[must_use]
    pub fn is_colony_turn_cap_64(&self) -> bool {
        self.is_colony_turn_cap(64)
    }

    #[must_use]
    pub fn settings_model_ttl_items(&self) -> Vec<ModelTtlRowItem> {
        self.drawer_cache
            .colony
            .settings
            .model_ttl_rules
            .iter()
            .map(|rule| ModelTtlRowItem {
                id: rule.id,
                target_label: text!(
                    "{} · {}",
                    crate::agent_config::provider_display_name(rule.provider.as_str()),
                    rule.model.as_str()
                ),
                compaction_label: text!("Compact: {}", rule.compaction.label()),
                ttl_label: text!("Cache TTL: {}", rule.idle_cache_ttl.label()),
            })
            .collect()
    }
}

#[aethereal_ui::events]
impl Desk {
    pub fn toggle_project_expanded(&mut self, index: u64) {
        let Some(stage_id) = self.project_entry_id(index) else {
            return;
        };
        if let Some(pos) = self.expanded_projects.iter().position(|id| *id == stage_id) {
            self.expanded_projects.remove(pos);
        } else {
            self.expanded_projects.push(stage_id);
        }
    }

    pub fn toggle_agent_tree_expanded(&mut self, raw_agent_id: u64) {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        self.drawer_cache.colony.toggle_agent_collapsed(agent_id);
    }

    pub fn colony_tree_stage_clicked(
        &mut self,
        turn: &mut Turn<'_, Self>,
        project_index: u64,
        stage_tab_id: u64,
    ) -> Result<(), Fault> {
        if let Some(stage_id) = self.project_entry_id(project_index) {
            if self.active_stage_id() != stage_id {
                self.select_stage(stage_id, turn)?;
            }
        }
        if stage_tab_id == 0 {
            self.select_app_lens(turn)
        } else {
            self.select_stage_tab(turn, stage_tab_id)
        }
    }

    /// Starts inline renaming right on an agent's tree row from its right-click context menu.
    pub fn start_colony_agent_rename(
        &mut self,
        turn: &mut Turn<'_, Self>,
        project_index: u64,
        raw_agent_id: u64,
    ) -> Result<(), Fault> {
        self.close_popovers();
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        let Some(summary) = self.stage_hub.agents.iter().find(|entry| entry.id == agent_id).cloned() else {
            return Ok(());
        };
        let target_stage = match summary.scope {
            StageAgentScope::General => StageId::Void,
            StageAgentScope::Project(project) => StageId::Project(project),
        };
        self.ensure_project_expanded(target_stage);
        self.colony_tree_agent_clicked(turn, raw_agent_id)?;
        self.agent_rename = InlineAgentRename::Editing { agent_id, draft: Str::empty() };
        let input_path = DeskNode::ProjectsSidebar(ProjectsSidebarNode::TreeAgentRenameInput(
            ItemKey::from(project_index),
            ItemKey::from(COLONY_AGENT_ROW_KEY_TAG | raw_agent_id),
        ))
        .path();
        self.ui.focus(&input_path);
        Ok(())
    }

    pub fn colony_tree_agent_clicked(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        if let Some(summary) = self.stage_hub.agents.iter().find(|a| a.id == agent_id).cloned() {
            let target_stage = match summary.scope {
                StageAgentScope::General => StageId::Void,
                StageAgentScope::Project(project) => StageId::Project(project),
            };
            if self.active_stage_id() != target_stage {
                self.select_stage(target_stage, turn)?;
            }
            self.drawer_tab = DrawerTab::Chat;
            self.queue_open = false;
            if !self.right_panel_open() {
                self.enter_direct_mode(turn)?;
            }
            self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)?;
        }
        Ok(())
    }

    pub fn set_project_create_tab_agent(&mut self) {
        self.drawer_cache.colony.create_popover.tab = ProjectCreateTab::Agent;
    }

    pub fn set_project_create_tab_stage(&mut self) {
        self.drawer_cache.colony.create_popover.tab = ProjectCreateTab::Stage;
    }

    pub fn typed_project_create_archetype_filter(&mut self, value: String) {
        self.drawer_cache.colony.create_popover.archetype_filter = Str::from_owned(value);
    }

    pub fn typed_project_create_stage_filter(&mut self, value: String) {
        self.drawer_cache.colony.create_popover.stage_filter = Str::from_owned(value);
    }

    pub fn select_project_create_provider(&mut self, index: u64) {
        let profiles: Vec<Str> = if self.stage_hub.available_profiles.is_empty() {
            vec![Str::from_static("agy"), Str::from_static("claude")]
        } else {
            self.stage_hub.available_profiles.clone()
        };
        if let Some(profile) = profiles.get(usize::try_from(index).unwrap_or(usize::MAX)) {
            self.drawer_cache.colony.create_popover.provider = profile.clone();
        }
    }

    pub fn create_scoped_colony_agent(&mut self, turn: &mut Turn<'_, Self>, encoded: u64) -> Result<(), Fault> {
        let project_index = encoded >> 16;
        let arch_idx = usize::try_from(encoded & 0xFFFF).unwrap_or(0);
        let archetypes = self.all_create_archetypes();
        let (archetype, system_prompt) = archetypes.get(arch_idx).map_or_else(
            || (Str::from_static("DefaultAgent"), Str::from_static(COLONY_ARCHETYPES[0].2)),
            |(name, _, prompt)| (name.clone(), prompt.clone()),
        );
        let stage_id = self.project_entry_id(project_index).unwrap_or(StageId::Void);
        self.spawn_colony_agent_in_stage(stage_id, archetype, system_prompt, turn)
    }

    fn spawn_colony_agent_in_stage(
        &mut self,
        stage_id: StageId,
        archetype: Str,
        system_prompt: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let scope = stage_to_agent_scope(stage_id);
        let provider = if self.drawer_cache.colony.create_popover.provider.is_empty() {
            self.stage_hub.available_profiles.first().cloned().unwrap_or_else(|| Str::from_static("agy"))
        } else {
            self.drawer_cache.colony.create_popover.provider.clone()
        };
        let prev_max_id = self.stage_hub.agents.iter().map(|a| a.id.raw()).max().unwrap_or(0);
        let persistence = self.drawer_cache.colony.create_popover.persistence;
        self.drawer_cache.colony.pending_select_created_agent = Some(PendingCreatedAgent {
            prev_max_id,
            title: archetype.clone(),
            archetype: archetype.clone(),
            scope,
            persistence,
        });
        self.ensure_project_expanded(stage_id);
        self.close_popovers();
        self.drawer_tab = DrawerTab::Chat;
        self.queue_open = false;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        if self.active_stage_id() != stage_id {
            self.select_stage(stage_id, turn)?;
        }
        self.send_stage_command(
            &StageBusCommand::Agent(StageAgentAction::Create {
                title: archetype,
                scope,
                profile: provider,
                model: Str::empty(),
                thought_level: StageThoughtLevel::ProviderDefault,
                initial_prompt: None,
                initial_media: Vec::new(),
                system_prompt,
            }),
            turn,
        )?;
        self.reconcile_pending_created_agent(turn)?;
        Ok(())
    }

    pub fn create_scoped_colony_stage(&mut self, turn: &mut Turn<'_, Self>, encoded: u64) -> Result<(), Fault> {
        let project_index = encoded >> 16;
        let stage_opt_id = encoded & 0xFFFF;
        let target_project = self.project_entry_id(project_index).unwrap_or_else(|| self.active_stage_id());
        self.ensure_project_expanded(target_project);
        if self.active_stage_id() != target_project {
            self.select_stage(target_project, turn)?;
        }
        self.close_popovers();
        self.launch_standalone_stage_in_project(target_project, stage_opt_id, turn)
    }

    pub fn keep_agent_persistent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        let meta = self.drawer_cache.colony.meta_for_mut(agent_id);
        meta.persistence = AgentPersistence::Persistent;
        if matches!(meta.lifecycle_override, Some(AgentLifecycleState::Done { .. })) {
            meta.lifecycle_override = Some(AgentLifecycleState::Resting);
        }
        self.send_stage_command(&StageBusCommand::Colony(StageColonyAction::KeepAgent { agent_id }), turn)
    }

    pub fn keep_active_agent_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(agent_id) = self.active_agent.agent_id() {
            self.keep_agent_persistent(turn, u64::from(agent_id.raw()))?;
        }
        Ok(())
    }

    pub fn restore_active_agent_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(agent_id) = self.active_agent.agent_id() {
            self.keep_agent_persistent(turn, u64::from(agent_id.raw()))?;
            self.send_stage_command(
                &StageBusCommand::Colony(StageColonyAction::RestoreAgent { agent_id, restore_subtree: true }),
                turn,
            )?;
            self.restore_agent_clicked(turn, u64::from(agent_id.raw()))?;
        }
        Ok(())
    }

    pub fn toggle_pause_colony_agent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        let is_paused = self
            .stage_hub
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .is_some_and(|s| matches!(self.agent_lifecycle_state(s), AgentLifecycleState::Paused));
        let meta = self.drawer_cache.colony.meta_for_mut(agent_id);
        if is_paused {
            meta.lifecycle_override = Some(AgentLifecycleState::Resting);
            self.send_stage_command(
                &StageBusCommand::Colony(StageColonyAction::ControlAgent {
                    agent_id,
                    control: AgentControl::Resume,
                    reason: None,
                }),
                turn,
            )?;
        } else {
            meta.lifecycle_override = Some(AgentLifecycleState::Paused);
            self.send_stage_command(
                &StageBusCommand::Colony(StageColonyAction::ControlAgent {
                    agent_id,
                    control: AgentControl::Pause,
                    reason: None,
                }),
                turn,
            )?;
            self.send_stage_command(&StageBusCommand::Agent(StageAgentAction::Stop { agent_id }), turn)?;
        }
        Ok(())
    }

    pub fn archive_colony_agent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        self.send_stage_command(
            &StageBusCommand::Colony(StageColonyAction::ControlAgent {
                agent_id,
                control: AgentControl::Archive,
                reason: None,
            }),
            turn,
        )?;
        self.archive_agent_by_id(raw_agent_id, turn)
    }

    pub fn stop_colony_agent_turn(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        if let Some(meta) = self.drawer_cache.colony.agent_meta.iter_mut().find(|m| m.agent_id == agent_id) {
            if matches!(meta.lifecycle_override, Some(AgentLifecycleState::Thinking)) {
                meta.lifecycle_override = Some(AgentLifecycleState::Resting);
            }
        }
        self.send_stage_command(
            &StageBusCommand::Colony(StageColonyAction::ControlAgent {
                agent_id,
                control: AgentControl::StopTurn,
                reason: None,
            }),
            turn,
        )?;
        self.send_stage_command(&StageBusCommand::Agent(StageAgentAction::Stop { agent_id }), turn)
    }

    pub fn move_colony_agent_to_project(
        &mut self,
        turn: &mut Turn<'_, Self>,
        raw_agent_id: u64,
        target_project_index: u64,
    ) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        let Some(target_stage) = self.project_entry_id(target_project_index) else {
            return Ok(());
        };
        let _ = self.try_move_colony_node(ColonyNodeId::Agent(agent_id), ColonyNodeId::Project(target_stage), turn)?;
        Ok(())
    }

    pub fn move_colony_stage_to_project(
        &mut self,
        turn: &mut Turn<'_, Self>,
        raw_tab_id: u64,
        target_project_index: u64,
    ) -> Result<(), Fault> {
        let tab_id = StageTabId(raw_tab_id);
        let Some(current_project) =
            self.stage_hub.viewer.open_stages.iter().find(|tab| tab.tab_id == tab_id).map(|tab| tab.project)
        else {
            return Ok(());
        };
        let Some(target_stage) = self.project_entry_id(target_project_index) else {
            return Ok(());
        };
        let _ = self.try_move_colony_node(
            ColonyNodeId::Stage { project: current_project, tab: Some(tab_id) },
            ColonyNodeId::Project(target_stage),
            turn,
        )?;
        Ok(())
    }

    /// Deletes an empty project immediately, or opens the 2-choice Delete Project confirmation modal when the project
    /// holds any stages or agents.
    pub fn request_delete_project(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some((stage_id, title, _)) = self.all_project_entries().into_iter().nth(idx) else {
            return Ok(());
        };
        let Some(project) = stage_id.project() else {
            return Ok(());
        };
        self.close_popovers();
        if !self.project_has_contents(project) {
            let _ = self.delete_project_safely(stage_id, turn)?;
            return Ok(());
        }
        self.drawer_cache.colony.delete_project_prompt = DeleteProjectPrompt::Confirming { project, title };
        Ok(())
    }

    pub fn delete_project_ctx_clicked(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.request_delete_project(turn, index)
    }

    pub fn close_delete_project_modal(&mut self) {
        self.drawer_cache.colony.delete_project_prompt = DeleteProjectPrompt::Closed;
    }

    pub fn confirm_delete_project_folder_only(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prompt = core::mem::take(&mut self.drawer_cache.colony.delete_project_prompt);
        let DeleteProjectPrompt::Confirming { project, .. } = prompt else {
            return Ok(());
        };
        let _ = self.delete_project_safely(StageId::Project(project), turn)?;
        Ok(())
    }

    pub fn confirm_delete_project_with_contents(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prompt = core::mem::take(&mut self.drawer_cache.colony.delete_project_prompt);
        let DeleteProjectPrompt::Confirming { project, .. } = prompt else {
            return Ok(());
        };
        let _ = self.delete_project_with_contents(StageId::Project(project), turn)?;
        Ok(())
    }

    /// Selects an archetype on draft state from the unified New agent `"Start as"` list and focuses the composer
    /// without spawning an agent.
    pub fn select_new_agent_archetype(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let archetypes = self.all_create_archetypes();
        let Some((raw_name, _, _)) = archetypes.get(idx) else {
            return;
        };
        self.drawer_cache.colony.new_agent_archetype = raw_name.clone();
        if let Some(draft_id) = self.active_agent.draft_id() {
            if let Some(draft) = self.draft_agent_tabs.iter_mut().find(|tab| tab.id == draft_id) {
                draft.archetype = raw_name.clone();
            }
        }
        self.focus_line();
    }

    pub fn typed_archive_search(&mut self, value: String) {
        self.drawer_cache.colony.archive_search = Str::from_owned(value);
    }

    pub fn inspect_archived_agent_clicked(
        &mut self,
        turn: &mut Turn<'_, Self>,
        raw_agent_id: u64,
    ) -> Result<(), Fault> {
        self.colony_tree_agent_clicked(turn, raw_agent_id)
    }

    pub fn restore_archived_agent_persistent(
        &mut self,
        turn: &mut Turn<'_, Self>,
        raw_agent_id: u64,
    ) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        self.keep_agent_persistent(turn, raw_agent_id)?;
        self.send_stage_command(
            &StageBusCommand::Colony(StageColonyAction::RestoreAgent { agent_id, restore_subtree: true }),
            turn,
        )?;
        self.restore_agent_clicked(turn, raw_agent_id)
    }

    pub fn typed_agent_switcher_search(&mut self, value: String) {
        self.drawer_cache.colony.switcher_search = Str::from_owned(value);
    }

    /// Clears transient popover filter queries if their owning popovers are no longer open.
    pub fn sync_closed_popover_filters(&mut self) {
        if !self.ui.popup_open(&crate::DeskNode::chat(crate::ChatPaneNode::AgentSwitcherBtn).path()) {
            self.drawer_cache.colony.switcher_search = Str::empty();
        }
        let any_create_open = self.active_project_items().iter().any(|project| {
            self.ui.popup_open(
                &crate::DeskNode::ProjectsSidebar(crate::ProjectsSidebarNode::ProjectCreatePopup(
                    aethereal_ui::ItemKey::from(project.index),
                ))
                .path(),
            )
        });
        if !any_create_open {
            self.drawer_cache.colony.create_popover.archetype_filter = Str::empty();
            self.drawer_cache.colony.create_popover.stage_filter = Str::empty();
        }
    }

    pub fn select_hierarchy_root(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let id = self.hierarchy_root_id();
        if id != 0 {
            self.switcher_select_agent(turn, id)?;
        }
        Ok(())
    }

    pub fn select_hierarchy_parent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let id = self.hierarchy_parent_id();
        if id != 0 {
            self.switcher_select_agent(turn, id)?;
        }
        Ok(())
    }

    pub fn switcher_select_agent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        self.drawer_cache.colony.switcher_search = Str::empty();
        self.close_popovers();
        if raw_agent_id & DRAFT_TAB_TAG != 0 {
            let draft_id = raw_agent_id & !DRAFT_TAB_TAG;
            if let Some(draft) = self.draft_agent_tabs.iter().find(|d| d.id == draft_id).cloned() {
                if self.active_stage_id() != draft.project {
                    self.select_stage(draft.project, turn)?;
                }
                self.drawer_tab = DrawerTab::Chat;
                self.queue_open = false;
                self.switch_active_agent(ActiveAgent::Draft(draft_id), turn)?;
            }
            return Ok(());
        }
        self.colony_tree_agent_clicked(turn, raw_agent_id)
    }

    pub fn open_agent_code_stage(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        let _ = self.drawer_cache.colony.meta_for_mut(agent_id);
        self.drawer_cache.colony.open_code_agent = Some(agent_id);
        self.set_active_lens(StageLens::Code { agent_id }, turn)?;
        self.sync_stage_rect(turn)
    }

    pub fn open_active_agent_code_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let agent_id = self.active_agent.agent_id().unwrap_or_else(|| AgentId::new(1));
        self.open_agent_code_stage(turn, u64::from(agent_id.raw()))
    }

    pub fn select_code_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(agent_id) = self.drawer_cache.colony.open_code_agent else {
            return Ok(());
        };
        self.set_active_lens(StageLens::Code { agent_id }, turn)?;
        self.sync_stage_rect(turn)
    }

    pub fn close_code_stage_tab(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.open_code_agent = None;
        if matches!(self.active_lens, StageLens::Code { .. }) {
            let next = self.fallback_lens_after_close();
            self.set_active_lens(next, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    pub fn select_slash_tool_suggestion(&mut self, index: u64) {
        let suggestions = self.slash_tool_suggestions();
        if let Some(item) = suggestions.get(usize::try_from(index).unwrap_or(usize::MAX)) {
            self.state.type_line(String::from(item.insert_text.as_str()));
            self.drawer_cache.colony.slash_palette_dismissed = true;
            self.drawer_cache.colony.slash_palette_selected = 0;
            self.sync_draft_doc();
            self.focus_line();
        }
    }

    pub fn set_ephemeral_archive_5m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.ephemeral_auto_archive = EphemeralAutoArchive::Minutes5;
        self.send_colony_settings_update(turn)
    }

    pub fn set_ephemeral_archive_15m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.ephemeral_auto_archive = EphemeralAutoArchive::Minutes15;
        self.send_colony_settings_update(turn)
    }

    pub fn set_ephemeral_archive_1h(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.ephemeral_auto_archive = EphemeralAutoArchive::Hour1;
        self.send_colony_settings_update(turn)
    }

    pub fn set_ephemeral_archive_manual(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.ephemeral_auto_archive = EphemeralAutoArchive::Manual;
        self.send_colony_settings_update(turn)
    }

    pub fn cycle_model_ttl_compaction(&mut self, turn: &mut Turn<'_, Self>, rule_id: u64) -> Result<(), Fault> {
        if let Some(rule) = self.drawer_cache.colony.settings.model_ttl_rules.iter_mut().find(|r| r.id == rule_id) {
            rule.compaction = rule.compaction.next();
        }
        self.send_colony_settings_update(turn)
    }

    pub fn cycle_model_ttl_idle(&mut self, turn: &mut Turn<'_, Self>, rule_id: u64) -> Result<(), Fault> {
        if let Some(rule) = self.drawer_cache.colony.settings.model_ttl_rules.iter_mut().find(|r| r.id == rule_id) {
            rule.idle_cache_ttl = rule.idle_cache_ttl.next();
        }
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_max_depth_2(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.max_depth = 2;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_max_depth_4(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.max_depth = 4;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_max_depth_6(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.max_depth = 6;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_max_depth_8(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.max_depth = 8;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_turn_cap_8(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.autonomous_turn_cap = 8;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_turn_cap_16(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.autonomous_turn_cap = 16;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_turn_cap_32(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.autonomous_turn_cap = 32;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_turn_cap_64(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.colony.settings.autonomous_turn_cap = 64;
        self.send_colony_settings_update(turn)
    }
}

fn agent_matches_stage(scope: StageAgentScope, stage: StageId) -> bool {
    match (scope, stage) {
        (StageAgentScope::General, StageId::Void) => true,
        (StageAgentScope::Project(a), StageId::Project(b)) => a == b,
        _ => false,
    }
}

const fn stage_to_agent_scope(stage: StageId) -> StageAgentScope {
    match stage {
        StageId::Void => StageAgentScope::General,
        StageId::Project(project) => StageAgentScope::Project(project),
    }
}

fn format_compact_duration_seconds(seconds: u32) -> Str {
    if seconds >= 3_600 {
        text!("{}h", seconds / 3_600)
    } else if seconds >= 60 {
        text!("{}m", seconds / 60)
    } else {
        text!("{seconds}s")
    }
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_lower_or_digit = false;
    for ch in raw.chars() {
        if ch.is_ascii_uppercase() {
            if prev_lower_or_digit && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = false;
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = true;
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.ends_with('_') {
            out.push('_');
            prev_lower_or_digit = false;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        String::from("default_agent")
    } else {
        String::from(trimmed)
    }
}

fn default_agent_source_stub(name: &str) -> Str {
    let ident: String = name.chars().filter(|ch| ch.is_ascii_alphanumeric()).collect();
    let struct_name = if ident.is_empty() || ident.as_bytes()[0].is_ascii_digit() {
        String::from("CustomAgent")
    } else {
        ident
    };
    let mut snake = String::new();
    for (idx, ch) in struct_name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 {
                snake.push('_');
            }
            snake.push(ch.to_ascii_lowercase());
        } else {
            snake.push(ch.to_ascii_lowercase());
        }
    }
    let kind_slug = if snake.is_empty() {
        String::from("custom_agent")
    } else {
        snake
    };
    text!(
        "use aethereal_actor::{{Anywhere, Beginning, Fault, Portability, Turn, Upgrades, actor}};\n\
use aethereal_bloomery_agent::{{AgentControl, AgentMail, AgentStatus, PromptRequest, TurnDone, agent}};\n\
use aethereal_data::{{Plain, Str}};\n\
use aethereal_tools::{{ToolSpec, tools}};\n\n\
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]\n\
#[kind(name = \"bloomery.agents.{kind_slug}.config\")]\n\
pub struct {struct_name}Config {{}}\n\n\
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Portability, Upgrades)]\n\
#[kind(name = \"bloomery.agents.{kind_slug}\")]\n\
pub struct {struct_name} {{\n\
    paused: bool,\n\
}}\n\n\
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, ToolSpec)]\n\
#[kind(name = \"bloomery.agents.{kind_slug}.status_in\")]\n\
#[tool(name = \"status\", output = Str, doc = \"Returns this agent's live status summary.\")]\n\
pub struct {struct_name}StatusIn {{}}\n\n\
#[aethereal_bloomery_agent::agent(label = \"{name}\", bundle = false)]\n\
#[tools]\n\
#[actor(parent = Anywhere, key = u64)]\n\
impl {struct_name} {{\n\
    fn begin(_config: {struct_name}Config, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {{\n\
        agent::begin(turn)?;\n\
        agent::offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;\n\
        Ok(Self {{ paused: false }})\n\
    }}\n\n\
    #[tool(spec)]\n\
    fn status(&self, _: {struct_name}StatusIn) -> Str {{\n\
        if self.paused {{ Str::from_static(\"Paused\") }} else {{ Str::from_static(\"Resting\") }}\n\
    }}\n\n\
    #[agent]\n\
    fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {{\n\
        if self.paused {{ return Ok(()); }}\n\
        agent::prompt_with(turn, PromptRequest {{ text: mail.body, attachments: mail.attachments }})\n\
    }}\n\n\
    #[agent]\n\
    fn on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {{\n\
        let status = if done.succeeded {{ AgentStatus::Resting }} else {{ AgentStatus::Error }};\n\
        agent::report_status(turn, status, done.summary)\n\
    }}\n\n\
    #[agent]\n\
    fn on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {{\n\
        match control {{\n\
            AgentControl::Pause => {{ self.paused = true; agent::interrupt(turn)?; agent::report_status(turn, AgentStatus::Paused, Str::from_static(\"paused\")) }}\n\
            AgentControl::Resume | AgentControl::Wake => {{ self.paused = false; agent::report_status(turn, AgentStatus::Resting, Str::from_static(\"ready\")) }}\n\
            AgentControl::StopTurn => agent::interrupt(turn),\n\
            AgentControl::Archive => {{ self.paused = true; agent::interrupt(turn)?; agent::withdraw_tools(turn)?; turn.close(); Ok(()) }}\n\
        }}\n\
    }}\n\
}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::{AgentLifecycleState, AttentionLevel, CodeSourceState, EphemeralAutoArchive};

    #[test]
    fn attention_level_orders_error_above_needs_you_above_thinking() {
        assert!(AttentionLevel::Error > AttentionLevel::NeedsYou);
        assert!(AttentionLevel::NeedsYou > AttentionLevel::Thinking);
        assert_eq!(AgentLifecycleState::Error.attention_level(), Some(AttentionLevel::Error));
        assert_eq!(AgentLifecycleState::NeedsYou.attention_level(), Some(AttentionLevel::NeedsYou));
        assert_eq!(AgentLifecycleState::Thinking.attention_level(), Some(AttentionLevel::Thinking));
        assert_eq!(AgentLifecycleState::Resting.attention_level(), None);
        assert_eq!(AgentLifecycleState::Reflex.attention_level(), None);
        assert_eq!(AgentLifecycleState::Done { remaining_seconds: 120 }.attention_level(), None);
        assert_eq!(AgentLifecycleState::Paused.attention_level(), None);
    }

    #[test]
    fn code_source_state_and_ephemeral_archive_format_cleanly() {
        assert_eq!(EphemeralAutoArchive::Minutes5.duration_seconds(), Some(300));
        assert_eq!(EphemeralAutoArchive::Manual.duration_seconds(), None);
        let override_state = CodeSourceState::LocalOverride {
            target_label: aethereal_data::Str::from_static("main"),
            branch: aethereal_bloomery_stage::HeadRef::EngineMain,
        };
        assert_eq!(override_state.strip_label().as_str(), "Local override");
    }

    #[test]
    fn lifecycle_motion_and_snake_case_agent_filename_are_consistent() {
        use aethereal_bloomery_desk_ui::marks::MarkMotion;

        assert_eq!(AgentLifecycleState::Thinking.motion(), MarkMotion::Spin);
        assert_eq!(AgentLifecycleState::Reflex.motion(), MarkMotion::Pulse);
        assert_eq!(AgentLifecycleState::Resting.motion(), MarkMotion::Static);
        assert_eq!(AgentLifecycleState::NeedsYou.motion(), MarkMotion::Static);
        assert_eq!(AgentLifecycleState::Done { remaining_seconds: 60 }.motion(), MarkMotion::Static);
        assert_eq!(AgentLifecycleState::Paused.motion(), MarkMotion::Static);
        assert_eq!(AgentLifecycleState::Error.motion(), MarkMotion::Static);
        assert_eq!(super::sanitize_slug("DefaultAgent"), "default_agent");
        assert_eq!(super::sanitize_slug("PhysicsWorker"), "physics_worker");
    }
}

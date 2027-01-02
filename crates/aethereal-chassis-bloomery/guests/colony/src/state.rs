//! Ephemeral view-model projections, ask contexts, and pure timeline builders for [`ColonyPanel`](crate::ColonyPanel).

use aethereal_bloomery_agent::{AgentId, AgentLifetime, AgentStatus, ColonyCodeOverride, ColonySnapshot};
use aethereal_bloomery_build::BuildStatus;
use aethereal_bloomery_desk_ui::styles::{WorkbenchTheme, chrome};
use aethereal_bloomery_reactor::{WatchTicket, Watched};
use aethereal_bloomery_stage::PanelTheme;
use aethereal_bloomery_views::{
    AgentDetail, AgentPhase, AgentRosterState, AgentScope, AgentSummary, AgentThoughtLevel, AgentTimelineItem,
    AgentView, BranchHead, BranchView, BuildSnapshot, BuildView,
};
use aethereal_data::{Plain, Str, text};
use aethereal_render::text::Colour;

/// Converts a shared [`PanelTheme`] wire value into Desk's [`WorkbenchTheme`] palette selector.
#[must_use]
pub const fn workbench_theme(theme: PanelTheme) -> WorkbenchTheme {
    match theme {
        PanelTheme::Sumi => WorkbenchTheme::Sumi,
        PanelTheme::Obsidian => WorkbenchTheme::Obsidian,
        PanelTheme::Kuro => WorkbenchTheme::Kuro,
        PanelTheme::Washi => WorkbenchTheme::Washi,
    }
}

/// Filter pill selected in the Colony roster pane.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.panel_filter")]
pub enum ColonyPanelFilter {
    #[default]
    All,
    Active,
    NeedsYou,
    Paused,
}

/// Subscription lifecycle against `ProtocolRef<ColonyControl>`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColonySubscriptionState {
    #[default]
    Idle,
    Subscribed,
}

/// Ask context for initial `Watched<V>` registrations on `Reactors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.panel_watch")]
pub enum ColonyWatch {
    Agents(WatchTicket),
    Branches(WatchTicket),
    Builds(WatchTicket),
}

/// Ask context for awaiting a view deployment before retrying `Watched<V>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.panel_await_view")]
pub enum ColonyAwaitView {
    Agents,
    Branches,
    Builds,
}

/// Ask context for loading one agent's append-only timeline directly from `AgentView::ById`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.panel_detail_query")]
pub struct ColonyDetailQuery {
    pub agent_id: AgentId,
}

/// Compact build overview projected directly from `BuildView`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildOverview {
    pub active_count: u32,
    pub queued_count: u32,
    pub latest_label: Str,
}

impl BuildOverview {
    /// Projects a [`BuildSnapshot`] from `BuildView` into a compact footer status summary.
    #[must_use]
    pub fn from_snapshot(snapshot: &BuildSnapshot) -> Self {
        let active_count = u32::from(snapshot.active.is_some());
        let queued_count = u32::try_from(snapshot.queued.len()).unwrap_or(u32::MAX);
        let latest_label = if let Some(active) = &snapshot.active {
            text!("Building {}", active.record.request.target.as_str())
        } else if let Some(ended) = snapshot.ended.first() {
            match &ended.record.status {
                BuildStatus::Completed { .. } => text!("Last build OK · {}", ended.record.request.target.as_str()),
                BuildStatus::Failed { .. } => text!("Last build failed · {}", ended.record.request.target.as_str()),
                BuildStatus::Running => text!("Building {}", ended.record.request.target.as_str()),
            }
        } else {
            Str::from_static("Builds idle")
        };
        Self { active_count, queued_count, latest_label }
    }
}

/// One projected agent row in the Colony Workbench roster.
#[derive(Debug, Clone, PartialEq)]
pub struct RosterAgentRow {
    pub id: u64,
    pub title: Str,
    pub subtitle: Str,
    pub status_label: Str,
    pub dot_colour: Colour,
    pub indent_pixels: f32,
    pub selected: bool,
    pub is_ephemeral: bool,
}

/// One append-only timeline entry card displayed in the Colony Agent Inspector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTimelineEntry {
    pub id: u64,
    pub kind_label: Str,
    pub body: Str,
    pub is_divider: bool,
    pub is_error: bool,
}

/// One offered `/` tool chip rendered in the selected agent's detail strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedToolChip {
    pub id: u64,
    pub slash_name: Str,
    pub description: Str,
}

/// Ephemeral direct-watch and live snapshot caches owned by [`ColonyPanel`](crate::ColonyPanel).
#[derive(Debug, Default)]
pub struct ColonyPanelCache {
    pub agent_watch: Watched<AgentView>,
    pub branch_watch: Watched<BranchView>,
    pub build_watch: Watched<BuildView>,
    pub subscription: ColonySubscriptionState,
    pub snapshot: ColonySnapshot,
    pub agents: Vec<AgentSummary>,
    pub branches: Vec<BranchHead>,
    pub build_overview: BuildOverview,
    pub timeline: Vec<AgentTimelineEntry>,
    pub last_tool_notice: Str,
}

/// Builds append-only display cards from an [`AgentDetail`] answered directly by `AgentView`.
#[must_use]
pub fn build_timeline_entries(detail: &AgentDetail) -> Vec<AgentTimelineEntry> {
    detail
        .timeline
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let id = u64::try_from(index).unwrap_or(0);
            match item {
                AgentTimelineItem::UserTurn { generation, content, .. } => AgentTimelineEntry {
                    id,
                    kind_label: text!("USER · gen {generation}"),
                    body: content.clone(),
                    is_divider: false,
                    is_error: false,
                },
                AgentTimelineItem::ToolStep { tool_name, summary, is_error, .. } => AgentTimelineEntry {
                    id,
                    kind_label: text!(
                        "TOOL · {} {}",
                        tool_name.as_str(),
                        if *is_error {
                            "✗"
                        } else {
                            "✓"
                        }
                    ),
                    body: if summary.is_empty() {
                        Str::from_static("Settled")
                    } else {
                        summary.clone()
                    },
                    is_divider: false,
                    is_error: *is_error,
                },
                AgentTimelineItem::AssistantTurn { generation, text: reply, .. } => AgentTimelineEntry {
                    id,
                    kind_label: text!("ASSISTANT · gen {generation}"),
                    body: reply.clone(),
                    is_divider: false,
                    is_error: false,
                },
                AgentTimelineItem::CompactionDivider { through_seq, summary, .. } => AgentTimelineEntry {
                    id,
                    kind_label: text!("COMPACTED THROUGH #{}", through_seq.value()),
                    body: summary.clone(),
                    is_divider: true,
                    is_error: false,
                },
                AgentTimelineItem::GenerationHandoff { from_generation, to_generation, reason, .. } => {
                    AgentTimelineEntry {
                        id,
                        kind_label: text!("HANDOFF · gen {from_generation} → gen {to_generation}"),
                        body: reason.clone(),
                        is_divider: true,
                        is_error: false,
                    }
                }
                AgentTimelineItem::StatusNote { detail: note, .. } => AgentTimelineEntry {
                    id,
                    kind_label: Str::from_static("STATUS"),
                    body: note.clone(),
                    is_divider: true,
                    is_error: true,
                },
            }
        })
        .collect()
}

/// Maps a live colony [`AgentStatus`] to its theme-consistent dot colour.
#[must_use]
pub fn colony_status_colour(status: AgentStatus, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match status {
        AgentStatus::Resting => palette.ink_muted,
        AgentStatus::Reflex => palette.status_reflex,
        AgentStatus::Thinking => palette.dot_working,
        AgentStatus::NeedsYou => palette.status_needs_you,
        AgentStatus::Done => palette.dot_ready,
        AgentStatus::Paused => palette.disabled_ink,
        AgentStatus::Error => palette.dot_danger,
    }
}

/// Maps an [`AgentPhase`] from `AgentView` to its theme-consistent dot colour.
#[must_use]
pub fn agent_phase_colour(phase: AgentPhase, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match phase {
        AgentPhase::Idle => palette.dot_ready,
        AgentPhase::Running => palette.dot_working,
        AgentPhase::Stopped => palette.ink_muted,
        AgentPhase::Faulted => palette.dot_danger,
    }
}

/// Short human-readable label for a live [`AgentStatus`].
#[must_use]
pub const fn colony_status_label(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Resting => "Resting",
        AgentStatus::Reflex => "Reflex",
        AgentStatus::Thinking => "Thinking",
        AgentStatus::NeedsYou => "Needs you",
        AgentStatus::Done => "Done",
        AgentStatus::Paused => "Paused",
        AgentStatus::Error => "Error",
    }
}

/// Short human-readable label for an [`AgentPhase`].
#[must_use]
pub const fn agent_phase_label(phase: AgentPhase) -> &'static str {
    match phase {
        AgentPhase::Idle => "Idle",
        AgentPhase::Running => "Running",
        AgentPhase::Stopped => "Stopped",
        AgentPhase::Faulted => "Faulted",
    }
}

/// Formats an agent's code-source inheritance state into a concise read-only strip label.
#[must_use]
pub fn code_override_label(code_override: &ColonyCodeOverride) -> Str {
    match code_override {
        ColonyCodeOverride::FollowingMain => Str::from_static("Following engine/main"),
        ColonyCodeOverride::FollowingAncestor(parent) => text!("Inheriting agent #{}", parent.raw()),
        ColonyCodeOverride::LocalBranch(branch) => text!("Local override · {}", branch.to_ref_name().as_str()),
    }
}

/// Formats an [`AgentSummary`]'s metadata subtitle (`branch · gen · model · phase`).
#[must_use]
pub fn format_agent_meta(summary: &AgentSummary) -> Str {
    let scope = match summary.scope {
        AgentScope::General => Str::from_static("general"),
        AgentScope::Project(project) => text!("{project}"),
    };
    let model = summary.config.model.as_str().filter(|m| !m.is_empty()).unwrap_or(summary.config.profile.as_str());
    let thought = match summary.config.thought_level {
        AgentThoughtLevel::ProviderDefault => "default",
        AgentThoughtLevel::Low => "low",
        AgentThoughtLevel::Medium => "med",
        AgentThoughtLevel::High => "high",
    };
    let phase = agent_phase_label(summary.phase);
    text!(
        "{scope} · {} · gen {} · {model} ({thought}) · {phase}",
        summary.branch.to_ref_name().as_str(),
        summary.generation
    )
}

/// Whether a live colony agent matches `filter` and `needle`.
#[must_use]
pub fn matches_colony_filter(
    status: AgentStatus,
    archived: bool,
    filter: ColonyPanelFilter,
    title: &str,
    detail: &str,
    needle: &str,
) -> bool {
    if archived {
        return false;
    }
    let passes_filter = match filter {
        ColonyPanelFilter::All => true,
        ColonyPanelFilter::Active => matches!(status, AgentStatus::Thinking | AgentStatus::Reflex),
        ColonyPanelFilter::NeedsYou => matches!(status, AgentStatus::NeedsYou | AgentStatus::Error),
        ColonyPanelFilter::Paused => status == AgentStatus::Paused,
    };
    if !passes_filter {
        return false;
    }
    if needle.is_empty() {
        return true;
    }
    title.to_ascii_lowercase().contains(needle) || detail.to_ascii_lowercase().contains(needle)
}

/// Whether a `AgentView` summary (without a live `ColonySnapshot` entry) matches `filter` and `needle`.
#[must_use]
pub fn matches_view_summary_filter(summary: &AgentSummary, filter: ColonyPanelFilter, needle: &str) -> bool {
    if matches!(summary.roster_state, AgentRosterState::Archived | AgentRosterState::Deleted) {
        return false;
    }
    let passes_filter = match filter {
        ColonyPanelFilter::All => true,
        ColonyPanelFilter::Active => summary.phase == AgentPhase::Running,
        ColonyPanelFilter::NeedsYou => summary.phase == AgentPhase::Faulted,
        ColonyPanelFilter::Paused => summary.phase == AgentPhase::Stopped,
    };
    if !passes_filter {
        return false;
    }
    if needle.is_empty() {
        return true;
    }
    summary.title.as_str().to_ascii_lowercase().contains(needle)
        || summary.branch.to_ref_name().as_str().to_ascii_lowercase().contains(needle)
        || summary.detail.as_str().to_ascii_lowercase().contains(needle)
}

/// Maps `AgentLifetime` to whether an agent is ephemeral.
#[must_use]
pub const fn is_ephemeral(lifetime: AgentLifetime) -> bool {
    matches!(lifetime, AgentLifetime::Ephemeral)
}

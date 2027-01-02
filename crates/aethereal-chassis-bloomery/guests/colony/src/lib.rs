//! Standalone hot-reloadable Colony Workbench and Agent Inspector `child { ... }` UI actor for Bloomery
//! (ADR-0054, ADR-0056, ADR-0059).
//!
//! Talks directly to `AgentView`, `BranchView`, `BuildView` (via `Reactors`) and host `Colony` (via
//! `ProtocolRef<ColonyControl>`), with zero relay state in `Desk`.

#![forbid(unsafe_code)]

mod state;
mod styles;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

pub use state::{
    AgentTimelineEntry, BuildOverview, ColonyAwaitView, ColonyDetailQuery, ColonyPanelCache, ColonyPanelFilter,
    ColonySubscriptionState, ColonyWatch, OfferedToolChip, RosterAgentRow, build_timeline_entries,
};
pub use view::ColonyPanelNode;

use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Portability, ProtocolRef, Turn, Upgrades, actor, path};
use aethereal_bloomery_agent::{
    AgentControl, AgentId, AgentStatus, ColonyAction, ColonyAgent, ColonyBinding, ColonySelectedAgent, ColonySnapshot,
    ColonyToolResult, GrantColony, SubscribeColony,
};
use aethereal_bloomery_desk_ui::styles::WorkbenchTheme;
use aethereal_bloomery_reactor::{
    AwaitView, QueryView, Reactors, View as _, ViewAvailable, ViewQueried, ViewUpdated, ViewWatched, WatchState,
};
use aethereal_bloomery_stage::{ColonyPanelCommand, ColonyPanelConfig, ColonyPanelEvent, ColonyPanelHost, PanelTheme};
use aethereal_bloomery_views::{
    AgentAnswer, AgentDetail, AgentQuery, AgentSummary, AgentView, BranchQuery, BranchView, BuildQuery, BuildView,
};
use aethereal_data::{Bound, Budget, Ephemeral, Str, from_bytes, text, to_bytes};
use aethereal_render::pass::Interface;
use aethereal_ui::prelude::*;
use state::{
    agent_phase_colour, agent_phase_label, code_override_label, colony_status_colour, colony_status_label,
    format_agent_meta, is_ephemeral, matches_colony_filter, matches_view_summary_filter, workbench_theme,
};

/// Maximum append-only timeline items fetched per `AgentView::ById` query.
const MAX_TIMELINE_ITEMS: u32 = 250;

/// Maximum depth indent levels applied visually inside the roster list.
const MAX_VISUAL_DEPTH: u8 = 4;

/// Indentation step per colony tree depth level in logical pixels.
const DEPTH_INDENT_STEP_PIXELS: f32 = 12.0;

/// Standalone Colony Workbench and Agent Inspector UI actor embedded by `Desk` via `child { ... }`.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.colony.panel")]
pub struct ColonyPanel {
    #[upgrade(required)]
    pub ui: Screen,
    pub theme: PanelTheme,
    pub selected_agent: ColonySelectedAgent,
    pub filter: ColonyPanelFilter,
    pub search_query: Str,
    pub colony: ColonyBinding,
    #[upgrade(required)]
    pub host: ProtocolRef<ColonyPanelHost>,
    pub cache: Ephemeral<ColonyPanelCache>,
}

/// Pre-compiled `wasm32-unknown-unknown` guest module containing [`ColonyPanel`].
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
#[must_use]
pub const fn wasm() -> &'static [u8] {
    include_bytes!(env!("AETHEREAL_BLOOMERY_COLONY_WASM"))
}

impl Controls for ColonyPanel {}

impl ColonyPanel {
    /// Active [`WorkbenchTheme`] palette derived from the panel's synced [`PanelTheme`].
    #[must_use]
    pub const fn theme(&self) -> WorkbenchTheme {
        workbench_theme(self.theme)
    }

    /// Currently selected live [`ColonyAgent`] from `ColonySnapshot`, when available.
    #[must_use]
    pub fn selected_colony_agent(&self) -> Option<&ColonyAgent> {
        let id = self.selected_agent.agent_id()?;
        self.cache.snapshot.agents.iter().find(|agent| agent.agent_id == id)
    }

    /// Currently selected [`AgentSummary`] from `AgentView`, when available.
    #[must_use]
    pub fn selected_view_summary(&self) -> Option<&AgentSummary> {
        let id = self.selected_agent.agent_id()?;
        self.cache.agents.iter().find(|agent| agent.agent_id == id)
    }

    /// Whether an agent is currently focused inside the inspector.
    #[must_use]
    pub const fn has_selected_agent(&self) -> bool {
        self.selected_agent.agent_id().is_some()
    }

    /// Whether the panel holds a live `ProtocolRef<ColonyControl>` capability grant.
    #[must_use]
    pub const fn has_colony_control(&self) -> bool {
        self.colony.colony().is_some()
    }

    /// Whether lifecycle control buttons (`Pause`/`Resume`, `Archive`) are actionable for the selected agent.
    #[must_use]
    pub const fn can_control_selected_agent(&self) -> bool {
        self.has_selected_agent() && self.has_colony_control()
    }

    /// Whether the focused agent is ephemeral and can be promoted to persistent via `Keep`.
    #[must_use]
    pub fn can_keep_selected_agent(&self) -> bool {
        self.selected_colony_agent().is_some_and(|agent| is_ephemeral(agent.lifetime) && !agent.archived)
    }

    /// Label for the Pause/Resume action button based on the selected agent's live status.
    #[must_use]
    pub fn pause_button_label(&self) -> &'static str {
        if self.selected_colony_agent().is_some_and(|agent| agent.status == AgentStatus::Paused) {
            "Resume"
        } else {
            "Pause"
        }
    }

    /// Whether the focused agent declares a source file that can be opened in `Desk`'s editor.
    #[must_use]
    pub fn has_selected_code_file(&self) -> bool {
        self.selected_colony_agent().is_some_and(|agent| !agent.source_file.is_empty())
    }

    /// Header title for the focused agent or empty workbench state.
    #[must_use]
    pub fn selected_agent_title(&self) -> Str {
        if let Some(agent) = self.selected_colony_agent() {
            return agent.label.clone();
        }
        if let Some(summary) = self.selected_view_summary() {
            return summary.title.clone();
        }
        Str::from_static("Colony Workbench")
    }

    /// Header subtitle showing scope, branch, generation, model, and status.
    #[must_use]
    pub fn selected_agent_meta(&self) -> Str {
        if let Some(summary) = self.selected_view_summary() {
            return format_agent_meta(summary);
        }
        if let Some(agent) = self.selected_colony_agent() {
            let status = colony_status_label(agent.status);
            let model = if agent.model.is_empty() {
                agent.provider.as_str()
            } else {
                agent.model.as_str()
            };
            return text!("{} · {model} · {status}", agent.path.as_str());
        }
        let count = self.roster_rows().len();
        text!("{count} colony agents · select an agent to inspect its live timeline and tools")
    }

    /// Whether the code-source and offered `/` tools strip should be shown above the timeline.
    #[must_use]
    pub fn show_info_strip(&self) -> bool {
        self.has_selected_code_file() || self.has_offered_tools()
    }

    /// Source file path label shown in the code-source strip.
    #[must_use]
    pub fn selected_code_label(&self) -> Str {
        self.selected_colony_agent().map_or_else(
            || Str::from_static("No agent source file"),
            |agent| {
                if agent.source_file.is_empty() {
                    Str::from_static("No source file")
                } else {
                    agent.source_file.clone()
                }
            },
        )
    }

    /// Code-source branch inheritance label shown in the code-source strip.
    #[must_use]
    pub fn selected_code_override_label(&self) -> Str {
        self.selected_colony_agent().map_or_else(Str::empty, |agent| code_override_label(&agent.code_override))
    }

    /// Offered `/` tools for the currently selected colony agent.
    #[must_use]
    pub fn offered_tool_chips(&self) -> Vec<OfferedToolChip> {
        let Some(agent) = self.selected_colony_agent() else {
            return Vec::new();
        };
        agent
            .tools
            .iter()
            .enumerate()
            .map(|(index, tool)| OfferedToolChip {
                id: u64::try_from(index).unwrap_or(0),
                slash_name: text!("/{}", tool.name.as_str()),
                description: tool.description.clone(),
            })
            .collect()
    }

    /// Whether the currently selected agent advertises any offered `/` tools.
    #[must_use]
    pub fn has_offered_tools(&self) -> bool {
        self.selected_colony_agent().is_some_and(|agent| !agent.tools.is_empty())
    }

    /// Whether filter pill `All` is selected.
    #[must_use]
    pub const fn filter_is_all(&self) -> bool {
        matches!(self.filter, ColonyPanelFilter::All)
    }

    /// Whether filter pill `Active` is selected.
    #[must_use]
    pub const fn filter_is_active(&self) -> bool {
        matches!(self.filter, ColonyPanelFilter::Active)
    }

    /// Whether filter pill `Needs you` is selected.
    #[must_use]
    pub const fn filter_is_needs_you(&self) -> bool {
        matches!(self.filter, ColonyPanelFilter::NeedsYou)
    }

    /// Whether filter pill `Paused` is selected.
    #[must_use]
    pub const fn filter_is_paused(&self) -> bool {
        matches!(self.filter, ColonyPanelFilter::Paused)
    }

    /// Current roster search text formatted for `TextInput`.
    #[must_use]
    pub fn search_string(&self) -> String {
        String::from(self.search_query.as_str())
    }

    /// Whether the roster search input is currently empty.
    #[must_use]
    pub fn search_is_empty(&self) -> bool {
        self.search_query.is_empty()
    }

    /// Filtered colony roster rows combining live `ColonySnapshot` agents and durable `AgentView` summaries.
    #[must_use]
    pub fn roster_rows(&self) -> Vec<RosterAgentRow> {
        let needle = self.search_query.as_str().trim().to_ascii_lowercase();
        let selected_id = self.selected_agent.agent_id();
        let theme = self.theme();
        let mut rows = Vec::new();
        if !self.cache.snapshot.agents.is_empty() {
            for agent in &self.cache.snapshot.agents {
                if !matches_colony_filter(
                    agent.status,
                    agent.archived,
                    self.filter,
                    agent.label.as_str(),
                    agent.status_detail.as_str(),
                    &needle,
                ) {
                    continue;
                }
                let depth = agent.depth.min(MAX_VISUAL_DEPTH);
                let subtitle = if !agent.status_detail.is_empty() {
                    agent.status_detail.clone()
                } else if !agent.source_file.is_empty() {
                    agent.source_file.clone()
                } else {
                    Str::copy_str(agent.path.as_str())
                };
                rows.push(RosterAgentRow {
                    id: u64::from(agent.agent_id.raw()),
                    title: agent.label.clone(),
                    subtitle,
                    status_label: Str::from_static(colony_status_label(agent.status)),
                    dot_colour: colony_status_colour(agent.status, theme),
                    indent_pixels: f32::from(depth) * DEPTH_INDENT_STEP_PIXELS,
                    selected: selected_id == Some(agent.agent_id),
                    is_ephemeral: is_ephemeral(agent.lifetime),
                });
            }
            return rows;
        }
        for summary in &self.cache.agents {
            if !matches_view_summary_filter(summary, self.filter, &needle) {
                continue;
            }
            rows.push(RosterAgentRow {
                id: u64::from(summary.agent_id.raw()),
                title: summary.title.clone(),
                subtitle: summary.branch.to_ref_name(),
                status_label: Str::from_static(agent_phase_label(summary.phase)),
                dot_colour: agent_phase_colour(summary.phase, theme),
                indent_pixels: 0.0,
                selected: selected_id == Some(summary.agent_id),
                is_ephemeral: false,
            });
        }
        rows
    }

    /// Whether the filtered roster has no matching agents.
    #[must_use]
    pub fn roster_is_empty(&self) -> bool {
        self.roster_rows().is_empty()
    }

    /// Empty-state text for the Colony Roster rail.
    #[must_use]
    pub fn roster_empty_label(&self) -> &'static str {
        if self.search_query.as_str().trim().is_empty() {
            match self.filter {
                ColonyPanelFilter::All => "No colony agents yet.",
                ColonyPanelFilter::Active => "No active colony agents.",
                ColonyPanelFilter::NeedsYou => "No agents currently need input.",
                ColonyPanelFilter::Paused => "No paused colony agents.",
            }
        } else {
            "No colony agents match this filter."
        }
    }

    /// Build status summary from `BuildView` shown in the roster footer.
    #[must_use]
    pub fn build_footer_label(&self) -> Str {
        if self.cache.build_overview.latest_label.is_empty() {
            return Str::from_static("Builds idle");
        }
        if self.cache.build_overview.queued_count > 0 {
            text!(
                "{} (+{} queued)",
                self.cache.build_overview.latest_label.as_str(),
                self.cache.build_overview.queued_count
            )
        } else {
            self.cache.build_overview.latest_label.clone()
        }
    }

    /// Source branch summary from `BranchView` shown in the roster footer.
    #[must_use]
    pub fn branch_footer_label(&self) -> Str {
        let count = self.cache.branches.len();
        if count == 0 {
            Str::from_static("Branches: syncing…")
        } else if count == 1 {
            text!("1 branch · {}", self.cache.branches[0].head)
        } else {
            text!("{count} tracked branches")
        }
    }

    /// Append-only timeline cards rendered for the selected agent.
    #[must_use]
    pub fn timeline_entries(&self) -> Vec<AgentTimelineEntry> {
        self.cache.timeline.clone()
    }

    /// Whether the selected agent's timeline is currently empty.
    #[must_use]
    pub fn timeline_is_empty(&self) -> bool {
        self.cache.timeline.is_empty()
    }

    /// Empty-state copy for the timeline inspector pane.
    #[must_use]
    pub const fn timeline_empty_label(&self) -> &'static str {
        if self.has_selected_agent() {
            "No messages in this agent yet — click Open in Dock to start chatting."
        } else {
            "Select a colony agent on the left to inspect its transcript, code source, and tools."
        }
    }

    /// Subscribes to `ColonyControl` directly whenever a capability binding is present and unsubscribed.
    fn ensure_colony_subscription(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.cache.subscription, ColonySubscriptionState::Subscribed) {
            return Ok(());
        }
        if let ColonyBinding::Bound(colony) = self.colony {
            turn.to(colony).send(&SubscribeColony)?;
            self.cache.subscription = ColonySubscriptionState::Subscribed;
        }
        Ok(())
    }

    /// Sends one [`ColonyAction`] directly over `ProtocolRef<ColonyControl>`.
    fn send_colony_action(&self, action: &ColonyAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ColonyBinding::Bound(colony) = self.colony {
            turn.to(colony).send(action)?;
        }
        Ok(())
    }

    /// Queries `AgentView::ById` directly on `Reactors` for `agent_id`.
    fn query_selected_detail(&self, agent_id: AgentId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let query = AgentQuery::ById { agent_id, max_timeline: MAX_TIMELINE_ITEMS };
        if let Ok(encoded) = to_bytes(&query) {
            if let Ok(handle) = turn.put(encoded) {
                turn.to(path::<Reactors>(()))
                    .ask(&QueryView { view: AgentView::NAME, query: handle }, &ColonyDetailQuery { agent_id })?;
            }
        }
        Ok(())
    }

    /// Queries `AgentView::ById` during `begin` when an initial agent is selected.
    fn query_initial_detail(agent_id: AgentId, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        let query = AgentQuery::ById { agent_id, max_timeline: MAX_TIMELINE_ITEMS };
        if let Ok(encoded) = to_bytes(&query) {
            if let Ok(handle) = turn.put(encoded) {
                turn.to(path::<Reactors>(()))
                    .ask(&QueryView { view: AgentView::NAME, query: handle }, &ColonyDetailQuery { agent_id })?;
            }
        }
        Ok(())
    }

    /// Applies the latest `Watched<AgentView>` snapshot into local roster state.
    fn apply_agent_watch(&mut self) {
        let cache = &mut *self.cache;
        if let Some(AgentAnswer::Roster(roster)) = cache.agent_watch.value() {
            cache.agents.clone_from(&roster.agents);
        }
    }

    /// Applies the latest `Watched<BranchView>` snapshot into local branch state.
    fn apply_branch_watch(&mut self) {
        let cache = &mut *self.cache;
        if let Some(snapshot) = cache.branch_watch.value() {
            cache.branches.clone_from(&snapshot.heads);
        }
    }

    /// Applies the latest `Watched<BuildView>` snapshot into local build overview state.
    fn apply_build_watch(&mut self) {
        if let Some(snapshot) = self.cache.build_watch.value() {
            self.cache.build_overview = BuildOverview::from_snapshot(snapshot);
        }
    }

    /// Selects `agent_id` in the workbench, notifies `Desk`, and loads its append-only timeline directly from `AgentView`.
    fn focus_agent(&mut self, agent_id: AgentId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.selected_agent = ColonySelectedAgent::Selected(agent_id);
        self.cache.timeline.clear();
        self.query_selected_detail(agent_id, turn)?;
        turn.to(self.host).send(&ColonyPanelEvent::SelectedAgentChanged { selected: self.selected_agent })?;
        Ok(())
    }
}

#[aethereal_ui::events]
impl ColonyPanel {
    pub fn set_filter_all(&mut self) {
        self.filter = ColonyPanelFilter::All;
    }

    pub fn set_filter_active(&mut self) {
        self.filter = ColonyPanelFilter::Active;
    }

    pub fn set_filter_needs_you(&mut self) {
        self.filter = ColonyPanelFilter::NeedsYou;
    }

    pub fn set_filter_paused(&mut self) {
        self.filter = ColonyPanelFilter::Paused;
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_search(&mut self, value: String) {
        self.search_query = Str::from_owned(value);
    }

    pub fn select_roster_agent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        self.focus_agent(agent_id, turn)
    }

    pub fn open_selected_in_dock(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ColonySelectedAgent::Selected(agent_id) = self.selected_agent {
            turn.to(self.host).send(&ColonyPanelEvent::OpenAgentInDock { agent_id })?;
        }
        Ok(())
    }

    pub fn open_selected_code(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(agent) = self.selected_colony_agent() {
            if !agent.source_file.is_empty() {
                turn.to(self.host).send(&ColonyPanelEvent::OpenAgentCode {
                    agent_id: agent.agent_id,
                    path: agent.source_file.clone(),
                })?;
            }
        }
        Ok(())
    }

    pub fn keep_selected_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ColonySelectedAgent::Selected(agent_id) = self.selected_agent {
            self.send_colony_action(&ColonyAction::KeepAgent { agent_id }, turn)?;
        }
        Ok(())
    }

    pub fn toggle_pause_selected_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ColonySelectedAgent::Selected(agent_id) = self.selected_agent {
            let is_paused = self.selected_colony_agent().is_some_and(|agent| agent.status == AgentStatus::Paused);
            let control = if is_paused {
                AgentControl::Resume
            } else {
                AgentControl::Pause
            };
            self.send_colony_action(
                &ColonyAction::ControlAgent {
                    agent_id,
                    control,
                    reason: Str::from_static("toggled from Colony panel"),
                },
                turn,
            )?;
        }
        Ok(())
    }

    pub fn archive_selected_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ColonySelectedAgent::Selected(agent_id) = self.selected_agent {
            self.send_colony_action(
                &ColonyAction::ControlAgent {
                    agent_id,
                    control: AgentControl::Archive,
                    reason: Str::from_static("archived from Colony panel"),
                },
                turn,
            )?;
        }
        Ok(())
    }
}

#[actor(
    parent = Anywhere,
    key = u64,
    depends(Reactors),
    with(aethereal_ui::screen)
)]
impl ColonyPanel {
    fn begin(config: ColonyPanelConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.pin.frame);
        let ui = Screen::begin(target, config.pin.viewport, turn)?;
        let mut cache = Ephemeral::new(ColonyPanelCache::default());
        let _ = cache.agent_watch.watch(
            AgentQuery::Roster { active_lru_cap: 16, include_deleted: false },
            turn,
            ColonyWatch::Agents,
        )?;
        let _ = cache.branch_watch.watch(BranchQuery::All, turn, ColonyWatch::Branches)?;
        let _ = cache.build_watch.watch(BuildQuery::Overview { recent: 1 }, turn, ColonyWatch::Builds)?;
        if let ColonyBinding::Bound(colony) = config.colony {
            turn.to(colony).send(&SubscribeColony)?;
            cache.subscription = ColonySubscriptionState::Subscribed;
        }
        if let ColonySelectedAgent::Selected(agent_id) = config.selected_agent {
            Self::query_initial_detail(agent_id, turn)?;
        }

        Ok(Self {
            ui,
            theme: config.theme,
            selected_agent: config.selected_agent,
            filter: ColonyPanelFilter::All,
            search_query: Str::empty(),
            colony: config.colony,
            host: config.host,
            cache,
        })
    }

    #[tell]
    fn command(&mut self, command: ColonyPanelCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match command {
            ColonyPanelCommand::SelectAgent { selected } => {
                if self.selected_agent != selected {
                    self.selected_agent = selected;
                    self.cache.timeline.clear();
                    if let ColonySelectedAgent::Selected(agent_id) = selected {
                        self.query_selected_detail(agent_id, turn)?;
                    }
                }
            }
            ColonyPanelCommand::SetTheme { theme } => {
                self.theme = theme;
            }
            ColonyPanelCommand::SetUiScale { scale } => {
                self.ui.set_ui_scale(scale);
            }
            ColonyPanelCommand::Close => {
                turn.close();
            }
        }
        Ok(())
    }

    #[tell]
    fn grant_colony(&mut self, grant: GrantColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony = ColonyBinding::Bound(grant.colony);
        self.cache.subscription = ColonySubscriptionState::Idle;
        self.ensure_colony_subscription(turn)
    }

    #[tell]
    fn colony_snapshot(&mut self, snapshot: ColonySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.cache.snapshot = snapshot;
        if let ColonySelectedAgent::Selected(agent_id) = self.selected_agent {
            self.query_selected_detail(agent_id, turn)?;
        }
        Ok(())
    }

    #[tell]
    fn colony_tool_result(&mut self, result: ColonyToolResult) {
        self.cache.last_tool_notice = text!(
            "/{} {}",
            result.tool_name.as_str(),
            if result.succeeded {
                "succeeded"
            } else {
                "failed"
            }
        );
    }

    #[answer]
    fn view_watched(
        &mut self,
        (answered, watch): (Answered<ViewWatched>, ColonyWatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match watch {
            ColonyWatch::Agents(ticket) => {
                if self.cache.agent_watch.on_watched(ticket, answered, turn)? {
                    if matches!(self.cache.agent_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                        let _ = turn
                            .to(path::<Reactors>(()))
                            .ask(&AwaitView { view: AgentView::NAME }, &ColonyAwaitView::Agents);
                    } else {
                        self.apply_agent_watch();
                    }
                }
            }
            ColonyWatch::Branches(ticket) => {
                if self.cache.branch_watch.on_watched(ticket, answered, turn)? {
                    if matches!(self.cache.branch_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                        let _ = turn
                            .to(path::<Reactors>(()))
                            .ask(&AwaitView { view: BranchView::NAME }, &ColonyAwaitView::Branches);
                    } else {
                        self.apply_branch_watch();
                    }
                }
            }
            ColonyWatch::Builds(ticket) => {
                if self.cache.build_watch.on_watched(ticket, answered, turn)? {
                    if matches!(self.cache.build_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                        let _ = turn
                            .to(path::<Reactors>(()))
                            .ask(&AwaitView { view: BuildView::NAME }, &ColonyAwaitView::Builds);
                    } else {
                        self.apply_build_watch();
                    }
                }
            }
        }
        Ok(())
    }

    #[answer]
    fn view_available(
        &mut self,
        (answered, which): (Answered<ViewAvailable>, ColonyAwaitView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(ViewAvailable::Ready)) {
            return Ok(());
        }
        match which {
            ColonyAwaitView::Agents => {
                let _ = self.cache.agent_watch.watch(
                    AgentQuery::Roster { active_lru_cap: 16, include_deleted: false },
                    turn,
                    ColonyWatch::Agents,
                )?;
            }
            ColonyAwaitView::Branches => {
                let _ = self.cache.branch_watch.watch(BranchQuery::All, turn, ColonyWatch::Branches)?;
            }
            ColonyAwaitView::Builds => {
                let _ = self.cache.build_watch.watch(BuildQuery::Overview { recent: 1 }, turn, ColonyWatch::Builds)?;
            }
        }
        Ok(())
    }

    #[tell]
    fn view_updated(&mut self, update: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.cache.agent_watch.on_updated(&update, turn) {
            self.apply_agent_watch();
            if let ColonySelectedAgent::Selected(agent_id) = self.selected_agent {
                self.query_selected_detail(agent_id, turn)?;
            }
            return Ok(());
        }
        if self.cache.branch_watch.on_updated(&update, turn) {
            self.apply_branch_watch();
            return Ok(());
        }
        if self.cache.build_watch.on_updated(&update, turn) {
            self.apply_build_watch();
        }
        Ok(())
    }

    #[tell]
    fn detail_pushed(&mut self, detail: AgentDetail) {
        if self.selected_agent.agent_id() == Some(detail.summary.agent_id) {
            self.apply_agent_detail(&detail);
        }
    }

    #[answer]
    fn detail_queried(
        &mut self,
        (answered, query): (Answered<ViewQueried>, ColonyDetailQuery),
        turn: &mut Turn<'_, Self>,
    ) {
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = answered else {
            return;
        };
        if self.selected_agent.agent_id() != Some(query.agent_id) {
            return;
        }
        let bytes = turn.read(&payload);
        let mut budget = Budget::new(bytes.len().saturating_mul(8).max(1 << 20));
        let decoded = from_bytes::<AgentAnswer>(bytes, &mut budget);
        let Ok(AgentAnswer::Detail(Some(detail))) = decoded else {
            return;
        };
        self.apply_agent_detail(&detail);
    }
}

impl ColonyPanel {
    /// Applies a decoded [`AgentDetail`] into the panel's timeline cache.
    pub fn apply_agent_detail(&mut self, detail: &AgentDetail) {
        self.cache.timeline = build_timeline_entries(detail);
    }
}

#[cfg(aethereal_guest)]
aethereal_actor::guest!(ColonyPanel);

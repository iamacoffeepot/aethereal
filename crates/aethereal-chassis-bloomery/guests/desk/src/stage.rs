//! Active stage switcher, blank stage canvas, lens tabs, transport controls, and step recording for [`Desk`].

use crate::Desk;
use crate::desk_state::ProjectRenameState;
use crate::items::{
    AppActionItem, ArchivedProjectItem, DrawerTab, ProjectSidebarItem, RailSide, RecordedFrame, StageLens,
    format_activity_counts, stage_display_name,
};
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_desk_ui::state::Visibility;
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_llm::MediaRef;
use aethereal_bloomery_stage::{
    PaneId, ProjectId, ProjectRosterState, StageAgentScope, StageBusCommand, StageControl, StageId, StagePlayback,
    StageRect, StageState, StageViewerAction, WorkerPhase,
};
use aethereal_data::{Str, text};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::SvgSource;

#[aethereal_ui::events]
impl Desk {
    /// 34px Stage Lens Strip shown whenever Desk is NOT in explicit full-bleed Play Mode (`Play` / `F1`).
    /// Collapsing both Left and Right sidebars independently keeps the stage tabs and toolbar intact.
    #[must_use]
    pub fn show_stage_lens_strip(&self) -> bool {
        !self.is_play_mode_active()
    }

    #[must_use]
    pub fn has_open_overlay_tab(&self) -> bool {
        self.show_agent_stage_surface()
            || self.show_history_stage_surface()
            || self.show_code_stage_surface()
            || self.show_inbox_stage_surface()
            || (self.show_file_stage_surface() && !self.is_actor_file_viewer_active())
    }

    #[must_use]
    pub fn has_stage_well_overlay(&self) -> bool {
        self.show_empty_workspace_canvas() || self.has_open_overlay_tab()
    }

    #[must_use]
    pub fn listen_stage_click(&self) -> bool {
        self.state.visibility() == Visibility::Open
            && (!self.is_on_void() || self.is_standalone_stage_tab_active())
            && !self.has_stage_well_overlay()
    }

    #[must_use]
    pub fn stage_well_left_pixels(&self) -> f32 {
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        match self.rail_side {
            RailSide::Right => left_sidebar_w,
            RailSide::Left => left_sidebar_w + self.dock_width_pixels(),
        }
    }

    #[must_use]
    pub fn stage_well_width_pixels(&self) -> f32 {
        (self.viewport_width_pixels() - self.projects_sidebar_width_pixels() - self.dock_width_pixels()).max(0.0)
    }

    #[must_use]
    pub fn stage_well_overlay_height_pixels(&self) -> f32 {
        (self.viewport_height_pixels() - self.titlebar_height_pixels() - styles::STAGE_LENS_STRIP_HEIGHT_PIXELS)
            .max(200.0)
    }

    #[must_use]
    pub const fn active_stage_id(&self) -> StageId {
        self.stage_hub.active_stage
    }

    #[must_use]
    pub fn active_stage_state(&self) -> Option<&StageState> {
        let active = self.active_stage_id();
        self.stage_hub.stages.iter().find(|item| item.id == active)
    }

    #[must_use]
    pub fn active_stage_tick(&self) -> u64 {
        if let Some(tab) = self.active_standalone_stage_tab() {
            return tab.tick;
        }
        self.active_stage_state().map_or(0, |state| state.tick)
    }

    #[must_use]
    pub fn active_stage_summary(&self) -> &str {
        if let Some(tab) = self.active_standalone_stage_tab() {
            return tab.summary.as_str();
        }
        self.active_stage_state().map_or("", |state| state.summary.as_str())
    }

    #[must_use]
    pub fn active_stage_is_blank(&self) -> bool {
        self.active_stage_state().is_some_and(|state| state.is_blank)
    }

    /// Whether the currently open project failed automatic upgrade and is awaiting an agent port.
    #[must_use]
    pub fn active_stage_is_upgrade_failed(&self) -> bool {
        self.active_stage_id().project().is_some_and(|project| self.is_stage_upgrade_failed(project))
    }

    /// Whether Desk is viewing a project stage that does not yet have a live mounted actor (for example a failed
    /// upgrade or one currently being ported by an agent).
    #[must_use]
    pub fn active_stage_is_unmounted(&self) -> bool {
        !self.is_on_void() && self.active_stage_state().is_none()
    }

    /// Whether the center well renders the calm opaque Empty Workspace surface (any user project with 0 active tabs,
    /// or an unmounted/failed project when not viewing another center tab).
    #[must_use]
    pub fn show_empty_workspace_canvas(&self) -> bool {
        !self.is_on_void() && self.active_lens == StageLens::Empty
    }

    /// Whether the centered Empty Workspace card is visible inside the empty workspace surface.
    #[must_use]
    pub fn show_empty_workspace_card(&self) -> bool {
        self.show_empty_workspace_canvas()
    }

    /// Calm opaque workspace backdrop separating empty projects (or closed app tabs) from Void's ASCII ocean.
    #[must_use]
    pub fn empty_workspace_backdrop_colour(&self) -> Colour {
        styles::chrome(self.theme).sidebar_bg
    }

    /// Primary heading displayed inside the centered Empty Workspace card.
    #[must_use]
    pub fn empty_workspace_title(&self) -> Str {
        if self.active_stage_is_upgrade_failed() {
            return text!("{} is out of date", self.active_stage_title());
        }
        if self.active_stage_is_unmounted() {
            return text!("Rebuilding {}", self.active_stage_title());
        }
        self.active_stage_title()
    }

    /// Secondary guidance text displayed inside the centered Empty Workspace card.
    #[must_use]
    pub fn empty_workspace_subtitle(&self) -> &'static str {
        if self.active_stage_is_upgrade_failed() {
            return "Automatic rebuild failed — ask Chat to port and rebuild this project.";
        }
        if self.active_stage_is_unmounted() {
            return "Preparing workspace — follow progress in Chat.";
        }
        "Open a file from Files, or start a conversation in Chat."
    }

    /// Whether the Empty Workspace card offers a 1-click button to reopen this project's runnable App tab.
    #[must_use]
    pub fn show_empty_workspace_run_btn(&self) -> bool {
        self.is_on_playable_stage()
    }

    /// Label on the 1-click runnable App reopen button inside the Empty Workspace card.
    #[must_use]
    pub fn empty_workspace_run_label(&self) -> Str {
        text!("Open {}", self.active_stage_title())
    }

    #[must_use]
    pub fn is_on_playable_stage(&self) -> bool {
        !self.is_on_void() && !self.active_stage_is_blank() && !self.active_stage_is_unmounted()
    }

    #[must_use]
    pub const fn is_on_void(&self) -> bool {
        self.active_stage_id().is_void()
    }

    #[must_use]
    pub fn blank_stage_rect(&self) -> StageRect {
        self.stage_well_rect_ui().unwrap_or_else(|| StageRect {
            x: 0.0,
            y: 0.0,
            width: self.viewport_width_pixels(),
            height: self.viewport_height_pixels(),
        })
    }

    #[must_use]
    pub fn blank_stage_left_pixels(&self) -> f32 {
        self.blank_stage_rect().x
    }

    #[must_use]
    pub fn blank_stage_top_pixels(&self) -> f32 {
        self.blank_stage_rect().y
    }

    #[must_use]
    pub fn blank_stage_width_pixels(&self) -> f32 {
        self.blank_stage_rect().width
    }

    #[must_use]
    pub fn blank_stage_height_pixels(&self) -> f32 {
        self.blank_stage_rect().height
    }

    #[must_use]
    pub fn inspect_stage_id(&self) -> Str {
        self.active_stage_id().pin_label().unwrap_or_else(|| Str::from_static("void"))
    }

    /// Whether the currently focused stage declares handling `StagePlayback` in `aethereal.declared`
    /// (Bloomery ADR-0003 §2.2, ADR-0007 §2.4).
    #[must_use]
    pub fn active_stage_supports_playback(&self) -> bool {
        if let Some(tab) = self.active_standalone_stage_tab() {
            return tab.supports_playback;
        }
        self.active_stage_state().is_some_and(|state| state.supports_playback)
    }

    /// Whether the `+1 | +5 | +30` deterministic frame-step buttons should render in the active stage header.
    #[must_use]
    pub fn show_stage_step_buttons(&self) -> bool {
        self.active_stage_supports_playback()
    }

    #[must_use]
    pub fn active_stage_paused(&self) -> bool {
        if let Some(tab) = self.active_standalone_stage_tab() {
            return tab.supports_playback && tab.paused;
        }
        self.active_stage_state().is_some_and(|state| state.supports_playback && state.paused)
    }

    #[must_use]
    pub fn pause_tooltip(&self) -> &'static str {
        if self.active_stage_paused() {
            "Resume live simulation"
        } else {
            "Pause simulation"
        }
    }

    #[must_use]
    pub fn rec_tooltip(&self) -> &'static str {
        if self.is_recording() {
            "Stop step-recording and attach frame sequence chip"
        } else {
            "Start step-recording (captures each step, stroke, and pin)"
        }
    }

    #[must_use]
    pub fn active_stage_title(&self) -> Str {
        if let Some(tab) = self.active_standalone_stage_tab() {
            return tab.title.clone();
        }
        stage_display_name(self.active_stage_id(), &self.stage_hub.stages)
    }

    /// Whether the active project currently has its closable runnable App tab open in the center tab bar.
    #[must_use]
    pub fn has_open_app_tab(&self) -> bool {
        self.active_stage_id()
            .project()
            .is_some_and(|project| self.is_on_playable_stage() && self.drawer_cache.open_app_tabs.contains(&project))
    }

    /// Whether the closable runnable App tab is currently focused in the center well.
    #[must_use]
    pub fn is_app_lens_active(&self) -> bool {
        self.active_lens == StageLens::App && self.has_open_app_tab()
    }

    /// Whether a closable standalone Stage tab (`Pong`, `Particle Sandbox`, etc.) is currently focused in the center well.
    #[must_use]
    pub fn is_standalone_stage_tab_active(&self) -> bool {
        self.active_standalone_stage_tab().is_some()
    }

    /// Whether the contextual 42px runnable App header bar (`Pause`, `Step`, `Record`, `Play`, stage actions) is
    /// visible above the live Board-layer app (hidden automatically in full-bleed `F1` Play Mode).
    #[must_use]
    pub fn show_app_stage_header(&self) -> bool {
        (self.is_app_lens_active() || self.is_standalone_stage_tab_active()) && self.show_stage_lens_strip()
    }

    /// Whether the center well is wide enough to show the secondary status/summary readout beside the title.
    #[must_use]
    pub fn show_app_stage_meta(&self) -> bool {
        let min_width = if self.has_active_stage_actions() {
            740.0
        } else {
            560.0
        };
        if self.stage_well_width_pixels() < min_width {
            return false;
        }
        self.active_stage_supports_playback() || !self.active_stage_summary().is_empty()
    }

    /// Quiet status/tick readout rendered beside the title inside the runnable App tab's 42px header bar.
    #[must_use]
    pub fn app_stage_meta_label(&self) -> Str {
        let summary = self.active_stage_summary();
        if !self.active_stage_supports_playback() {
            return Str::copy_str(summary);
        }
        let tick = self.active_stage_tick();
        if self.active_stage_paused() {
            if summary.is_empty() {
                text!("Paused · T:{tick}")
            } else {
                text!("{summary} · Paused")
            }
        } else if summary.is_empty() {
            text!("Running · T:{tick}")
        } else {
            Str::copy_str(summary)
        }
    }

    /// Custom stage actions offered by the active runnable App for its 42px header bar.
    #[must_use]
    pub fn active_stage_action_items(&self) -> Vec<AppActionItem> {
        if let Some(tab) = self.active_standalone_stage_tab() {
            return tab
                .actions
                .iter()
                .enumerate()
                .map(|(index, action)| AppActionItem { id: index as u64, label: action.label.clone() })
                .collect();
        }
        let Some(state) = self.active_stage_state() else {
            return Vec::new();
        };
        state
            .actions
            .iter()
            .enumerate()
            .map(|(index, action)| AppActionItem { id: index as u64, label: action.label.clone() })
            .collect()
    }

    /// Whether the active runnable App exposes any custom stage action buttons in its header bar.
    #[must_use]
    pub fn has_active_stage_actions(&self) -> bool {
        if let Some(tab) = self.active_standalone_stage_tab() {
            return !tab.actions.is_empty();
        }
        self.active_stage_state().is_some_and(|state| !state.actions.is_empty())
    }

    /// Clear `Project / Stage` titlebar breadcrumb without duplicate `X / X` or legacy `Studio (Void)` labels.
    #[must_use]
    pub fn titlebar_breadcrumb_label(&self) -> Str {
        let project_label = if self.is_on_void() {
            Str::empty()
        } else {
            stage_display_name(self.active_stage_id(), &self.stage_hub.stages)
        };
        let scope_prefix = if project_label.is_empty() {
            Str::from_static("Bloomery")
        } else {
            project_label.clone()
        };
        if self.recording.active {
            return text!("REC {}f · {}", self.recording.frames.len(), scope_prefix.as_str());
        }
        if self.state.waits() {
            return text!("Working · {}", scope_prefix.as_str());
        }
        let format_pair = |view: &str| -> Str {
            if project_label.is_empty() {
                Str::copy_str(view)
            } else if project_label.as_str().eq_ignore_ascii_case(view) {
                project_label.clone()
            } else {
                text!("{} / {view}", project_label.as_str())
            }
        };
        match self.active_lens {
            StageLens::Empty => scope_prefix,
            StageLens::App => format_pair("App"),
            StageLens::StageTab(tab_id) => {
                let stage_label = self
                    .stage_hub
                    .viewer
                    .open_stages
                    .iter()
                    .find(|tab| tab.tab_id == tab_id)
                    .map_or("Stage", |tab| tab.title.as_str());
                format_pair(stage_label)
            }
            StageLens::Agent { .. } => format_pair("Agent"),
            StageLens::History => format_pair("History"),
            StageLens::Code { .. } => format_pair("Code"),
            StageLens::Inbox => format_pair("Inbox"),
            StageLens::File => {
                let tab = self.file_tab_label();
                let view_label = if tab.is_empty() {
                    Str::from_static("File")
                } else {
                    tab
                };
                format_pair(view_label.as_str())
            }
        }
    }

    /// Tooltip for the titlebar Inspector panel toggle button.
    #[must_use]
    pub fn inspector_panel_tooltip(&self) -> &'static str {
        if self.right_panel_open() {
            "Hide Inspector panel (F1)"
        } else {
            "Show Inspector panel (F1)"
        }
    }

    /// Whether any closable instanced lens tab (App, Review, Agent, History, or File) is currently open.
    #[must_use]
    pub fn has_any_instanced_lens_tab(&self) -> bool {
        self.has_open_app_tab()
            || self.has_open_stage_tabs()
            || self.has_open_code_stage()
            || self.has_open_inbox_stage()
            || self.has_open_agent_stage_tab()
            || self.is_history_lens_active()
            || self.has_open_file_tab()
    }

    /// Preferred lens when entering or focusing the active project: its own open Stage tab if present, else its open
    /// App tab, else its open File tab, else `StageLens::Empty`.
    #[must_use]
    pub fn default_lens_for_active_stage(&self) -> StageLens {
        let active_project = self.active_stage_id();
        if let Some(tab) = self.stage_hub.viewer.open_stages.iter().rev().find(|t| t.project == active_project) {
            StageLens::StageTab(tab.tab_id)
        } else if self.has_open_app_tab() {
            StageLens::App
        } else if self.has_open_file_tab() {
            StageLens::File
        } else {
            StageLens::Empty
        }
    }

    /// Next open lens to focus after closing a tab, landing cleanly on `StageLens::Empty` when 0 tabs remain.
    #[must_use]
    pub fn fallback_lens_after_close(&self) -> StageLens {
        let active_project = self.active_stage_id();
        if let Some(tab) = self.stage_hub.viewer.open_stages.iter().rev().find(|t| t.project == active_project) {
            StageLens::StageTab(tab.tab_id)
        } else if self.has_open_app_tab() {
            StageLens::App
        } else if self.has_open_file_tab() {
            StageLens::File
        } else if let Some(agent_id) = self.drawer_cache.colony.open_code_agent {
            StageLens::Code { agent_id }
        } else if self.has_open_inbox_stage() {
            StageLens::Inbox
        } else if let super::OpenAgentStage::Agent(agent_id) = self.open_agent_stage {
            StageLens::Agent { agent_id }
        } else {
            StageLens::Empty
        }
    }

    /// Opens the App tab of every project whose stage is playable for the first time, and answers whether the active
    /// stage's project is one of them.
    pub fn open_newly_playable_app_tabs(&mut self) -> bool {
        let active_project = self.active_stage_id().project();
        let mut opened_active = false;
        for state in &self.stage_hub.stages {
            let StageId::Project(project) = state.id else {
                continue;
            };
            let is_known = self.drawer_cache.known_playable_stages.contains(&project);
            if state.is_blank || is_known {
                continue;
            }

            self.drawer_cache.known_playable_stages.push(project);
            if !self.drawer_cache.open_app_tabs.contains(&project) {
                self.drawer_cache.open_app_tabs.push(project);
            }
            if active_project == Some(project) {
                opened_active = true;
            }
        }
        opened_active
    }

    /// Reconciles closable runnable App tabs whenever `StageHubSnapshot` reports newly playable stages (for example
    /// on boot or completing a build), auto-opening their App tab without reopening tabs the user
    /// explicitly closed.
    pub fn reconcile_playable_app_tabs(&mut self, prev_stage: StageId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let active_stage = self.active_stage_id();
        let newly_opened_active = self.open_newly_playable_app_tabs();
        if active_stage != prev_stage {
            let next_lens = self.default_lens_for_active_stage();
            self.set_active_lens(next_lens, turn)?;
        } else if newly_opened_active && self.active_lens == StageLens::Empty {
            self.set_active_lens(StageLens::App, turn)?;
        } else if self.active_lens == StageLens::App && !self.has_open_app_tab() {
            let fallback = self.fallback_lens_after_close();
            self.set_active_lens(fallback, turn)?;
        }
        Ok(())
    }

    /// Opens (or focuses) the closable runnable App tab for the active playable project.
    pub fn select_app_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(project) = self.active_stage_id().project() else {
            return Ok(());
        };
        if !self.is_on_playable_stage() {
            return Ok(());
        }
        if !self.drawer_cache.known_playable_stages.contains(&project) {
            self.drawer_cache.known_playable_stages.push(project);
        }
        if !self.drawer_cache.open_app_tabs.contains(&project) {
            self.drawer_cache.open_app_tabs.push(project);
        }
        self.set_active_lens(StageLens::App, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Closes the active project's runnable App tab, pausing the hidden app and falling back cleanly to another open
    /// tab or Empty Workspace.
    pub fn close_app_tab(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(project) = self.active_stage_id().project() else {
            return Ok(());
        };
        self.drawer_cache.open_app_tabs.retain(|item| *item != project);
        if self.is_on_playable_stage() && !self.active_stage_paused() {
            self.set_stage_paused(true, turn)?;
        }
        if self.active_lens == StageLens::App {
            let next = self.fallback_lens_after_close();
            self.set_active_lens(next, turn)?;
        }
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Opens the right-side `Files` drawer from the Empty Workspace quick-action button.
    pub fn open_files_from_empty_workspace(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Files;
        self.queue_open = false;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.request_file_browser_root(turn)?;
        self.sync_stage_rect(turn)
    }

    /// Dispatches one custom `StageAction` clicked in the runnable App tab's 42px header bar.
    pub fn trigger_active_stage_action(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        if let StageLens::StageTab(tab_id) = self.active_lens {
            let action_id = usize::try_from(index)
                .ok()
                .and_then(|idx| self.active_standalone_stage_tab()?.actions.get(idx))
                .map(|action| action.id.clone());
            let Some(action_id) = action_id else {
                return Ok(());
            };
            return self.send_stage_command(
                &StageBusCommand::Viewer(StageViewerAction::ControlStageTab {
                    pane: PaneId::PRIMARY,
                    tab_id,
                    control: StageControl::TriggerAction(action_id),
                }),
                turn,
            );
        }
        let Some(project) = self.active_stage_id().project() else {
            return Ok(());
        };
        let action = usize::try_from(index).ok().and_then(|index| self.active_stage_state()?.actions.get(index));
        let Some(action_id) = action.map(|action| action.id.clone()) else {
            return Ok(());
        };
        self.send_stage_command(&StageBusCommand::TriggerAction { stage: project, action: action_id }, turn)
    }

    /// Switches [`Desk::active_lens`], coordinating per-`(agent, stage)` markup isolation, file-viewer
    /// activation/suspension, and stage-rect synchronization.
    pub fn set_active_lens(&mut self, next: StageLens, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let was_file = self.active_lens == StageLens::File;
        let was_stage_tab = matches!(self.active_lens, StageLens::StageTab(_));
        let next_is_stage_tab = matches!(next, StageLens::StageTab(_));
        self.active_lens = next;
        self.sync_active_markup_buffer();
        if (was_file && next != StageLens::File && !next_is_stage_tab)
            || (was_stage_tab && !next_is_stage_tab && next != StageLens::File)
        {
            self.notify_viewer_deactivate(turn)?;
        } else if let StageLens::StageTab(tab_id) = next {
            if self.stage_hub.viewer.active_stage_tab != Some(tab_id) {
                self.send_stage_command(
                    &StageBusCommand::Viewer(StageViewerAction::SelectStageTab { pane: PaneId::PRIMARY, tab_id }),
                    turn,
                )?;
            }
        } else if next == StageLens::File {
            self.notify_viewer_open_active_file(turn)?;
        }
        self.reveal_active_lens_tab();
        self.sync_stage_rect(turn)
    }

    /// Scrolls the horizontal center tab strip (`LensTabsScroll`) so the currently active tab is visible.
    pub fn reveal_active_lens_tab(&mut self) {
        use crate::{DeskNode, LensStripNode};
        use aethereal_ui::{ItemKey, Segment};
        let path = match self.active_lens {
            StageLens::Empty => return,
            StageLens::App => DeskNode::LensStrip(LensStripNode::LensAppTab).path(),
            StageLens::Agent { .. } => DeskNode::LensStrip(LensStripNode::LensAgentTab).path(),
            StageLens::History => DeskNode::LensStrip(LensStripNode::LensHistoryTab).path(),
            StageLens::Code { .. } => DeskNode::LensStrip(LensStripNode::LensCodeTab).path(),
            StageLens::Inbox => DeskNode::LensStrip(LensStripNode::LensInboxTab).path(),
            StageLens::StageTab(tab_id) => {
                DeskNode::LensStrip(LensStripNode::LensStageTabsRow).path().child(Segment::Item(ItemKey::new(tab_id.0)))
            }
            StageLens::File => {
                let Some(tab) = self.active_open_file_tab() else {
                    return;
                };
                DeskNode::LensStrip(LensStripNode::LensFileTabsRow)
                    .path()
                    .child(Segment::Item(ItemKey::new(u64::from(tab.id.raw()))))
            }
        };
        self.ui.reveal(&path);
    }

    #[must_use]
    pub fn other_stage_has_activity(&self) -> bool {
        let current = self.active_stage_id();
        let other_worker_or_patch = self.stage_hub.workers.iter().any(|job| {
            matches!(job.phase, WorkerPhase::Editing | WorkerPhase::Compiling | WorkerPhase::Verifying)
                && job.stage != current
        }) || self.stage_hub.patches.iter().any(|patch| patch.stage != current);
        if other_worker_or_patch {
            return true;
        }
        self.has_stage_upgrades()
    }

    #[must_use]
    pub fn all_project_entries(&self) -> Vec<(StageId, Str, bool)> {
        let mut entries: Vec<(StageId, Str, bool)> = Vec::new();
        for state in &self.stage_hub.stages {
            if state.id.is_void() {
                continue;
            }
            let title = if state.title.is_empty() {
                stage_display_name(state.id, &self.stage_hub.stages)
            } else {
                state.title.clone()
            };
            entries.push((state.id, title, state.is_blank));
        }
        for upgrade in self.stage_upgrade_entries() {
            let stage = StageId::Project(upgrade.stage);
            if entries.iter().any(|(existing_id, _, _)| *existing_id == stage) {
                continue;
            }
            entries.push((stage, upgrade.stage.codename(), false));
        }
        for &project in self.porting_stage_ids() {
            let stage = StageId::Project(project);
            if entries.iter().any(|(existing_id, _, _)| *existing_id == stage) {
                continue;
            }
            entries.push((stage, project.codename(), false));
        }
        if let StageId::Project(active_project) = self.active_stage_id() {
            let stage = StageId::Project(active_project);
            if !entries.iter().any(|(existing_id, _, _)| *existing_id == stage) {
                entries.push((stage, active_project.codename(), false));
            }
        }

        // A project put away in an earlier launch is not restored, so only the roster knows of it.
        let rostered = self.stage_hub.project_roster.iter().map(|entry| entry.project);
        for project in self.archived_stages.iter().copied().chain(rostered) {
            let stage = StageId::Project(project);
            if entries.iter().any(|(existing_id, _, _)| *existing_id == stage) {
                continue;
            }
            entries.push((stage, project.codename(), false));
        }
        entries
    }

    /// Allocates a fresh [`ProjectId`] strictly above every project identifier seen across live stages,
    /// archived/deleted stages, stage upgrades, and all historical project-scoped agents, workers, or patches.
    #[must_use]
    pub fn next_fresh_project_id(&self) -> ProjectId {
        let mut next = ProjectId::new(1);
        let bump = |project: ProjectId, acc: &mut ProjectId| {
            *acc = (*acc).max(project.next());
        };
        for stage in &self.stage_hub.stages {
            if let Some(project) = stage.id.project() {
                bump(project, &mut next);
            }
        }
        for &project in &self.archived_stages {
            bump(project, &mut next);
        }
        for &project in &self.deleted_stages {
            bump(project, &mut next);
        }
        for upgrade in self.stage_upgrade_entries() {
            bump(upgrade.stage, &mut next);
        }
        for agent in &self.stage_hub.agents {
            if let StageAgentScope::Project(project) = agent.scope {
                bump(project, &mut next);
            }
        }
        for worker in &self.stage_hub.workers {
            if let Some(project) = worker.stage.project() {
                bump(project, &mut next);
            }
        }
        for patch in &self.stage_hub.patches {
            if let Some(project) = patch.stage.project() {
                bump(project, &mut next);
            }
        }
        next
    }

    #[must_use]
    pub fn is_stage_archived(&self, stage: StageId) -> bool {
        stage.project().is_some_and(|project| self.archived_stages.contains(&project))
    }

    #[must_use]
    pub fn is_stage_deleted(&self, stage: StageId) -> bool {
        stage.project().is_some_and(|project| self.deleted_stages.contains(&project))
    }

    #[must_use]
    pub fn is_project_expanded(&self, stage: StageId) -> bool {
        self.expanded_projects.contains(&stage)
    }

    pub fn ensure_project_expanded(&mut self, stage: StageId) {
        if !self.is_project_expanded(stage) {
            self.expanded_projects.push(stage);
        }
    }

    #[must_use]
    pub fn active_project_items(&self) -> Vec<ProjectSidebarItem> {
        let active_id = self.active_stage_id();
        self.all_project_entries()
            .into_iter()
            .enumerate()
            .filter(|(_, (id, _, _))| !self.is_stage_archived(*id) && !self.is_stage_deleted(*id))
            .map(|(index, (id, title, is_blank))| {
                let stage_index = index as u64;
                let is_rebuilding = id.project().is_some_and(|p| self.is_stage_rebuilding(p));
                let is_upgrade_failed = id.project().is_some_and(|p| self.is_stage_upgrade_failed(p));
                let is_porting = id.project().is_some_and(|p| self.is_stage_porting(p));
                let active = !is_rebuilding && active_id == id;
                let badge = self.stage_activity_badge(id);
                let has_activity = !badge.is_empty();
                let meta = if is_rebuilding {
                    Str::from_static("Rebuilding…")
                } else if is_upgrade_failed {
                    Str::from_static("Out of date")
                } else if has_activity {
                    badge
                } else if is_porting {
                    Str::from_static("Porting…")
                } else {
                    let _ = is_blank;
                    Str::empty()
                };
                let has_meta = !meta.is_empty();
                let dot_colour = if is_rebuilding {
                    Colour { alpha: 0.55, ..styles::chrome(self.theme).ink_muted }
                } else if is_upgrade_failed || is_porting {
                    styles::chrome(self.theme).dot_working
                } else {
                    self.project_dot_colour(active, has_activity)
                };
                let can_archive = !id.is_void() && !is_rebuilding;
                let renaming = id.project().is_some_and(|p| self.drawer_cache.project_rename.is_editing_project(p));
                let show_divider_after = id.is_void();
                let expanded = self.is_project_expanded(id);
                let attention = self.collapsed_project_attention(id);
                ProjectSidebarItem {
                    index: stage_index,
                    id,
                    title,
                    active,
                    disabled: is_rebuilding,
                    renaming,
                    show_divider_after,
                    can_archive,
                    dot_colour,
                    meta,
                    has_meta,
                    expanded,
                    is_general: id.is_void(),
                    show_attention_dot: attention.is_some(),
                    attention_dot_colour: attention.map_or(Colour::CLEAR, |lvl| lvl.colour(self.theme)),
                }
            })
            .collect()
    }

    #[must_use]
    pub fn archived_project_items(&self) -> Vec<ArchivedProjectItem> {
        let query = self.drawer_cache.colony.archive_search.as_str().trim().to_ascii_lowercase();
        let confirm = self.drawer_cache.colony.confirm_delete_archived_project;
        self.all_project_entries()
            .into_iter()
            .enumerate()
            .filter(|(_, (id, _, _))| self.is_stage_archived(*id) && !self.is_stage_deleted(*id))
            .filter(|(_, (_, title, _))| {
                query.is_empty() || title.as_str().to_ascii_lowercase().contains(query.as_str())
            })
            .map(|(index, (id, title, _))| ArchivedProjectItem {
                index: index as u64,
                id,
                title,
                confirming_delete: id.project().is_some_and(|p| confirm == Some(p)),
            })
            .collect()
    }

    #[must_use]
    pub fn archived_project_count(&self) -> usize {
        self.all_project_entries()
            .into_iter()
            .filter(|(id, _, _)| self.is_stage_archived(*id) && !self.is_stage_deleted(*id))
            .count()
    }

    #[must_use]
    pub fn has_archived_projects(&self) -> bool {
        self.archived_project_count() > 0
    }

    #[must_use]
    pub fn show_archived_projects(&self) -> bool {
        self.archived_section_open && self.has_archived_projects()
    }

    #[must_use]
    pub fn archived_toggle_label(&self) -> Str {
        text!("Archive ({})", self.total_archived_count())
    }

    #[must_use]
    pub fn archived_toggle_icon(&self) -> SvgSource {
        self.fold_chevron(self.show_archived_projects())
    }

    #[must_use]
    pub fn archived_toggle_icon_colour(&self) -> Colour {
        let base = styles::chrome(self.theme).ink_muted;
        if self.has_archived_projects() {
            base
        } else {
            Colour { alpha: 0.42, ..base }
        }
    }

    #[must_use]
    pub fn project_dot_colour(&self, active: bool, has_activity: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if active {
            palette.dot_active
        } else if has_activity {
            palette.dot_working
        } else {
            palette.sidebar_rim
        }
    }

    #[must_use]
    pub fn stage_activity_badge(&self, stage_id: StageId) -> Str {
        let workers = self
            .stage_hub
            .workers
            .iter()
            .filter(|job| {
                job.stage == stage_id
                    && matches!(job.phase, WorkerPhase::Editing | WorkerPhase::Compiling | WorkerPhase::Verifying)
            })
            .count();
        let patches = self.stage_hub.patches.iter().filter(|patch| patch.stage == stage_id).count();
        format_activity_counts(workers, patches)
    }

    pub fn attach_media_to_recorded_frame(&mut self, session_id: u64, frame_index: u32, media: MediaRef) {
        if self.recording.id == session_id {
            if let Some(frame) = self.recording.frames.iter_mut().find(|item| item.frame_index == frame_index) {
                frame.media = Some(media);
                return;
            }
        }
        if let Some(sequence) = self.recordings.iter_mut().find(|seq| seq.id == session_id) {
            if let Some(frame) = sequence.frames.iter_mut().find(|item| item.frame_index == frame_index) {
                frame.media = Some(media);
            }
        }
    }

    pub fn record_step_frame(&mut self, trigger: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.recording.active {
            return Ok(());
        }
        let frame_index = u32::try_from(self.recording.frames.len() + 1).unwrap_or(u32::MAX);
        let stage = self.active_stage_id();
        let tick = self.active_stage_tick();
        let summary = Str::copy_str(self.active_stage_summary());
        let stroke_count = u32::try_from(self.strokes.len()).unwrap_or(u32::MAX);
        let pin_labels = self.pins.iter().map(|held| held.pin.label.clone()).collect();
        let session_id = self.recording.id;

        self.recording.frames.push(RecordedFrame {
            frame_index,
            tick,
            stage,
            trigger,
            summary,
            stroke_count,
            pin_labels,
            media: None,
        });
        self.capture_recording_frame(session_id, frame_index, turn)
    }

    #[must_use]
    pub fn collect_recording_media(&self) -> Vec<MediaRef> {
        self.recordings.iter().flat_map(|seq| seq.frames.iter()).filter_map(|frame| frame.media).collect()
    }

    pub fn select_stage(&mut self, target: StageId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        if let Some(project) = target.project() {
            if self.is_stage_archived(target) {
                self.set_project_roster(project, ProjectRosterState::Active, turn)?;
            }
            if self.is_stage_upgrade_failed(project) {
                let _ = self.drawer_cache.stage_upgrades.select_failed(project);
            }
        }
        self.ensure_project_expanded(target);
        let prev_stage = self.stage_hub.active_stage;
        let target_changed = prev_stage != target;
        self.stage_hub.active_stage = target;
        for state in &mut self.stage_hub.stages {
            state.active = state.id == target;
        }
        if target_changed {
            self.drawer_cache.project_rename = ProjectRenameState::Idle;
            self.pen_preview.clear();
            self.tool = super::ToolMode::None;
            self.xray_leave();
            self.sync_files_for_stage_switch(prev_stage, target, turn)?;
            let next_lens = self.default_lens_for_active_stage();
            self.set_active_lens(next_lens, turn)?;
            self.sync_active_agent_for_stage(prev_stage, target, turn)?;
        }
        self.send_stage_command(&StageBusCommand::SelectStage(target), turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Switches into full-screen Play Mode (`SetStageRect(None)`, unpaused, prompt unfocused).
    pub fn enter_play_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        if self.is_on_playable_stage() {
            if let Some(project) = self.active_stage_id().project() {
                if !self.drawer_cache.known_playable_stages.contains(&project) {
                    self.drawer_cache.known_playable_stages.push(project);
                }
                if !self.drawer_cache.open_app_tabs.contains(&project) {
                    self.drawer_cache.open_app_tabs.push(project);
                }
            }
            if self.active_lens != StageLens::App {
                self.set_active_lens(StageLens::App, turn)?;
            }
        }
        self.minimize();
        let _ = self.ui.clear_focus();
        self.sync_stage_rect(turn)?;
        if self.is_on_playable_stage() {
            self.set_stage_paused(false, turn)?;
        }
        Ok(())
    }

    /// Switches into Direct Mode (full-height docked Studio Dock beside stage, paused by default, prompt focused).
    pub fn enter_direct_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.restore();
        self.sync_stage_rect(turn)?;
        if self.is_on_playable_stage() {
            self.set_stage_paused(true, turn)?;
        }
        Ok(())
    }

    pub fn enqueue_animated_step(&mut self, count: u32, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.active_stage_supports_playback() {
            return Ok(());
        }
        if matches!(self.active_lens, StageLens::StageTab(_)) {
            return self.step_stage_frames(count, turn);
        }
        let StageId::Project(project) = self.active_stage_id() else {
            return Ok(());
        };
        let active = StageId::Project(project);
        self.set_stage_paused(true, turn)?;
        if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
            state.tick = state.tick.saturating_add(1);
        }
        self.send_stage_command(&StageBusCommand::StepFrames(1), turn)?;
        let remaining = count.saturating_sub(1);
        if remaining > 0 {
            self.step_pending.enqueue(project, remaining);
            turn.subscribe::<Tick>();
        } else if self.recording.active {
            self.record_step_frame(text!("step +{count}"), turn)?;
        }
        Ok(())
    }

    pub fn step_stage_frames(&mut self, count: u32, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.active_stage_supports_playback() {
            return Ok(());
        }
        if let StageLens::StageTab(tab_id) = self.active_lens {
            self.set_stage_paused(true, turn)?;
            self.send_stage_command(
                &StageBusCommand::Viewer(StageViewerAction::PlaybackStageTab {
                    pane: PaneId::PRIMARY,
                    tab_id,
                    playback: StagePlayback::StepFrames(count),
                }),
                turn,
            )?;
            if self.recording.active {
                self.record_step_frame(text!("step +{count}"), turn)?;
            }
            return Ok(());
        }
        let StageId::Project(project) = self.active_stage_id() else {
            return Ok(());
        };
        let active = StageId::Project(project);
        self.set_stage_paused(true, turn)?;
        if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
            state.tick = state.tick.saturating_add(u64::from(count));
        }
        self.send_stage_command(&StageBusCommand::StepFrames(count), turn)?;
        if self.recording.active {
            self.record_step_frame(text!("step +{count}"), turn)?;
        }
        Ok(())
    }
}

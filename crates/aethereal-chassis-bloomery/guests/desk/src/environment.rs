//! Isolated environment runtime binding for [`Desk`] when mounted inside an ADR-0077 offscreen environment (`DeskWindow::Offscreen`):
//! clones live [`StageBus`] state read-only (or loads named stress fixtures via `PinName`), handles every
//! [`StageBusCommand`] and composer prompt 100% locally in memory without mutating live `StageBus`, `Journal`,
//! `AcpSessions`, or `Screens`, and expands X-ray `/optimize` commands into structured offscreen UX optimization
//! briefs.

use crate::{Desk, DeskWindow, DrawerTab, QueuedMessage, StageLens};
use aethereal_actor::{Answered, Beginning, Fault, Turn, path};
use aethereal_bloomery_stage::{
    AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict, BuiltinViewer,
    CostEntrySummary, CostProofTier, CostSummary, FileExtension, HeadRef, MergeStatus, OpenStageTab, PatchDiffStats,
    ProjectId, QueuedPatch, ReadStageSnapshot, ResolvedFileViewer, StageAction, StageAgentApplyOutcome, StageBus,
    StageBusCommand, StageControl, StageHubSnapshot, StageId, StagePlayback, StageState, StageTabId, StageViewerAction,
    SteeringCadence, TrajectoryPhase, ViewerCandidate, ViewerDefaultEntry, ViewerKind, ViewerMatcher, WorkerJob,
    WorkerPhase, apply_stage_agent_action, apply_stage_git_action,
};
use aethereal_bloomery_views::PinTarget;
use aethereal_data::{Plain, Str, text};
use aethereal_ui::PinName;
use core::fmt::Write as _;

/// Context kept for a sandboxed [`Desk`]'s one-shot read-only [`ReadStageSnapshot`] ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.stage_snapshot")]
pub struct DeskStageSnapshot;

impl Desk {
    /// Whether this [`Desk`] instance is running in an isolated offscreen environment (`PinMode::Offscreen` or `Frame::Texture`).
    #[must_use]
    pub const fn is_sandbox(&self) -> bool {
        matches!(self.window, DeskWindow::Offscreen)
    }

    /// Initializes sandbox-only state without subscribing to live `Journal`, `Tools`, `StageBus`, `Reactors`, or
    /// `AcpSessions`.
    ///
    /// Named `PinName` fixtures (`fixture-review`, `fixture-stress`, `fixture-queue`, `fixture-chat`) load rich
    /// in-memory stress states immediately; any other name asks `StageBus` for one read-only [`ReadStageSnapshot`].
    pub fn connect_sandbox(&mut self, pin_name: &PinName, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        let now_seconds = turn.wall_time().secs();
        match pin_name.key().as_str() {
            "fixture-review" | "fixture-stress" => {
                self.seed_review_fixture(now_seconds);
            }
            "fixture-queue" => {
                self.seed_queue_fixture(now_seconds);
            }
            "fixture-chat" => {
                self.seed_chat_fixture(now_seconds);
            }
            "fixture-scale" => {
                self.seed_scale_fixture(now_seconds);
            }
            _ => {
                turn.to(path::<StageBus>(())).ask(&ReadStageSnapshot, &DeskStageSnapshot)?;
            }
        }

        Ok(())
    }

    /// Applies the one-shot read-only [`StageHubSnapshot`] cloned from live [`StageBus`] into this sandboxed desk.
    pub fn on_sandbox_stage_snapshot(&mut self, answered: Answered<StageHubSnapshot>) {
        if let Answered::Yes(snapshot) = answered {
            self.stage_hub = snapshot;
        }
    }

    /// Executes a [`StageBusCommand`] purely in-memory against this sandboxed desk's local `stage_hub`, never sending
    /// any mutation to live [`StageBus`], `Screens`, or `QueueBridge`.
    fn sandbox_create_blank_stage(&mut self, title: &Str, min_project: ProjectId) {
        let project = self.next_fresh_project_id().max(min_project);
        let id = StageId::Project(project);
        let label = if title.is_empty() {
            project.codename()
        } else {
            title.clone()
        };
        for stage in &mut self.stage_hub.stages {
            stage.active = false;
        }
        self.stage_hub.stages.push(StageState {
            id,
            title: label,
            summary: Str::from_static("Blank sandbox stage"),
            actions: Vec::new(),
            paused: false,
            active: true,
            tick: 0,
            is_blank: true,
            supports_playback: false,
        });
        self.stage_hub.active_stage = id;
        self.active_lens = StageLens::Empty;
    }

    fn sandbox_select_stage(&mut self, selected: StageId) {
        let prev = self.stage_hub.active_stage;
        self.stage_hub.active_stage = selected;
        for stage in &mut self.stage_hub.stages {
            stage.active = stage.id == selected;
        }
        self.sync_sandbox_app_tabs(prev != selected);
    }

    fn sync_sandbox_app_tabs(&mut self, stage_changed: bool) {
        let newly_opened_active = self.open_newly_playable_app_tabs();
        if stage_changed || (newly_opened_active && self.active_lens == StageLens::Empty) {
            self.active_lens = self.default_lens_for_active_stage();
        }
    }

    fn sandbox_register_restored_stage(&mut self, id: ProjectId, title: &Str) {
        let stage_id = StageId::Project(id);
        if self.stage_hub.stages.iter().any(|stage| stage.id == stage_id) {
            return;
        }
        let label = if title.is_empty() {
            id.codename()
        } else {
            title.clone()
        };
        self.stage_hub.stages.push(StageState {
            id: stage_id,
            title: label,
            summary: Str::from_static("Restored stage"),
            actions: Vec::new(),
            paused: false,
            active: self.stage_hub.active_stage == stage_id,
            tick: 0,
            is_blank: false,
            supports_playback: false,
        });
    }

    pub fn apply_sandbox_stage_command(&mut self, command: &StageBusCommand) {
        match command {
            StageBusCommand::SelectStage(selected) => self.sandbox_select_stage(*selected),
            StageBusCommand::CreateBlankStage { title } => {
                self.sandbox_create_blank_stage(title, ProjectId::new(1));
            }
            StageBusCommand::CreateBlankStageAt { title, min_project } => {
                self.sandbox_create_blank_stage(title, *min_project);
            }
            StageBusCommand::RegisterRestoredStage { id, title } => {
                self.sandbox_register_restored_stage(*id, title);
            }
            StageBusCommand::RenameStage { id, title } => {
                if let Some(stage) = self.stage_hub.stages.iter_mut().find(|item| item.id == StageId::Project(*id)) {
                    stage.title = title.clone();
                }
            }
            StageBusCommand::SetPaused(paused) => {
                let active = self.stage_hub.active_stage;
                if let Some(stage) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
                    stage.paused = *paused;
                }
                if let Some(active_tab) = self.stage_hub.viewer.active_stage_tab {
                    if let Some(tab) = self.stage_hub.viewer.open_stages.iter_mut().find(|t| t.tab_id == active_tab) {
                        tab.paused = *paused;
                    }
                }
            }
            StageBusCommand::StepFrames(count) => {
                let active = self.stage_hub.active_stage;
                if let Some(stage) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
                    stage.tick = stage.tick.saturating_add(u64::from(*count));
                }
            }
            StageBusCommand::TriggerAction { stage, action } => {
                if let Some(item) = self.stage_hub.stages.iter_mut().find(|item| item.id == StageId::Project(*stage)) {
                    for candidate in &mut item.actions {
                        if candidate.id == *action {
                            candidate.active = !candidate.active;
                        }
                    }
                }
            }
            StageBusCommand::CancelWorker(id) => {
                self.stage_hub.workers.retain(|job| job.id != *id);
            }
            StageBusCommand::TogglePreviewPatch(id) => {
                for patch in &mut self.stage_hub.patches {
                    patch.previewing = patch.id == *id && !patch.previewing;
                }
            }
            StageBusCommand::DiscardPatch(id) | StageBusCommand::CompletePatch(id) => {
                self.stage_hub.patches.retain(|patch| patch.id != *id);
            }
            StageBusCommand::SetSteeringCadence(cadence) => {
                self.stage_hub.steering_cadence = *cadence;
            }
            StageBusCommand::RecordAttentionVerdict { patch_id, frame_id, verdict, .. } => {
                if let Some(patch) = self.stage_hub.patches.iter_mut().find(|patch| patch.id == *patch_id) {
                    if let Some(item) = patch.attention.items.iter_mut().find(|item| item.frame_id == *frame_id) {
                        item.verdict = *verdict;
                    }
                }
            }
            StageBusCommand::Agent(agent_action) => self.apply_sandbox_agent_action(agent_action),
            StageBusCommand::Colony(colony_action) => {
                if let aethereal_bloomery_stage::StageColonyAction::PromoteCodeBranch {
                    agent_id,
                    summary,
                    diff_text,
                    diff_blob,
                    build_ids,
                } = colony_action
                {
                    if !diff_text.as_str().trim().is_empty() {
                        let source_branch = aethereal_bloomery_stage::HeadRef::DeskAgent(*agent_id);
                        let duplicate = self
                            .stage_hub
                            .colony
                            .patches
                            .iter()
                            .any(|existing| existing.patch.source_branch == source_branch);
                        if !duplicate {
                            let next_id = self
                                .stage_hub
                                .colony
                                .patches
                                .iter()
                                .map(|lp| lp.patch.patch_id.raw())
                                .chain(self.stage_hub.patches.iter().map(|p| p.id))
                                .max()
                                .unwrap_or(0)
                                .saturating_add(1);
                            let load_patch = aethereal_bloomery_stage::LoadPatch {
                                patch: aethereal_bloomery_stage::Patch {
                                    patch_id: aethereal_bloomery_stage::PatchId::new(next_id),
                                    author: *agent_id,
                                    source_branch,
                                    target_branch: aethereal_bloomery_stage::HeadRef::EngineMain,
                                    summary: summary.clone(),
                                    diff_blob: *diff_blob,
                                    build_ids: build_ids.clone(),
                                    review_card: aethereal_bloomery_stage::PatchReviewCard::Absent,
                                    sabi_evidence: Vec::new(),
                                    preview_wasm: aethereal_bloomery_stage::PatchPreviewWasm::Absent,
                                },
                                diff_text: diff_text.clone(),
                                cost: None,
                                attention: None,
                                review_cards: Vec::new(),
                            };
                            self.stage_hub.colony.patches.push(load_patch);
                            let next_entry = self
                                .stage_hub
                                .colony
                                .inbox
                                .entries
                                .iter()
                                .map(|item| item.id.raw())
                                .max()
                                .unwrap_or(0)
                                .saturating_add(1);
                            self.stage_hub.colony.inbox.entries.push(aethereal_bloomery_stage::InboxEntry {
                                id: aethereal_bloomery_stage::InboxEntryId::new(next_entry),
                                kind: aethereal_bloomery_stage::InboxEntryKind::Patch,
                                sender: self
                                    .stage_hub
                                    .colony
                                    .agents
                                    .iter()
                                    .find(|entry| entry.agent_id == *agent_id)
                                    .map_or_else(
                                        || {
                                            aethereal_bloomery_stage::colony_agent_path(
                                                &aethereal_data::ActorPath::new("bloomery.agent_bridge.actor"),
                                                aethereal_data::KindName::new(
                                                    aethereal_bloomery_stage::DEFAULT_AGENT_KIND_NAME,
                                                ),
                                                u64::from(agent_id.raw()),
                                            )
                                        },
                                        |entry| entry.path.clone(),
                                    ),
                                title: summary.clone(),
                                body: Str::from_static("Local code override ready for review."),
                                attachments: Vec::new(),
                                created_at_millis: self.wall_now_secs.saturating_mul(1000),
                                read: false,
                                resolved: false,
                            });
                            self.sync_colony_inbox_entries();
                        }
                    }
                }
            }
            StageBusCommand::ColonyDirective(_) => {}
            StageBusCommand::Git(git_action) => {
                let _ = apply_stage_git_action(&mut self.stage_hub.git_remotes, git_action);
            }
            StageBusCommand::SetProjectRoster(changed) => {
                self.stage_hub.project_roster.retain(|entry| entry.project != changed.project);
                self.stage_hub.project_roster.push(*changed);
            }
            StageBusCommand::UpsertStageState(state) => {
                if let Some(existing) = self.stage_hub.stages.iter_mut().find(|item| item.id == state.id) {
                    *existing = state.clone();
                } else {
                    self.stage_hub.stages.push(state.clone());
                }
                self.sync_sandbox_app_tabs(false);
            }
            StageBusCommand::ReviewAudioPreview(_)
            | StageBusCommand::SetStageRect(_)
            | StageBusCommand::SetThemeDark(_)
            | StageBusCommand::SetBackdropVisible(_)
            | StageBusCommand::DismissStageUpgrade(_)
            | StageBusCommand::RefreshStorageStats
            | StageBusCommand::Daemon(_)
            | StageBusCommand::Audio(_) => {}
            StageBusCommand::Viewer(action) => self.apply_sandbox_viewer_action(action),
        }
    }

    fn apply_sandbox_viewer_action(&mut self, action: &StageViewerAction) {
        match action {
            StageViewerAction::OpenFile { pane, stage, head, path } => {
                let mut detected_matchers = Vec::new();
                if let Some(ext) = FileExtension::from_path(path) {
                    detected_matchers.push(ViewerMatcher::Extension(ext));
                }
                let mut candidates = Vec::new();
                for spec in &self.stage_hub.viewer.registered {
                    if spec.matchers.iter().any(|matcher| detected_matchers.contains(matcher)) {
                        candidates.push(ViewerCandidate {
                            kind: ViewerKind::Actor(spec.actor_kind.clone()),
                            label: spec.label.clone(),
                            supports_probe_pin: spec.supports_probe_pin,
                        });
                    }
                }
                candidates.push(ViewerCandidate {
                    kind: ViewerKind::Builtin(BuiltinViewer::Text),
                    label: Str::from_static(BuiltinViewer::Text.label()),
                    supports_probe_pin: false,
                });
                candidates.push(ViewerCandidate {
                    kind: ViewerKind::Builtin(BuiltinViewer::Hex),
                    label: Str::from_static(BuiltinViewer::Hex.label()),
                    supports_probe_pin: false,
                });
                let selected =
                    candidates.first().map_or(ViewerKind::Builtin(BuiltinViewer::Text), |first| first.kind.clone());
                self.stage_hub.viewer.active_target = Some(ResolvedFileViewer {
                    pane: *pane,
                    stage: *stage,
                    head: head.clone(),
                    path: path.clone(),
                    selected,
                    detected_matchers,
                    candidates,
                    fault_notice: None,
                });
            }
            StageViewerAction::SelectViewer { pane, stage, path, viewer } => {
                if let Some(active) = self.stage_hub.viewer.active_target.as_mut() {
                    if active.pane == *pane && active.stage == *stage && active.path == *path {
                        active.selected = viewer.clone();
                        active.fault_notice = None;
                    }
                }
            }
            StageViewerAction::SetDefault { scope, matcher, viewer } => {
                self.stage_hub.viewer.defaults.retain(|entry| !(entry.scope == *scope && entry.matcher == *matcher));
                self.stage_hub.viewer.defaults.push(ViewerDefaultEntry {
                    scope: *scope,
                    matcher: matcher.clone(),
                    viewer: viewer.clone(),
                });
            }
            StageViewerAction::ClearDefault { scope, matcher } => {
                self.stage_hub.viewer.defaults.retain(|entry| !(entry.scope == *scope && entry.matcher == *matcher));
            }
            StageViewerAction::CloseFile { pane, stage, path } => {
                if self
                    .stage_hub
                    .viewer
                    .active_target
                    .as_ref()
                    .is_some_and(|active| active.pane == *pane && active.stage == *stage && active.path == *path)
                {
                    self.stage_hub.viewer.active_target = None;
                }
            }
            StageViewerAction::DeactivatePane { pane } => {
                if self.stage_hub.viewer.active_target.as_ref().is_some_and(|active| active.pane == *pane) {
                    self.stage_hub.viewer.active_target = None;
                }
                for tab in &mut self.stage_hub.viewer.open_stages {
                    if tab.pane == *pane {
                        tab.active = false;
                    }
                }
                self.stage_hub.viewer.active_stage_tab = None;
            }
            StageViewerAction::OpenStage { pane, project, actor_kind } => {
                let Some(manifest) = self
                    .stage_hub
                    .viewer
                    .stages
                    .iter()
                    .find(|stage| stage.actor_kind == *actor_kind && stage.is_standalone())
                    .cloned()
                else {
                    return;
                };
                for tab in &mut self.stage_hub.viewer.open_stages {
                    if tab.pane == *pane {
                        tab.active = false;
                    }
                }
                let next_id = self
                    .stage_hub
                    .viewer
                    .open_stages
                    .iter()
                    .map(|tab| tab.tab_id.0)
                    .max()
                    .map_or(StageTabId::FIRST, |max_id| StageTabId(max_id.saturating_add(1)));
                self.stage_hub.viewer.open_stages.push(OpenStageTab {
                    tab_id: next_id,
                    pane: *pane,
                    project: *project,
                    tab_kind: aethereal_bloomery_stage::StageTabKind::Standalone,
                    actor_kind: actor_kind.clone(),
                    pin_name: next_id.pin_name(),
                    title: manifest.label,
                    summary: Str::from_static("Running"),
                    actions: Vec::new(),
                    paused: false,
                    tick: 0,
                    active: true,
                    supports_playback: manifest.supports_playback,
                    fault_notice: None,
                });
                self.stage_hub.viewer.active_stage_tab = Some(next_id);
                self.stage_hub.viewer.active_slot = None;
            }
            StageViewerAction::SelectStageTab { pane, tab_id } => {
                if self.stage_hub.viewer.open_stages.iter().any(|tab| tab.tab_id == *tab_id) {
                    for tab in &mut self.stage_hub.viewer.open_stages {
                        if tab.pane == *pane {
                            tab.active = tab.tab_id == *tab_id;
                        }
                    }
                    self.stage_hub.viewer.active_stage_tab = Some(*tab_id);
                    self.stage_hub.viewer.active_slot = None;
                }
            }
            StageViewerAction::CloseStageTab { pane, tab_id } => {
                self.stage_hub.viewer.open_stages.retain(|tab| !(tab.pane == *pane && tab.tab_id == *tab_id));
                if self.stage_hub.viewer.active_stage_tab == Some(*tab_id) {
                    self.stage_hub.viewer.active_stage_tab = None;
                }
            }
            StageViewerAction::ControlStageTab { pane: _, tab_id, control } => {
                if let Some(tab) = self.stage_hub.viewer.open_stages.iter_mut().find(|tab| tab.tab_id == *tab_id) {
                    match control {
                        StageControl::SetActive(active) => tab.active = *active,
                        StageControl::TriggerAction(_) | StageControl::SetThemeDark(_) => {}
                    }
                }
            }
            StageViewerAction::PlaybackStageTab { pane: _, tab_id, playback } => {
                if let Some(tab) = self.stage_hub.viewer.open_stages.iter_mut().find(|tab| tab.tab_id == *tab_id) {
                    if tab.supports_playback {
                        match playback {
                            StagePlayback::SetPaused(paused) => tab.paused = *paused,
                            StagePlayback::StepFrames(count) => {
                                tab.paused = true;
                                tab.tick = tab.tick.saturating_add(u64::from(*count));
                            }
                        }
                    }
                }
            }
            StageViewerAction::MoveStageTab { tab_id, project } => {
                let mut prev_project = None;
                if let Some(tab) = self.stage_hub.viewer.open_stages.iter_mut().find(|tab| tab.tab_id == *tab_id) {
                    prev_project = Some(tab.project);
                    tab.project = *project;
                }
                if prev_project.is_some_and(|prev| prev != *project)
                    && self.stage_hub.viewer.active_stage_tab == Some(*tab_id)
                    && *project != self.active_stage_id()
                {
                    let active_project = self.active_stage_id();
                    self.stage_hub.viewer.active_stage_tab = self
                        .stage_hub
                        .viewer
                        .open_stages
                        .iter()
                        .rev()
                        .find(|tab| tab.tab_id != *tab_id && tab.project == active_project)
                        .map(|tab| tab.tab_id);
                }
            }
            StageViewerAction::CloseProjectStageTabs { pane, project } => {
                self.stage_hub.viewer.open_stages.retain(|tab| !(tab.pane == *pane && tab.project == *project));
                if let Some(active_id) = self.stage_hub.viewer.active_stage_tab {
                    if !self.stage_hub.viewer.open_stages.iter().any(|tab| tab.tab_id == active_id) {
                        self.stage_hub.viewer.active_stage_tab = None;
                    }
                }
            }
            StageViewerAction::OpenPatchStage { .. } | StageViewerAction::OpenInboxStage { .. } => {}
            StageViewerAction::RegisterSpecs { specs } => {
                for spec in specs {
                    self.stage_hub.viewer.registered.retain(|existing| existing.actor_kind != spec.actor_kind);
                    self.stage_hub.viewer.registered.push(spec.clone());
                }
            }
        }
    }

    fn apply_sandbox_agent_action(&mut self, agent_action: &aethereal_bloomery_stage::StageAgentAction) {
        if let StageAgentApplyOutcome::Created(new_id) = apply_stage_agent_action(
            &mut self.stage_hub.agents,
            &mut self.stage_hub.runtime_settings,
            &self.stage_hub.available_profiles,
            agent_action,
        ) {
            self.active_agent = crate::ActiveAgent::Agent(new_id);
            self.thread = aethereal_bloomery_desk_ui::Thread::default();
            self.drawer_cache.active_thread_sync = crate::agents::ThreadSyncState::default();
        }
    }

    /// Handles a submitted composer prompt locally in sandbox mode without touching live `Journal` or `AcpSessions`.
    #[allow(clippy::unnecessary_wraps, reason = "matches enqueue_request signature")]
    pub fn submit_sandbox_prompt(
        &mut self,
        prompt: &str,
        (stroke_count, pin_count): (usize, usize),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let now_seconds = turn.wall_time().secs();
        self.wall_now_secs = now_seconds;
        let reply = if pin_count > 0 || stroke_count > 0 {
            text!(
                "Sandbox echo (isolated, zero live mutations): received prompt with {pin_count} X-ray pin(s) and \
                 {stroke_count} stroke(s)."
            )
        } else {
            text!("Sandbox echo (isolated, zero live mutations): received `{prompt}`.")
        };
        self.end_turn(reply, now_seconds);
        self.sync_chat_clock_timer(turn)?;

        Ok(())
    }

    /// Expands `/optimize` (or `/optimize <instructions>`) with any attached X-ray UI pins into a structured offscreen
    /// sandbox optimization prompt.
    #[must_use]
    pub fn expand_optimize_command(&self, trimmed: &str) -> Option<String> {
        let rest = if trimmed == "/optimize" {
            ""
        } else {
            trimmed.strip_prefix("/optimize ")?.trim()
        };

        let mut out = String::from(
            "[Offscreen UI Optimization Request]\n\
             Audit and improve the targeted UI inside an isolated offscreen environment without mutating live state:\n\
             1. Run `test_screen` against `target: Live` (for `bloomery.desk`, pass `fixture-review`, `fixture-queue`, `fixture-chat`, or `fixture-scale` as `name` for rich and high-cardinality states) with `Inspect` (using `focus_path` when scoped) and `Capture` steps at both desktop (`1440x900`) and narrow (`1024x720`) viewports.\n\
             2. Push the UI to its scaling limits: verify how container shape and scroll bounds behave as items are appended (0 -> 10 -> 100 -> 1,000+ rows), confirm fixed headers/footers/composers never drift off-screen, and ensure virtualized `Scroll` keeps laid-out node counts O(viewport) rather than O(N).\n\
             3. Fix layout/UX findings (`ViewportOverflow`, `ClippedContent`, `OverlappingInteractive`, `ZeroSizeInteractive`, `SmallHitTarget`, `LowContrastText`) and visual polish on a branch.\n\
             4. Compile and audit via `submit_patch` (`mode: Preview`, or `mode: CheckOnly` + `test_screen` on `target: Build`), then queue the verified patch for Review via `submit_patch` (`mode: Submit`).",
        );

        if !rest.is_empty() {
            let _ = write!(out, "\n\nUser goal: {rest}");
        }

        if !self.pins.is_empty() {
            out.push_str("\n\nX-Ray UI Targets:");
            for held in &self.pins {
                match &held.pin.target {
                    PinTarget::Element(element) => {
                        let _ = write!(
                            out,
                            "\n- {} (key=`{}`, actor=`{}`, role=`{}`, bounds={:.0}x{:.0} at {:.0},{:.0})",
                            held.pin.label.as_str(),
                            element.key.as_str(),
                            element.screen.actor.as_str(),
                            element.role.as_str(),
                            element.bounds.width(),
                            element.bounds.height(),
                            element.bounds.min.x,
                            element.bounds.min.y,
                        );
                    }
                    PinTarget::Spot => {
                        if let Some(viewer) = &held.viewer {
                            let _ = write!(
                                out,
                                "\n- {} (viewer `{}` on `{}` at {:.0},{:.0}: {})",
                                held.pin.label.as_str(),
                                viewer.viewer_kind.as_str(),
                                viewer.path.as_str(),
                                held.pin.at.x,
                                held.pin.at.y,
                                viewer.summary.as_str(),
                            );
                        } else {
                            let _ = write!(
                                out,
                                "\n- {} (spot at {:.0},{:.0})",
                                held.pin.label.as_str(),
                                held.pin.at.x,
                                held.pin.at.y
                            );
                        }
                    }
                    PinTarget::Backdrop => {
                        let _ = write!(
                            out,
                            "\n- {} (backdrop at {:.0},{:.0})",
                            held.pin.label.as_str(),
                            held.pin.at.x,
                            held.pin.at.y
                        );
                    }
                }
            }
        }

        Some(out)
    }

    fn seed_review_fixture(&mut self, now_seconds: u64) {
        self.wall_now_secs = now_seconds;
        self.stage_hub = stress_stage_hub_snapshot();
        self.queue_open = true;
        self.drawer_tab = DrawerTab::Queue;
        self.queue_filter = crate::items::QueueFilter::All;
        self.seed_sample_thread(now_seconds);
    }

    fn seed_queue_fixture(&mut self, now_seconds: u64) {
        self.wall_now_secs = now_seconds;
        self.stage_hub = stress_stage_hub_snapshot();
        self.queue_open = true;
        self.drawer_tab = DrawerTab::Queue;
        self.queue_filter = crate::items::QueueFilter::All;
        self.seed_sample_thread(now_seconds);
    }

    pub fn seed_chat_fixture(&mut self, now_seconds: u64) {
        self.wall_now_secs = now_seconds;
        self.stage_hub = stress_stage_hub_snapshot();
        self.queue_open = false;
        self.seed_sample_thread(now_seconds);
        self.queued_messages.push(QueuedMessage {
            id: 1,
            text: Str::from_static("Tighten header badge padding and verify at 800x600."),
            attachments: Str::empty(),
            strokes: Vec::new(),
            pins: Vec::new(),
            media: Vec::new(),
            pin_sources: Vec::new(),
            pin_viewers: Vec::new(),
        });
        self.next_queued_message_id = 2;
    }

    /// High-cardinality scaling stress fixture (`fixture-scale`): 24 projects, 12 archived projects, 24 active
    /// workers, 24 queued patches, and 400 appended chat messages for `/optimize` limit testing.
    fn seed_scale_fixture(&mut self, now_seconds: u64) {
        self.wall_now_secs = now_seconds;
        let mut hub = stress_stage_hub_snapshot();
        for idx in 1..=22_u32 {
            hub.stages.push(StageState {
                id: StageId::Project(ProjectId::new(100 + idx)),
                title: text!("Scaling Stress Stage #{idx:02} With Long Name"),
                summary: text!("{} entities · 60 fps", idx * 32),
                actions: Vec::new(),
                paused: false,
                active: false,
                tick: u64::from(idx) * 120,
                is_blank: false,
                supports_playback: true,
            });
            if idx > 10 {
                self.archived_stages.push(ProjectId::new(100 + idx));
            }
        }
        for idx in 10..34_u64 {
            hub.workers.push(WorkerJob {
                id: idx,
                stage: StageId::Project(ProjectId::new(1)),
                intent: text!("Scaling audit pass #{idx} checking appended list growth and scroll residency"),
                phase: match idx % 3 {
                    0 => WorkerPhase::Editing,
                    1 => WorkerPhase::Compiling,
                    _ => WorkerPhase::Verifying,
                },
                detail: text!("Verified batch {idx}"),
                recent_steps: vec![text!("Checked batch {idx}")],
                stream_preview: Str::empty(),
                elapsed_seconds: u32::try_from(idx).unwrap_or(0),
            });
        }
        for idx in 200..224_u64 {
            hub.patches.push(QueuedPatch {
                id: idx,
                stage: StageId::Project(ProjectId::new(1)),
                branch: HeadRef::Branch(text!("scale-{idx}")),
                title: text!("Scale patch #{idx}: verify virtualized growth at 1024x720"),
                summary: Str::from_static("Generated high-cardinality queue stress patch."),
                files_touched: Str::from_static("guests/desk/src/view.rs"),
                diff_stats: PatchDiffStats::default(),
                diff_lines: vec![Str::from_static("+ // scaling stress diff line")],
                merge_status: MergeStatus::Clean,
                merge_error: Str::empty(),
                previewing: false,
                cost: CostSummary::default(),
                attention: AttentionSummary::default(),
                review_cards: Vec::new(),
            });
        }
        self.stage_hub = hub;
        self.projects_sidebar_open = true;
        self.queue_open = true;
        self.drawer_tab = DrawerTab::Queue;
        for turn in 0..200_u64 {
            let _ = self.thread.asked(
                text!("Scaling prompt #{turn}: verify container height and viewport residency."),
                Str::empty(),
                now_seconds.saturating_sub((200 - turn) * 10),
            );
            self.end_turn(
                text!("Scaling reply #{turn}: fixed chrome remains anchored while scroll stays O(viewport)."),
                now_seconds.saturating_sub((200 - turn) * 10 - 3),
            );
        }
    }

    fn seed_sample_thread(&mut self, now_seconds: u64) {
        let _ = self.thread.asked(
            Str::from_static("Audit the Review drawer layout and Sabi Attention badges for overflow."),
            Str::from_static("1 pin"),
            now_seconds.saturating_sub(15),
        );
        self.end_turn(
            Str::from_static(
                "Opened `bloomery.desk` offscreen at `1280x720` and `800x600`.\n\n\
                 - Verified header controls stay aligned with zero clipped hit targets.\n\
                 - Verified Cost ledger and Attention audit pills wrap cleanly.",
            ),
            now_seconds.saturating_sub(8),
        );
    }
}

/// Builds a dense realistic [`StageHubSnapshot`] fixture with stages, running workers, and a queued patch carrying
/// real diff lines, Sabi Cost ledger entries, and Sabi Attention items for offscreen UX stress testing.
fn stress_stage_hub_snapshot() -> StageHubSnapshot {
    StageHubSnapshot {
        active_stage: StageId::Project(ProjectId::new(1)),
        stages: stress_stages(),
        agents: Vec::new(),
        workers: stress_workers(),
        patches: stress_patches(),
        steering_cadence: SteeringCadence::PerCompile,
        ..StageHubSnapshot::default()
    }
}

fn stress_stages() -> Vec<StageState> {
    vec![
        StageState {
            id: StageId::Project(ProjectId::new(1)),
            title: Str::from_static("Pong"),
            summary: Str::from_static("Score 4 - 2 · 60 fps"),
            actions: vec![
                StageAction { id: Str::from_static("serve"), label: Str::from_static("Serve"), active: false },
                StageAction { id: Str::from_static("reset"), label: Str::from_static("Reset"), active: false },
            ],
            paused: false,
            active: true,
            tick: 1420,
            is_blank: false,
            supports_playback: true,
        },
        StageState {
            id: StageId::Project(ProjectId::new(2)),
            title: Str::from_static("Physics Sandbox"),
            summary: Str::from_static("128 rigid bodies"),
            actions: vec![StageAction {
                id: Str::from_static("burst"),
                label: Str::from_static("Burst"),
                active: false,
            }],
            paused: true,
            active: false,
            tick: 320,
            is_blank: false,
            supports_playback: true,
        },
    ]
}

fn stress_workers() -> Vec<WorkerJob> {
    vec![
        WorkerJob {
            id: 1,
            stage: StageId::Void,
            intent: Str::from_static("Tighten Review header spacing and narrow-width overflow"),
            phase: WorkerPhase::Verifying,
            detail: Str::from_static("Running offscreen sandbox audit at 1280x720 and 800x600"),
            recent_steps: vec![
                Str::from_static("Edited guests/desk/src/review.rs"),
                Str::from_static("Compiled bloomery.desk via Sabi"),
                Str::from_static("Captured offscreen PNGs"),
            ],
            stream_preview: Str::from_static("0 ViewportOverflow, 0 ClippedContent"),
            elapsed_seconds: 18,
        },
        WorkerJob {
            id: 2,
            stage: StageId::Project(ProjectId::new(1)),
            intent: Str::from_static("Add paddle hit flash and subtle court grid"),
            phase: WorkerPhase::Compiling,
            detail: Str::from_static("Compiling aethereal-bloomery-pong"),
            recent_steps: vec![Str::from_static("Updated paddle shader uniforms")],
            stream_preview: Str::from_static("sabi::analyse passed (0 attention defects)"),
            elapsed_seconds: 9,
        },
    ]
}

#[allow(clippy::too_many_lines, reason = "fixture patch data with rich markdown summary and attention items")]
fn stress_patches() -> Vec<QueuedPatch> {
    vec![QueuedPatch {
        id: 101,
        stage: StageId::Void,
        title: Str::from_static("Polish Review drawer header spacing & badge wrapping"),
        summary: Str::from_static(
            "### Review Polish\n\n\
             Eliminates *clipped* secondary labels at `800px` width and aligns **Sabi Cost/Attention** pills.\n\n\
             - Moves **Preview Changes** into `review_header` beside `Discard` and `Merge`\n\
             - Renders Markdown in both `SUMMARY` and Sabi Attention rationale\n\n\
             ```rust\n\
             Row { style: review_header(self.theme), /* Discard · Preview Changes · Merge */ }\n\
             ```",
        ),
        branch: HeadRef::Branch(Str::from_static("ux/review-header-polish")),
        files_touched: Str::from_static("guests/desk/src/review.rs, guests/desk-ui/src/styles.rs"),
        merge_status: MergeStatus::Clean,
        merge_error: Str::empty(),
        previewing: false,
        diff_stats: PatchDiffStats::default(),
        diff_lines: vec![
            Str::from_static("diff --git a/guests/desk/src/review.rs b/guests/desk/src/review.rs"),
            Str::from_static("@@ -42,6 +42,7 @@ fn review_header(theme: WorkbenchTheme) {"),
            Str::from_static("-    Row { gap: 16, padding: 12,"),
            Str::from_static("+    Row { gap: 8, padding: 8, wrap: true,"),
            Str::from_static("         Text { \"Ready to Review\" }"),
            Str::from_static("     }"),
        ],
        cost: CostSummary {
            entries: vec![
                CostEntrySummary {
                    fn_id: Str::from_static("desk::review::build_diff_rows"),
                    time_bound: Str::from_static("O(n)"),
                    space_bound: Str::from_static("O(n)"),
                    allocs_bound: Str::from_static("O(1)"),
                    proof_tier: CostProofTier::StaticMir,
                    certificate_prefix: Str::from_static("8f4a21c0"),
                    assumes_open: false,
                    super_linear: false,
                },
                CostEntrySummary {
                    fn_id: Str::from_static("desk::sandbox::apply_sandbox_stage_command"),
                    time_bound: Str::from_static("O(s + p)"),
                    space_bound: Str::from_static("O(1)"),
                    allocs_bound: Str::from_static("O(1)"),
                    proof_tier: CostProofTier::StaticMir,
                    certificate_prefix: Str::from_static("c31e90ab"),
                    assumes_open: true,
                    super_linear: false,
                },
            ],
            proved_closed_count: 14,
            super_linear_count: 0,
            unproved_count: 1,
            budget_breaches: 0,
        },
        attention: AttentionSummary {
            cadence: SteeringCadence::PerCompile,
            phase: TrajectoryPhase::Converging,
            items: vec![
                AttentionItem {
                    frame_id: aethereal_bloomery_stage::AttentionFrameId::from_external("frame-101-a"),
                    fingerprint: Str::from_static("fp-101-a"),
                    axis: Str::from_static("alloc_in_hot_view"),
                    role: AttentionFrameRole::Defect,
                    objective_score: 88,
                    taste_score: 72,
                    summary: Str::from_static(
                        "Per-frame `Vec` allocation inside `view!` builder; hoist to **`DrawerViewCache`**.",
                    ),
                    location: Str::from_static("guests/desk/src/review.rs:45"),
                    why_trail: Str::from_static("`view!` runs on every *Prepare* cycle when state changes"),
                    budget_note: Str::empty(),
                    resolution: AttentionResolution::Discharged {
                        reason: Str::from_static(
                            "Cached inside `DrawerViewCache::review_attention_rows` via `refresh_review_view_cache()`.",
                        ),
                    },
                    verdict: AttentionVerdict::Unrated,
                },
                AttentionItem {
                    frame_id: aethereal_bloomery_stage::AttentionFrameId::from_external("frame-101-b"),
                    fingerprint: Str::from_static("fp-101-b"),
                    axis: Str::from_static("missing_tooltip_label"),
                    role: AttentionFrameRole::Hotspot,
                    objective_score: 40,
                    taste_score: 81,
                    summary: Str::from_static(
                        "Icon-only action button should carry an explicit **tooltip label** (`Tooltip`).",
                    ),
                    location: Str::from_static("guests/desk/src/review.rs:61"),
                    why_trail: Str::from_static("Improves discoverability for secondary icon controls"),
                    budget_note: Str::empty(),
                    resolution: AttentionResolution::Addressed,
                    verdict: AttentionVerdict::Unrated,
                },
            ],
            open_defects: 0,
            open_hotspots: 0,
            addressed_count: 1,
            discharged_count: 1,
            balloon_squeeze: false,
            taste_calibrated: false,
        },
        review_cards: Vec::new(),
    }]
}

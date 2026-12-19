//! [`Desk`]: Bloomery Studio v5 workbench. Pinned on `CorkBoard` at `PinLayer::Top`, Direct Mode coordinates a
//! decluttered Studio Sidebar (`368px` Chat Rail with 42px Rail Header placing `[Q]` on the far right seam, single-row
//! 36px Simulation Stage Deck, virtualized Markdown chat thread, Queued Next interrupt/send rows, and flush embedded
//! composer with Model/Effort chip) plus an outward-expanding `320px` Worker & Patch Queue Pane and full-width Stage
//! Well Code Review (`Diff | Live Preview`), while Void renders a pure draggable
//! floating card over the live themed GPU Sumi/Washi Void with a quiet top-right Studio capsule.

#![forbid(unsafe_code)]

mod composer;
mod drawer;
mod events;
mod items;
mod layout;
mod live;
pub mod pins;
mod stage;
mod view;
mod xray;

pub use aethereal_bloomery_desk_ui::{DiffLineKind, marks, styles, syntax, tool_group};
use aethereal_bloomery_desk_ui::{canvas, review, state, thread};
pub use aethereal_bloomery_views::{DeskId, DeskRequested, PickPin, Stroke, format_attachment_badge};
pub use canvas::{DockAnchor, ToolMode};
use events::__DeskEventArgs;
pub use items::{
    ArchivedProjectItem, AttachmentChipItem, ChatItem, DrawerTab, EffortLevel, FileEntry, FileLineItem, PatchItem,
    ProjectSidebarItem, ProjectSubtabItem, QueueFilter, QueuedMessage, QueuedMessageItem, RailSide, RecordedFrame,
    RecordedSequence, RecordingSession, StageLens, ThinkingDot, ToolCallItem, WorkerItem, WorkerStepItem,
};
pub use live::{
    DeskAppend, DeskArtifactRead, DeskHead, DeskLink, DeskQuery, DeskStageMedia, DeskToolCall, DeskWindowClose,
    DeskWindowMode,
};
pub use pins::HeldPin;
pub use state::{Activity, DeskState, Placement, Submission, Visibility};
pub use styles::WorkbenchTheme;
pub use thread::{ChatMessage, ChatRole, Moment, Thread};
pub use tool_group::{Reported, ToolGroup, ToolStatus};
pub use view::DeskNode;
use xray::{DeskDescribeEntry, DeskInspectPixel, XrayRuntime};

use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Tick, Turn, Upgrade, Upgrades, actor,
    path,
};
use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvent};
use aethereal_bloomery_journal::{Advanced, Appended, ArtifactRead, HeadIs, Journal, Ref, Staged};
use aethereal_bloomery_reactor::{Reactors, ViewQueried};
use aethereal_bloomery_stage::{StageBus, StageBusCommand, StageHubSnapshot, StageRect};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Bound, Ephemeral};
use aethereal_math::Vec2;
use aethereal_render::frame::Frame;
use aethereal_render::inspect::{EntryDescribed, Inspected};
use aethereal_render::pass::Interface;
use aethereal_tools::{Called, Sheets, Tools};
use aethereal_ui::First;
use aethereal_ui::markdown::{Blocks, Document};
use aethereal_ui::prelude::*;
use aethereal_window::{Closed, Event as WindowEvent, Mode, ModeSet, Subscribe as WindowSubscribe, Window, WindowId};
use core::time::Duration;

/// Fast, unobtrusive tooltip hover delay.
pub(crate) const TIP_DELAY_MILLIS: Duration = Duration::from_millis(320);

/// Cached derived view payloads for the Files and Review drawer tabs so continuous resize frames never re-parse
/// Markdown documents, re-run syntax highlighting, or re-parse patch diffs.
#[derive(Debug, Default)]
pub(crate) struct DrawerViewCache {
    pub(crate) file_markdown_blocks: Blocks,
    pub(crate) file_line_items: Vec<FileLineItem>,
    pub(crate) review_markdown_blocks: Blocks,
    pub(crate) review_collapsible_rows: Vec<review::ReviewDiffRow>,
}

/// Ephemeral in-flight guard that coalesces bursts of `Journal::Advanced` notifications into at most one
/// concurrent `GenesisView` query so heavy tool/build bursts do not flood synchronous view runners.
#[derive(Debug, Default)]
pub(crate) struct RuntimeSync {
    pub(crate) genesis_in_flight: bool,
    pub(crate) genesis_dirty: bool,
}

/// Bloomery Studio v5 workbench actor.
#[derive(Bound, Portability)]
#[kind(name = "bloomery.desk")]
#[allow(clippy::struct_excessive_bools, reason = "independent workspace toggle flags on the Desk actor")]
pub struct Desk {
    pub ui: Screen,
    pub theme: WorkbenchTheme,
    pub rail_side: RailSide,
    pub projects_sidebar_open: bool,
    pub(crate) expanded_projects: Vec<Str>,
    pub archived_stages: Vec<Str>,
    pub(crate) archived_section_open: bool,
    pub prefs_menu_open: bool,
    pub(crate) effort_menu_open: bool,
    pub queue_open: bool,
    pub drawer_tab: DrawerTab,
    pub queue_filter: QueueFilter,
    pub(crate) workers_section_open: bool,
    pub(crate) patches_section_open: bool,
    pub drawer_expanded: bool,
    pub(crate) drawer_width: f32,
    pub(crate) sidebar_width: f32,
    pub ui_scale_percent: u16,
    pub(crate) collapsed_review_files: Vec<Str>,
    pub(crate) pending_step_frames: u32,
    pub(crate) pending_step_stage: Option<Str>,
    pub(crate) file_branch: Str,
    pub(crate) file_dir_stack: Vec<(Str, Ref<Tree>)>,
    pub(crate) file_entries: Vec<FileEntry>,
    pub(crate) file_open_path: Option<Str>,
    pub(crate) file_open_lines: Vec<Str>,
    pub(crate) file_markdown_rendered: bool,
    pub(crate) file_status: Str,
    pub effort: EffortLevel,
    pub anchor: DockAnchor,
    pub(crate) open_review_patch_id: Option<u64>,
    pub active_lens: StageLens,
    pub expanded_worker_id: Option<u64>,
    pub(crate) stage_rect_synced: bool,
    pub(crate) last_stage_rect: Option<StageRect>,
    pub state: DeskState,
    pub now_nanos: u64,
    pub(crate) wall_now_secs: u64,
    pub tool: ToolMode,
    pub(crate) ink: u8,
    pub(crate) strokes: Vec<Stroke>,
    pub(crate) undone_strokes: Vec<Stroke>,
    pub(crate) preview: Option<Stroke>,
    pub pins: Vec<HeldPin>,
    pub recording: RecordingSession,
    pub(crate) recordings: Vec<RecordedSequence>,
    pub(crate) next_recording_id: u64,
    pub(crate) pinned_as: Option<Str>,
    pub(crate) next_pin: u32,
    pub sent_attachments: Str,
    pub(crate) markdown_raw: bool,
    pub thread: Thread,
    pub(crate) draft_doc: Document,
    pub(crate) chat_open: bool,
    pub(crate) drag_pos: Option<Vec2>,
    pub(crate) drag_target: Option<DockAnchor>,
    pub(crate) drawer_cache: Ephemeral<DrawerViewCache>,
    pub(crate) runtime_sync: Ephemeral<RuntimeSync>,
    pub(crate) xray: Ephemeral<XrayRuntime>,
    pub(crate) void_drawer_pos: Option<Vec2>,
    pub(crate) void_drawer_drag_offset: Option<Vec2>,
    pub window: Option<WindowId>,
    pub(crate) window_mode: Mode,
    pub(crate) window_focused: bool,
    pub id: DeskId,
    pub(crate) link: DeskLink,
    pub stage_hub: StageHubSnapshot,
    pub queued_messages: Vec<QueuedMessage>,
    pub(crate) next_queued_message_id: u64,
}

impl Desk {
    /// What it shows and holds.
    #[must_use]
    pub const fn state(&self) -> &DeskState {
        &self.state
    }
    /// Active opaque chrome palette (`Sumi` Dark or `Washi` Light).
    #[must_use]
    pub const fn theme(&self) -> WorkbenchTheme {
        self.theme
    }
    /// Active Studio Dock anchor edge (`Right` or `Left`).
    #[must_use]
    pub const fn rail_side(&self) -> RailSide {
        self.rail_side
    }
    /// Active reasoning effort level shown on the inline composer chip.
    #[must_use]
    pub const fn effort(&self) -> EffortLevel {
        self.effort
    }
    /// Active Void floating card snap anchor.
    #[must_use]
    pub const fn anchor(&self) -> DockAnchor {
        self.anchor
    }
    /// Active Stage Well lens (`Game` or `Review`).
    #[must_use]
    pub const fn active_lens(&self) -> StageLens {
        self.active_lens
    }
    /// Whether the docked left Projects Sidebar is open.
    #[must_use]
    pub fn projects_sidebar_open(&self) -> bool {
        self.projects_sidebar_open && self.state.visibility() == Visibility::Open
    }
    /// Stage ids currently archived in the left Projects Sidebar.
    #[must_use]
    pub fn archived_stages(&self) -> &[Str] {
        &self.archived_stages
    }
    /// Whether the Workspace Preferences popover (`Theme` + `Dock Side`) is open.
    #[must_use]
    pub const fn prefs_menu_open(&self) -> bool {
        self.prefs_menu_open
    }
    /// Whether any click-outside-dismissable popover is open.
    #[must_use]
    pub const fn any_popover_open(&self) -> bool {
        self.prefs_menu_open || self.effort_menu_open
    }
    /// Whether the horizontally expanded Worker & Patch Queue side pane is open.
    #[must_use]
    pub fn queue_open(&self) -> bool {
        self.queue_open && self.state.visibility() == Visibility::Open
    }
    /// Latest multi-stage and worker/patch queue snapshot received from [`StageBus`].
    #[must_use]
    pub const fn stage_hub(&self) -> &StageHubSnapshot {
        &self.stage_hub
    }
    /// Whether an agent turn is currently running.
    #[must_use]
    pub const fn is_waiting(&self) -> bool {
        self.state.waits()
    }
    /// Whether an interactive Start/Stop step-recording session is currently active.
    #[must_use]
    pub const fn is_recording(&self) -> bool {
        self.recording.active
    }
    /// Number of step/annotation frames captured so far in the active recording session.
    #[must_use]
    pub fn recording_frame_count(&self) -> usize {
        self.recording.frames.len()
    }
    /// Completed interactive step-recording sequences currently attached as `Rec Nf` chips.
    #[must_use]
    pub fn recorded_sequences(&self) -> &[RecordedSequence] {
        &self.recordings
    }
    /// Outbound user messages queued to auto-dispatch once the current turn settles.
    #[must_use]
    pub fn queued_messages(&self) -> &[QueuedMessage] {
        &self.queued_messages
    }
    /// Active UI scale percentage (`100`, `115`, or `130`).
    #[must_use]
    pub const fn ui_scale_percent(&self) -> u16 {
        self.ui_scale_percent
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for Desk {
    const PIN: PinName = PinName::new("desk");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Top;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_DESK_WASM"));
}

impl Controls for Desk {
    const HOTKEYS: &'static [&'static str] = &["F1", "AltLeft", "AltRight", "Backquote"];
    const FIRST: &'static [First] =
        &[First::Key("F1"), First::Alt("Backquote"), First::Key("AltLeft"), First::Key("AltRight")];

    fn takes_every_key(&self) -> bool {
        self.tool.captures() || self.any_popover_open()
    }

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        if key.code == "F1" || (key.code == "Backquote" && key.held.alt) {
            self.preview = None;
            if self.any_popover_open() {
                self.close_popovers();
                self.settle_focus();
            } else if self.tool.captures() {
                self.tool = ToolMode::None;
                self.focus_line();
            } else if self.state.visibility() == Visibility::Open {
                self.enter_play_mode(turn)?;
            } else {
                self.enter_direct_mode(turn)?;
            }
            return Ok(());
        }
        if self.any_popover_open() && key.code == "Escape" {
            self.close_popovers();
            self.settle_focus();
            return Ok(());
        }
        if key.held.command() {
            match key.code.as_str() {
                "KeyZ" if key.held.shift => self.redo_stroke(),
                "KeyZ" => self.undo_stroke(),
                "KeyY" => self.redo_stroke(),
                _ => {}
            }
        }

        Ok(())
    }

    fn resized(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sync_stage_rect(turn)
    }
}

#[actor(
    parent = Anywhere,
    key = u64,
    depends(Journal, Reactors, AcpSessions, Tools, StageBus),
    with(aethereal_ui::screen)
)]
impl Desk {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let window = match config.frame {
            Frame::Main(window) => Some(window),
            Frame::Texture(_) | Frame::Compute(_) => None,
        };
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;
        let initial_stage_hub =
            StageHubSnapshot { active_stage: Some(Str::from_static("pong")), ..StageHubSnapshot::default() };
        let theme = WorkbenchTheme::default();
        let mut desk = Self {
            ui,
            theme,
            rail_side: RailSide::default(),
            projects_sidebar_open: false,
            expanded_projects: vec![Str::from_static("pong")],
            archived_stages: Vec::new(),
            archived_section_open: false,
            prefs_menu_open: false,
            effort_menu_open: false,
            queue_open: false,
            drawer_tab: DrawerTab::Queue,
            queue_filter: QueueFilter::All,
            workers_section_open: true,
            patches_section_open: true,
            drawer_expanded: false,
            drawer_width: styles::QUEUE_PANE_WIDTH_PIXELS,
            sidebar_width: styles::SIDEBAR_WIDTH_PIXELS,
            ui_scale_percent: 100,
            collapsed_review_files: Vec::new(),
            pending_step_frames: 0,
            pending_step_stage: None,
            file_branch: Str::from_static("engine/deployed"),
            file_dir_stack: Vec::new(),
            file_entries: Vec::new(),
            file_open_path: None,
            file_open_lines: Vec::new(),
            file_markdown_rendered: true,
            file_status: Str::from_static("Ready"),
            effort: EffortLevel::default(),
            anchor: DockAnchor::default(),
            open_review_patch_id: None,
            active_lens: StageLens::Game,
            expanded_worker_id: None,
            stage_rect_synced: false,
            last_stage_rect: None,
            state: DeskState::default(),
            now_nanos: 0,
            wall_now_secs: turn.wall_time().secs(),
            tool: ToolMode::None,
            ink: 0,
            strokes: Vec::new(),
            undone_strokes: Vec::new(),
            preview: None,
            pins: Vec::new(),
            recording: RecordingSession::default(),
            recordings: Vec::new(),
            next_recording_id: 1,
            pinned_as: Some(text!("{}", config.name)),
            next_pin: 1,
            sent_attachments: Str::empty(),
            markdown_raw: true,
            thread: Thread::default(),
            draft_doc: Document::default(),
            chat_open: true,
            drag_pos: None,
            drag_target: None,
            drawer_cache: Ephemeral::default(),
            runtime_sync: Ephemeral::default(),
            xray: Ephemeral::default(),
            void_drawer_pos: None,
            void_drawer_drag_offset: None,
            window,
            window_mode: Mode::Windowed,
            window_focused: true,
            id: DeskId(text!("{}", config.name)),
            link: DeskLink::default(),
            stage_hub: initial_stage_hub,
            queued_messages: Vec::new(),
            next_queued_message_id: 1,
        };
        let initial_rect = desk.computed_stage_rect();
        desk.stage_rect_synced = true;
        desk.last_stage_rect = initial_rect;
        desk.focus_line();
        if let Some(window_id) = window {
            turn.to(path::<Window>(window_id)).send(&WindowSubscribe)?;
        }
        Self::connect_runtime(&desk.id, initial_rect, theme.is_dark(), turn)?;
        desk.runtime_sync.genesis_in_flight = true;

        Ok(desk)
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.now_nanos = tick.elapsed_nanos;
        let secs = turn.wall_time().secs();
        if secs != 0 {
            self.wall_now_secs = secs;
        }
        if !self.needs_tick() {
            turn.unsubscribe::<Tick>();
            return Ok(());
        }
        if self.pending_step_frames > 0 {
            let still_same = self.pending_step_stage.is_some()
                && self.stage_hub.active_stage == self.pending_step_stage
                && self.active_stage_paused();
            if still_same {
                if let Some(active) = self.stage_hub.active_stage.clone()
                    && let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active)
                {
                    state.tick = state.tick.saturating_add(1);
                }
                Self::send_stage_command(&StageBusCommand::StepFrames(1), turn)?;
                self.pending_step_frames = self.pending_step_frames.saturating_sub(1);
                if self.pending_step_frames == 0 {
                    self.pending_step_stage = None;
                    if self.recording.active {
                        self.record_step_frame(Str::from_static("animated step"), turn)?;
                    }
                }
            } else {
                self.pending_step_frames = 0;
                self.pending_step_stage = None;
            }
        }

        Ok(())
    }

    #[tell]
    fn stage_hub_snapshot(&mut self, snapshot: StageHubSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(worker_id) = self.expanded_worker_id
            && !snapshot.workers.iter().any(|job| job.id == worker_id)
        {
            self.expanded_worker_id = None;
        }
        if let Some(review_id) = self.open_review_patch_id {
            if let Some(patch) = snapshot.patches.iter().find(|patch| patch.id == review_id) {
                if matches!(self.active_lens, StageLens::Review { patch_id, .. } if patch_id == review_id) {
                    self.active_lens = StageLens::Review { patch_id: review_id, live_preview: patch.previewing };
                }
            } else {
                self.open_review_patch_id = None;
                if matches!(self.active_lens, StageLens::Review { .. }) {
                    self.active_lens = StageLens::Game;
                }
            }
        }
        self.stage_hub = snapshot;
        self.refresh_review_view_cache();
        self.sync_stage_rect(turn)
    }

    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[tell]
    fn journal_advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_journal_advanced(turn)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor handler signature returns Result")]
    fn stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_stream_event(event, turn);

        Ok(())
    }

    #[answer]
    fn head_is(&mut self, (answered, _): (Answered<HeadIs>, DeskHead), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_head_is(&answered, turn)
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, _): (Answered<Appended>, DeskAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_appended(&answered, turn)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor handler signature returns Result")]
    fn tools_sheets(&mut self, sheets: Sheets, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_tools_sheets(&sheets);

        Ok(())
    }

    #[answer]
    fn tool_called(
        &mut self,
        (answered, kind): (Answered<Called>, DeskToolCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match kind {
            DeskToolCall::Capture => self.on_capture_called(answered, turn),
            DeskToolCall::RecordFrame { session_id, frame_index } => {
                Self::on_record_frame_called(session_id, frame_index, answered, turn)
            }
        }
    }

    #[answer]
    fn media_staged(
        &mut self,
        (answered, kind): (Answered<Staged>, DeskStageMedia),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match kind {
            DeskStageMedia::Prompt => self.on_media_staged(&answered, turn),
            DeskStageMedia::RecordFrame { session_id, frame_index } => {
                self.on_record_frame_staged(session_id, frame_index, &answered);
                Ok(())
            }
        }
    }

    #[answer]
    fn view_queried(
        &mut self,
        (answered, context): (Answered<ViewQueried>, DeskQuery),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_view_queried(answered, context, turn)
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn artifact_read(
        &mut self,
        (answered, reading): (Answered<ArtifactRead>, DeskArtifactRead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_artifact_read(answered, reading, turn);
        Ok(())
    }

    #[tell]
    fn window_event(&mut self, event: WindowEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            WindowEvent::Moded(mode) => {
                if self.window_mode != mode {
                    self.window_mode = mode;
                    self.sync_stage_rect(turn)?;
                }
            }
            WindowEvent::FocusGained => self.window_focused = true,
            WindowEvent::FocusLost => self.window_focused = false,
            _ => {}
        }
        Ok(())
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn window_mode_set(
        &mut self,
        _: (Answered<ModeSet>, DeskWindowMode),
        _turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn window_closed(
        &mut self,
        _: (Answered<Closed>, DeskWindowClose),
        _turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    fn inspected_pixel(
        &mut self,
        (answered, ctx): (Answered<Inspected>, DeskInspectPixel),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_inspected_pixel(&answered, ctx, turn)
    }

    #[answer]
    fn described_entry(
        &mut self,
        (answered, ctx): (Answered<EntryDescribed>, DeskDescribeEntry),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_described_entry(&answered, &ctx, turn)
    }
}

impl Upgrades for Desk {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let state: DeskState = old.form.state.ok().flatten().unwrap_or_default();
        let draft_doc = old.form.draft_doc.ok().flatten().unwrap_or_else(|| Document::new(state.draft()));
        let thread = old.form.thread.ok().flatten().unwrap_or_default();

        let mut desk = Self {
            ui: old.form.ui?.ok_or_else(|| TakeOverError::missing("ui"))?,
            theme: old.form.theme.ok().flatten().unwrap_or_default(),
            rail_side: old.form.rail_side.ok().flatten().unwrap_or_default(),
            projects_sidebar_open: old.form.projects_sidebar_open.ok().flatten().unwrap_or(false),
            expanded_projects: old
                .form
                .expanded_projects
                .ok()
                .flatten()
                .unwrap_or_else(|| vec![Str::from_static("pong")]),
            archived_stages: old.form.archived_stages.ok().flatten().unwrap_or_default(),
            archived_section_open: old.form.archived_section_open.ok().flatten().unwrap_or(false),
            prefs_menu_open: old.form.prefs_menu_open.ok().flatten().unwrap_or(false),
            effort_menu_open: false,
            queue_open: old.form.queue_open.ok().flatten().unwrap_or(false),
            drawer_tab: old.form.drawer_tab.ok().flatten().unwrap_or_default(),
            queue_filter: old.form.queue_filter.ok().flatten().unwrap_or_default(),
            workers_section_open: old.form.workers_section_open.ok().flatten().unwrap_or(true),
            patches_section_open: old.form.patches_section_open.ok().flatten().unwrap_or(true),
            drawer_expanded: old.form.drawer_expanded.ok().flatten().unwrap_or(false),
            drawer_width: old.form.drawer_width.ok().flatten().unwrap_or(styles::QUEUE_PANE_WIDTH_PIXELS).max(260.0),
            sidebar_width: old
                .form
                .sidebar_width
                .ok()
                .flatten()
                .unwrap_or(styles::SIDEBAR_WIDTH_PIXELS)
                .max(styles::SIDEBAR_WIDTH_PIXELS),
            ui_scale_percent: old.form.ui_scale_percent.ok().flatten().unwrap_or(100),
            collapsed_review_files: old.form.collapsed_review_files.ok().flatten().unwrap_or_default(),
            pending_step_frames: 0,
            pending_step_stage: None,
            file_branch: old.form.file_branch.ok().flatten().unwrap_or_else(|| Str::from_static("engine/deployed")),
            file_dir_stack: old.form.file_dir_stack.ok().flatten().unwrap_or_default(),
            file_entries: old.form.file_entries.ok().flatten().unwrap_or_default(),
            file_open_path: old.form.file_open_path.ok().flatten().flatten(),
            file_open_lines: old.form.file_open_lines.ok().flatten().unwrap_or_default(),
            file_markdown_rendered: old.form.file_markdown_rendered.ok().flatten().unwrap_or(true),
            file_status: old.form.file_status.ok().flatten().unwrap_or_else(|| Str::from_static("Ready")),
            effort: old.form.effort.ok().flatten().unwrap_or_default(),
            anchor: old.form.anchor.ok().flatten().unwrap_or_default(),
            open_review_patch_id: old.form.open_review_patch_id.ok().flatten().flatten(),
            active_lens: old.form.active_lens.ok().flatten().unwrap_or_default(),
            expanded_worker_id: old.form.expanded_worker_id.ok().flatten().flatten(),
            stage_rect_synced: false,
            last_stage_rect: None,
            state,
            now_nanos: old.form.now_nanos.ok().flatten().unwrap_or(0),
            wall_now_secs: old.form.wall_now_secs.ok().flatten().unwrap_or(0),
            tool: old.form.tool.ok().flatten().unwrap_or_default(),
            ink: old.form.ink.ok().flatten().unwrap_or(0),
            strokes: old.form.strokes.ok().flatten().unwrap_or_default(),
            undone_strokes: old.form.undone_strokes.ok().flatten().unwrap_or_default(),
            preview: None,
            pins: old.form.pins.ok().flatten().unwrap_or_default(),
            recording: old.form.recording.ok().flatten().unwrap_or_default(),
            recordings: old.form.recordings.ok().flatten().unwrap_or_default(),
            next_recording_id: old.form.next_recording_id.ok().flatten().unwrap_or(1),
            pinned_as: old.form.pinned_as.ok().flatten().flatten(),
            next_pin: old.form.next_pin.ok().flatten().unwrap_or(1),
            sent_attachments: old.form.sent_attachments.ok().flatten().unwrap_or_default(),
            markdown_raw: old.form.markdown_raw.ok().flatten().unwrap_or(true),
            thread,
            draft_doc,
            chat_open: old.form.chat_open.ok().flatten().unwrap_or(true),
            drag_pos: None,
            drag_target: None,
            drawer_cache: Ephemeral::default(),
            runtime_sync: Ephemeral::default(),
            xray: Ephemeral::default(),
            void_drawer_pos: old.form.void_drawer_pos.ok().flatten().flatten(),
            void_drawer_drag_offset: None,
            window: old.form.window.ok().flatten().flatten(),
            window_mode: old.form.window_mode.ok().flatten().unwrap_or(Mode::Windowed),
            window_focused: old.form.window_focused.ok().flatten().unwrap_or(true),
            id: old.form.id.ok().flatten().unwrap_or_else(|| DeskId(text!("desk"))),
            link: old.form.link.ok().flatten().unwrap_or_default(),
            stage_hub: old.form.stage_hub.ok().flatten().unwrap_or_default(),
            queued_messages: old.form.queued_messages.ok().flatten().unwrap_or_default(),
            next_queued_message_id: old.form.next_queued_message_id.ok().flatten().unwrap_or(1),
        };
        desk.refresh_file_view_cache();
        desk.refresh_review_view_cache();
        Ok(desk)
    }
}

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Desk);

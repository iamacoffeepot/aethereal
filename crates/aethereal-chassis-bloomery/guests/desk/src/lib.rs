//! [`Desk`]: Bloomery Studio v5 workbench. Pinned on `CorkBoard` at `PinLayer::Top`, Direct Mode coordinates a
//! decluttered Studio Sidebar (`368px` Chat Rail with 42px Rail Header placing `[Q]` on the far right seam, single-row
//! 36px Simulation Stage Deck, virtualized Markdown chat thread, Queued Next interrupt/send rows, and flush embedded
//! composer with Model/Effort chip) plus an outward-expanding `320px` Worker & Patch Queue Pane and full-width Stage
//! Well Code Review (`Diff | Live Preview`), while Void renders a pure draggable
//! floating card over the live themed GPU Sumi/Washi Void with a quiet top-right Studio capsule.

#![forbid(unsafe_code)]

mod agent_config;
mod agents;
mod bloom;
mod composer;
mod desk_state;
mod drawer;
mod events;
mod items;
mod layout;
mod live;
pub mod pins;
mod sabi_view;
mod sandbox;
mod stage;
mod view;
mod xray;

pub use aethereal_bloomery_desk_ui::{DiffLineKind, marks, styles, syntax, tool_group};
use aethereal_bloomery_desk_ui::{canvas, review, state, thread};
pub use aethereal_bloomery_views::{DeskId, DeskRequested, PickPin, Stroke, format_attachment_badge};
pub use bloom::{
    BloomActorItem, BloomCapabilityItem, BloomExportState, BloomFilePickTarget, BloomModalState, BloomPickerState,
};
pub use canvas::{DockAnchor, ToolMode};
pub use desk_state::{
    ActiveAgent, AgentConnectionNotice, DraftAgentTab, HistoryFilter, LastUsedAgentConfig, OpenAgentStage,
    OpenAgentTab, PendingAgentConfig, SessionCapabilities, SessionModelChoice,
};
use desk_state::{
    DeskWindow, DockDrag, ExpandedWorker, FileIndexRoot, FollowedAgentSession, InlineAgentRename, MergingPatch,
    OpenFile, OpenReview, PenPreview, PendingDraftBind, ReviewSabiPanel, StageRectSync, StepPending, VoidDrawerDrag,
    VoidDrawerPos,
};
pub use items::{
    AgentStageTimelineItem, AgentTabItem, ArchivedProjectItem, AttachmentChipItem, ChatItem, ConfigOptionItem,
    DrawerTab, EffortLevel, FileEntry, FileLineItem, HistoryAgentItem, HistoryPopoverItem, ModelSubmenuItem, PatchItem,
    ProjectSidebarItem, ProjectSubtabItem, QueueFilter, QueuedMessage, QueuedMessageItem, RailSide, RecordedFrame,
    RecordedSequence, RecordingSession, StageLens, ThinkingDot, ToolCallItem, WorkerItem, WorkerStepItem,
};
pub use live::{
    DeskAppend, DeskArtifactRead, DeskHead, DeskLink, DeskQuery, DeskStageMedia, DeskToolCall, DeskWindowClose,
    DeskWindowMode,
};
pub use pins::HeldPin;
pub use sandbox::DeskStageSnapshot;
pub use state::{Activity, DeskState, Placement, Submission, Visibility};
pub use styles::WorkbenchTheme;
pub use thread::{ChatMessage, ChatRole, Moment, Thread};
pub use tool_group::{Reported, ToolGroup, ToolStatus};
pub use view::{
    AgentStageNode, BloomModalNode, ChatPaneNode, ComposerNode, DeskNode, ExportPaneNode, FileStageNode, FilesPaneNode,
    HistoryStageNode, LensStripNode, ProjectsSidebarNode, QueuePaneNode, ReviewPreviewBarNode, ReviewStageNode,
    RightPanelNode, TitlebarNode,
};
use xray::{DeskDescribeEntry, DeskInspectPixel, XrayRuntime};

use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Tick, Turn, Upgrade, Upgrades, actor,
    path,
};
use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvent};
use aethereal_bloomery_journal::{Advanced, Appended, ArtifactRead, HeadIs, Journal, Ref, Staged};
use aethereal_bloomery_reactor::{Reactors, ViewQueried};
use aethereal_bloomery_stage::{StageBus, StageBusCommand, StageHubSnapshot, StageRuntimeFault, VOID_STAGE_ID};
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
use aethereal_window::{
    Closed, Event as WindowEvent, Mode, ModeSet, PickedFile, Subscribe as WindowSubscribe, Window, WindowId,
};
use core::time::Duration;

/// Fast, unobtrusive tooltip hover delay.
const TIP_DELAY_MILLIS: Duration = Duration::from_millis(320);

/// Cached derived view payloads for the Files and Review drawer tabs so continuous resize frames never re-parse
/// Markdown documents, re-run syntax highlighting, or re-parse patch diffs.
/// Ephemeral inline rename state for renaming a project in the left Projects sidebar.
#[derive(Debug, Default)]
enum ProjectRenameState {
    #[default]
    Idle,
    Editing {
        stage_id: Str,
        draft: Str,
    },
}

#[derive(Debug, Default)]
struct DrawerViewCache {
    file_markdown_blocks: Blocks,
    file_line_items: Vec<FileLineItem>,
    review_markdown_blocks: Blocks,
    review_attention_rows: Vec<items::ReviewAttentionRow>,
    review_collapsible_rows: Vec<review::ReviewDiffRow>,
    chat_threads: Vec<(ActiveAgent, Thread)>,
    agent_capabilities: Vec<(ActiveAgent, SessionCapabilities)>,
    agent_queued_messages: Vec<(ActiveAgent, Vec<QueuedMessage>)>,
    project_rename: ProjectRenameState,
    bloom_modal: BloomModalState,
    bloom_export: BloomExportState,
    bloom_picker: BloomPickerState,
    boot_stage_synced: bool,
}

/// Ephemeral in-flight guard that coalesces bursts of `Journal::Advanced` notifications into at most one
/// concurrent `GenesisView` query so heavy tool/build bursts do not flood synchronous view runners.
#[derive(Debug, Default)]
struct RuntimeSync {
    genesis_in_flight: bool,
    genesis_dirty: bool,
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
    expanded_projects: Vec<Str>,
    pub archived_stages: Vec<Str>,
    pub deleted_stages: Vec<Str>,
    archived_section_open: bool,
    pub queue_open: bool,
    pub drawer_tab: DrawerTab,
    pub queue_filter: QueueFilter,
    workers_section_open: bool,
    patches_section_open: bool,
    pub drawer_expanded: bool,
    projects_sidebar_width: f32,
    drawer_width: f32,
    sidebar_width: f32,
    pub ui_scale_percent: u16,
    collapsed_review_files: Vec<Str>,
    step_pending: StepPending,
    file_branch: Str,
    file_branches: Vec<(Str, Ref<Tree>)>,
    file_search_query: Str,
    file_dir_stack: Vec<(Str, Ref<Tree>)>,
    file_entries: Vec<FileEntry>,
    file_branch_index: Vec<FileEntry>,
    file_index_root: FileIndexRoot,
    file_index_dirs_visited: u32,
    file_open: OpenFile,
    file_open_lines: Vec<Str>,
    file_markdown_rendered: bool,
    file_status: Str,
    pub effort: EffortLevel,
    pub anchor: DockAnchor,
    open_review: OpenReview,
    merging_patch: MergingPatch,
    pub review_sabi_panel: ReviewSabiPanel,
    pub active_lens: StageLens,
    expanded_worker: ExpandedWorker,
    stage_rect_sync: StageRectSync,
    pub state: DeskState,
    pub now_nanos: u64,
    wall_now_secs: u64,
    pub tool: ToolMode,
    ink: u8,
    strokes: Vec<Stroke>,
    undone_strokes: Vec<Stroke>,
    pen_preview: PenPreview,
    pub pins: Vec<HeldPin>,
    pub recording: RecordingSession,
    recordings: Vec<RecordedSequence>,
    next_recording_id: u64,
    next_pin: u32,
    pub sent_attachments: Str,
    markdown_raw: bool,
    pub thread: Thread,
    draft_doc: Document,
    chat_open: bool,
    dock_drag: DockDrag,
    drawer_cache: Ephemeral<DrawerViewCache>,
    runtime_sync: Ephemeral<RuntimeSync>,
    xray: Ephemeral<XrayRuntime>,
    void_drawer_pos: VoidDrawerPos,
    void_drawer_drag: VoidDrawerDrag,
    window: DeskWindow,
    window_mode: Mode,
    window_focused: bool,
    pub id: DeskId,
    link: DeskLink,
    pub stage_hub: StageHubSnapshot,
    pub queued_messages: Vec<QueuedMessage>,
    next_queued_message_id: u64,
    pub active_agent: ActiveAgent,
    pub open_agent_stage: OpenAgentStage,
    pub agent_notice: AgentConnectionNotice,
    pub agent_rename: InlineAgentRename,
    pub followed_agent_session: FollowedAgentSession,
    pub agent_history_open: bool,
    pub stage_agent_timeline: Vec<AgentStageTimelineItem>,
    pub selected_profile: Str,
    pub selected_model: SessionModelChoice,
    pub session_capabilities: SessionCapabilities,
    pub pending_agent_config: PendingAgentConfig,
    pub history_filter: HistoryFilter,
    pub history_search: Str,
    pub draft_agent_tabs: Vec<DraftAgentTab>,
    pub open_agent_tabs: Vec<OpenAgentTab>,
    project_active_agent: Vec<(Str, ActiveAgent)>,
    next_draft_agent_id: u64,
    pub last_used_agent_config: LastUsedAgentConfig,
    pending_draft_bind: PendingDraftBind,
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

    #[must_use]
    pub fn file_branch(&self) -> &str {
        self.file_branch.as_str()
    }

    #[must_use]
    pub fn file_search_query(&self) -> &str {
        self.file_search_query.as_str()
    }

    #[must_use]
    pub fn file_branch_index(&self) -> &[FileEntry] {
        &self.file_branch_index
    }

    #[must_use]
    pub fn draft_agent_tabs(&self) -> &[DraftAgentTab] {
        &self.draft_agent_tabs
    }

    #[must_use]
    pub fn open_agent_tabs(&self) -> &[OpenAgentTab] {
        &self.open_agent_tabs
    }

    #[must_use]
    pub const fn last_used_agent_config(&self) -> &LastUsedAgentConfig {
        &self.last_used_agent_config
    }

    #[must_use]
    pub fn file_open_path(&self) -> Option<&str> {
        self.file_open.as_deref()
    }

    /// Whether the docked left Projects Sidebar is open (independent of the Right Panel).
    #[must_use]
    pub const fn projects_sidebar_open(&self) -> bool {
        self.projects_sidebar_open
    }

    /// Whether the unified Right Panel (`Chat | Queue | Files`) is open (independent of Projects Sidebar).
    #[must_use]
    pub fn right_panel_open(&self) -> bool {
        self.state.visibility() == Visibility::Open
    }

    /// Stage ids currently archived in the left Projects Sidebar.
    #[must_use]
    pub fn archived_stages(&self) -> &[Str] {
        &self.archived_stages
    }

    /// Stage ids soft-deleted from the archived list (kept on disk/journal and recoverable via `/restore-project`).
    #[must_use]
    pub fn deleted_stages(&self) -> &[Str] {
        &self.deleted_stages
    }

    /// Whether the Workspace Preferences popup (`Theme`, `UI Scale`, `Dock Side`, etc.) is open.
    #[must_use]
    pub fn prefs_menu_open(&self) -> bool {
        self.ui.popup_open(&DeskNode::Titlebar(TitlebarNode::PrefsBtn).path())
    }

    /// Whether the lightweight Chat History (`⏱`) popup is open.
    #[must_use]
    pub fn agent_history_popover_open(&self) -> bool {
        self.ui.popup_open(&DeskNode::chat(ChatPaneNode::AgentHistoryBtn).path())
    }

    /// Whether the Provider picker popup in the composer footer is open.
    #[must_use]
    pub fn provider_menu_open(&self) -> bool {
        self.ui.popup_open(&DeskNode::composer(ComposerNode::ProviderBtn).path())
    }

    /// Whether any screen-managed popup is currently open.
    #[must_use]
    pub fn any_popover_open(&self) -> bool {
        self.prefs_menu_open()
            || self.effort_menu_open()
            || self.provider_menu_open()
            || self.agent_history_popover_open()
    }

    #[must_use]
    pub const fn active_agent(&self) -> ActiveAgent {
        self.active_agent
    }

    #[must_use]
    pub const fn open_agent_stage(&self) -> OpenAgentStage {
        self.open_agent_stage
    }

    #[must_use]
    pub const fn agent_notice(&self) -> &AgentConnectionNotice {
        &self.agent_notice
    }

    #[must_use]
    pub const fn selected_model(&self) -> &SessionModelChoice {
        &self.selected_model
    }

    #[must_use]
    pub const fn pending_agent_config(&self) -> &PendingAgentConfig {
        &self.pending_agent_config
    }

    #[must_use]
    pub fn history_search(&self) -> &str {
        self.history_search.as_str()
    }

    /// Whether the unified Right Panel is currently showing a non-Chat workbench tab (`Queue` or `Files`).
    #[must_use]
    pub fn queue_open(&self) -> bool {
        self.right_panel_open() && self.drawer_tab != DrawerTab::Chat
    }

    /// Latest multi-stage and worker/patch queue snapshot received from [`StageBus`].
    #[must_use]
    pub const fn stage_hub(&self) -> &StageHubSnapshot {
        &self.stage_hub
    }

    /// Whether the active chat tab currently has a running agent turn.
    #[must_use]
    pub fn is_waiting(&self) -> bool {
        self.is_active_chat_running()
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

    /// Expanded worker row id inside the Queue drawer, if any.
    #[must_use]
    pub const fn expanded_worker_id(&self) -> Option<u64> {
        self.expanded_worker.id()
    }

    /// Live in-progress markup stroke on the annotation canvas, if any.
    #[must_use]
    pub fn pen_preview(&self) -> Option<Stroke> {
        self.pen_preview.as_option()
    }

    /// Active Void floating card drag position, if dragging.
    #[must_use]
    pub const fn dock_drag_pos(&self) -> Option<Vec2> {
        self.dock_drag.pos()
    }

    /// Active Void floating card snap target, if dragging.
    #[must_use]
    pub const fn dock_drag_target(&self) -> Option<DockAnchor> {
        self.dock_drag.target()
    }

    /// Bound host window id when pinned onto a main window frame.
    #[must_use]
    pub const fn window_id(&self) -> Option<WindowId> {
        self.window.id()
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for Desk {
    const PIN: PinName = PinName::new("desk");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Top;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_DESK_WASM"));
}

impl Controls for Desk {
    const HOTKEYS: &'static [&'static str] = &[
        KeyCode::Escape.as_str(),
        KeyCode::F1.as_str(),
        KeyCode::AltLeft.as_str(),
        KeyCode::AltRight.as_str(),
        KeyCode::Backquote.as_str(),
    ];
    const FIRST: &'static [First] = &[
        First::key(KeyCode::Escape),
        First::key(KeyCode::F1),
        First::alt(KeyCode::Backquote),
        First::key(KeyCode::AltLeft),
        First::key(KeyCode::AltRight),
    ];

    fn takes_every_key(&self) -> bool {
        self.tool.captures()
    }

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        match key.key_code() {
            Some(KeyCode::Escape) => {
                if self.bloom_modal_open() {
                    self.dismiss_bloom_modal();
                    self.settle_focus();
                } else {
                    self.ui.shut_popups();
                }
            }
            Some(KeyCode::F1) => self.toggle_desk_mode(turn)?,
            Some(KeyCode::Backquote) if key.held.alt => self.toggle_desk_mode(turn)?,
            Some(KeyCode::KeyZ) if key.held.command() && key.held.shift => self.redo_stroke(),
            Some(KeyCode::KeyZ) if key.held.command() => self.undo_stroke(),
            Some(KeyCode::KeyY) if key.held.command() => self.redo_stroke(),
            _ => {}
        }

        Ok(())
    }

    fn resized(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sync_stage_rect(turn)
    }
}

impl Desk {
    /// Toggles Desk focus/play mode or dismisses open popovers/markup tools on `F1` / `Alt+Backquote`.
    fn toggle_desk_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pen_preview.clear();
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
        Ok(())
    }
}

#[actor(
    parent = Anywhere,
    key = u64,
    depends(Journal, Reactors, AcpSessions, Tools, StageBus),
    with(aethereal_ui::screen)
)]
impl Desk {
    #[allow(clippy::too_many_lines, reason = "initializes flat actor state fields on Desk startup")]
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let window = match config.frame {
            Frame::Main(window) => DeskWindow::Main(window),
            Frame::Texture(_) | Frame::Compute(_) => DeskWindow::Offscreen,
        };
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;
        let initial_stage_hub = StageHubSnapshot {
            active_stage: Str::from_static(VOID_STAGE_ID),
            stages: vec![aethereal_bloomery_stage::void_stage_state(true)],
            ..StageHubSnapshot::default()
        };
        let theme = WorkbenchTheme::default();
        let mut desk = Self {
            ui,
            theme,
            rail_side: RailSide::default(),
            projects_sidebar_open: false,
            expanded_projects: vec![Str::from_static(VOID_STAGE_ID)],
            archived_stages: Vec::new(),
            deleted_stages: Vec::new(),
            archived_section_open: false,
            queue_open: false,
            drawer_tab: DrawerTab::Chat,
            queue_filter: QueueFilter::All,
            workers_section_open: true,
            patches_section_open: true,
            drawer_expanded: false,
            projects_sidebar_width: styles::PROJECTS_SIDEBAR_WIDTH_PIXELS,
            drawer_width: styles::QUEUE_PANE_WIDTH_PIXELS,
            sidebar_width: styles::SIDEBAR_WIDTH_PIXELS,
            ui_scale_percent: 100,
            collapsed_review_files: Vec::new(),
            step_pending: StepPending::Idle,
            file_branch: Str::from_static("engine/deployed"),
            file_branches: Vec::new(),
            file_search_query: Str::empty(),
            file_dir_stack: Vec::new(),
            file_entries: Vec::new(),
            file_branch_index: Vec::new(),
            file_index_root: FileIndexRoot::Idle,
            file_index_dirs_visited: 0,
            file_open: OpenFile::Closed,
            file_open_lines: Vec::new(),
            file_markdown_rendered: true,
            file_status: Str::from_static("Ready"),
            effort: EffortLevel::default(),
            anchor: DockAnchor::default(),
            open_review: OpenReview::None,
            merging_patch: MergingPatch::Idle,
            review_sabi_panel: ReviewSabiPanel::Closed,
            active_lens: StageLens::Game,
            expanded_worker: ExpandedWorker::None,
            stage_rect_sync: StageRectSync::Unsynced,
            state: DeskState::default(),
            now_nanos: 0,
            wall_now_secs: turn.wall_time().secs(),
            tool: ToolMode::None,
            ink: 0,
            strokes: Vec::new(),
            undone_strokes: Vec::new(),
            pen_preview: PenPreview::Idle,
            pins: Vec::new(),
            recording: RecordingSession::default(),
            recordings: Vec::new(),
            next_recording_id: 1,
            next_pin: 1,
            sent_attachments: Str::empty(),
            markdown_raw: true,
            thread: Thread::default(),
            draft_doc: Document::default(),
            chat_open: true,
            dock_drag: DockDrag::Idle,
            drawer_cache: Ephemeral::default(),
            runtime_sync: Ephemeral::default(),
            xray: Ephemeral::default(),
            void_drawer_pos: VoidDrawerPos::Auto,
            void_drawer_drag: VoidDrawerDrag::Idle,
            window,
            window_mode: Mode::Windowed,
            window_focused: true,
            id: DeskId(text!("{}", config.name)),
            link: DeskLink::default(),
            stage_hub: initial_stage_hub,
            queued_messages: Vec::new(),
            next_queued_message_id: 1,
            active_agent: ActiveAgent::Main,
            open_agent_stage: OpenAgentStage::None,
            agent_notice: AgentConnectionNotice::Healthy,
            agent_rename: InlineAgentRename::Idle,
            followed_agent_session: FollowedAgentSession::None,
            agent_history_open: false,
            stage_agent_timeline: Vec::new(),
            selected_profile: Str::empty(),
            selected_model: SessionModelChoice::ProviderDefault,
            session_capabilities: SessionCapabilities::default(),
            pending_agent_config: PendingAgentConfig::None,
            history_filter: HistoryFilter::All,
            history_search: Str::empty(),
            draft_agent_tabs: Vec::new(),
            open_agent_tabs: Vec::new(),
            project_active_agent: Vec::new(),
            next_draft_agent_id: 1,
            last_used_agent_config: LastUsedAgentConfig::default(),
            pending_draft_bind: PendingDraftBind::None,
        };
        let initial_rect = desk.computed_stage_rect();
        desk.stage_rect_sync = StageRectSync::from_rect(initial_rect);
        desk.focus_line();
        if desk.is_sandbox() {
            desk.connect_sandbox(&config.name, turn)?;
        } else {
            if let DeskWindow::Main(window_id) = window {
                turn.to(path::<Window>(window_id)).send(&WindowSubscribe)?;
            }
            Self::connect_runtime(&desk.id, initial_rect, theme.is_dark(), turn)?;
            desk.runtime_sync.genesis_in_flight = true;
        }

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
        let paused = self.active_stage_paused();
        if let StepPending::Stepping { stage, frames } = &mut self.step_pending {
            let still_same = self.stage_hub.active_stage == *stage && paused;
            if still_same {
                let active = stage.clone();
                let remaining = frames.saturating_sub(1);
                if remaining == 0 {
                    self.step_pending.clear();
                } else {
                    *frames = remaining;
                }

                if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
                    state.tick = state.tick.saturating_add(1);
                }
                self.send_stage_command(&StageBusCommand::StepFrames(1), turn)?;

                if remaining == 0 && self.recording.active {
                    self.record_step_frame(Str::from_static("animated step"), turn)?;
                }
            } else {
                self.step_pending.clear();
            }
        }

        Ok(())
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result<(), Fault>")]
    fn stage_snapshot_read(
        &mut self,
        (answered, _): (Answered<StageHubSnapshot>, DeskStageSnapshot),
    ) -> Result<(), Fault> {
        self.on_sandbox_stage_snapshot(answered);

        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result<(), Fault>")]
    fn stage_runtime_fault(&mut self, fault: StageRuntimeFault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_seconds = turn.wall_time().millis() / 1000;
        let reason = text!("{}: {}", fault.source, fault.detail);
        self.agent_notice = AgentConnectionNotice::Detached { reason };
        self.thread.notice(text!("**Runtime fault (`{}`):** {}", fault.source, fault.detail), now_seconds);
        if self.is_waiting() {
            self.end_turn(Str::empty(), now_seconds);
        }
        Ok(())
    }

    #[tell]
    fn stage_hub_snapshot(&mut self, snapshot: StageHubSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(worker_id) = self.expanded_worker.id() {
            if !snapshot.workers.iter().any(|job| job.id == worker_id) {
                self.expanded_worker.clear();
            }
        }

        if let Some(review_id) = self.open_review.patch_id() {
            if let Some(patch) = snapshot.patches.iter().find(|patch| patch.id == review_id) {
                if matches!(self.active_lens, StageLens::Review { patch_id, .. } if patch_id == review_id) {
                    self.active_lens = StageLens::Review { patch_id: review_id, live_preview: patch.previewing };
                }
            } else {
                let _ = self.open_review.close();
                if matches!(self.active_lens, StageLens::Review { .. }) {
                    self.active_lens = StageLens::Game;
                }
            }
        }
        if let Some(merging_id) = self.merging_patch.patch_id() {
            let still_clean = snapshot.patches.iter().any(|patch| {
                patch.id == merging_id
                    && patch.merge_status == aethereal_bloomery_stage::MergeStatus::Clean
                    && patch.merge_error.is_empty()
            });
            if !still_clean {
                self.merging_patch.clear();
            }
        }
        let prev_stage = self.stage_hub.active_stage.clone();
        let next_stage = snapshot.active_stage.clone();
        let prev_active_running =
            self.active_agent_summary().is_some_and(|a| a.phase == aethereal_bloomery_stage::StageAgentPhase::Running);
        self.stage_hub = snapshot;
        self.reconcile_pending_draft_bind(turn)?;
        let live_boot_sync = !self.is_sandbox()
            && !self.drawer_cache.boot_stage_synced
            && !self.stage_hub.available_profiles.is_empty()
            && self.active_agent.is_main()
            && self.thread.is_empty()
            && !self.state.waits();
        if !next_stage.is_empty() && (next_stage != prev_stage || live_boot_sync) {
            self.drawer_cache.boot_stage_synced = true;
            self.sync_active_agent_for_stage(prev_stage.as_str(), next_stage.as_str(), turn)?;
        }
        self.sync_active_agent_running_state(prev_active_running, turn)?;
        self.refresh_review_view_cache();

        if let OpenAgentStage::Agent(agent_id) = self.open_agent_stage {
            self.query_agent_detail(agent_id, true, turn)?;
        }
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
            DeskToolCall::InspectBloom => {
                self.on_bloom_inspected(answered, turn);
                Ok(())
            }
            DeskToolCall::ImportBloom => self.on_bloom_imported(answered, turn),
            DeskToolCall::ExportBloom => {
                self.on_bloom_exported(answered, turn);
                Ok(())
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
            WindowEvent::FileDropped { path: dropped_path } => self.on_file_dropped(&dropped_path, turn)?,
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

    #[answer]
    fn file_picked(
        &mut self,
        (answered, target): (Answered<PickedFile>, BloomFilePickTarget),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_bloom_file_picked(answered, target, turn)
    }
}

impl Upgrades for Desk {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    #[allow(clippy::too_many_lines, reason = "flat field-by-field Portable<Desk> live-upgrade constructor")]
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
                .unwrap_or_else(|| vec![Str::from_static(VOID_STAGE_ID)]),
            archived_stages: old.form.archived_stages.ok().flatten().unwrap_or_default(),
            deleted_stages: old.form.deleted_stages.ok().flatten().unwrap_or_default(),
            archived_section_open: old.form.archived_section_open.ok().flatten().unwrap_or(false),
            queue_open: old.form.queue_open.ok().flatten().unwrap_or(false),
            drawer_tab: old.form.drawer_tab.ok().flatten().unwrap_or_default(),
            queue_filter: old.form.queue_filter.ok().flatten().unwrap_or_default(),
            workers_section_open: old.form.workers_section_open.ok().flatten().unwrap_or(true),
            patches_section_open: old.form.patches_section_open.ok().flatten().unwrap_or(true),
            drawer_expanded: old.form.drawer_expanded.ok().flatten().unwrap_or(false),
            projects_sidebar_width: old
                .form
                .projects_sidebar_width
                .ok()
                .flatten()
                .unwrap_or(styles::PROJECTS_SIDEBAR_WIDTH_PIXELS)
                .clamp(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, styles::PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS),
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
            step_pending: StepPending::Idle,
            file_branch: old.form.file_branch.ok().flatten().unwrap_or_else(|| Str::from_static("engine/deployed")),
            file_branches: old.form.file_branches.ok().flatten().unwrap_or_default(),
            file_search_query: old.form.file_search_query.ok().flatten().unwrap_or_else(Str::empty),
            file_dir_stack: old.form.file_dir_stack.ok().flatten().unwrap_or_default(),
            file_entries: old.form.file_entries.ok().flatten().unwrap_or_default(),
            file_branch_index: old.form.file_branch_index.ok().flatten().unwrap_or_default(),
            file_index_root: old.form.file_index_root.ok().flatten().unwrap_or_default(),
            file_index_dirs_visited: old.form.file_index_dirs_visited.ok().flatten().unwrap_or(0),
            file_open: old.form.file_open.ok().flatten().unwrap_or_default(),
            file_open_lines: old.form.file_open_lines.ok().flatten().unwrap_or_default(),
            file_markdown_rendered: old.form.file_markdown_rendered.ok().flatten().unwrap_or(true),
            file_status: old.form.file_status.ok().flatten().unwrap_or_else(|| Str::from_static("Ready")),
            effort: old.form.effort.ok().flatten().unwrap_or_default(),
            anchor: old.form.anchor.ok().flatten().unwrap_or_default(),
            open_review: old.form.open_review.ok().flatten().unwrap_or_default(),
            merging_patch: MergingPatch::Idle,
            review_sabi_panel: old.form.review_sabi_panel.ok().flatten().unwrap_or_default(),
            active_lens: old.form.active_lens.ok().flatten().unwrap_or_default(),
            expanded_worker: old.form.expanded_worker.ok().flatten().unwrap_or_default(),
            stage_rect_sync: StageRectSync::Unsynced,
            state,
            now_nanos: old.form.now_nanos.ok().flatten().unwrap_or(0),
            wall_now_secs: old.form.wall_now_secs.ok().flatten().unwrap_or(0),
            tool: old.form.tool.ok().flatten().unwrap_or_default(),
            ink: old.form.ink.ok().flatten().unwrap_or(0),
            strokes: old.form.strokes.ok().flatten().unwrap_or_default(),
            undone_strokes: old.form.undone_strokes.ok().flatten().unwrap_or_default(),
            pen_preview: PenPreview::Idle,
            pins: old.form.pins.ok().flatten().unwrap_or_default(),
            recording: old.form.recording.ok().flatten().unwrap_or_default(),
            recordings: old.form.recordings.ok().flatten().unwrap_or_default(),
            next_recording_id: old.form.next_recording_id.ok().flatten().unwrap_or(1),
            next_pin: old.form.next_pin.ok().flatten().unwrap_or(1),
            sent_attachments: old.form.sent_attachments.ok().flatten().unwrap_or_default(),
            markdown_raw: old.form.markdown_raw.ok().flatten().unwrap_or(true),
            thread,
            draft_doc,
            chat_open: old.form.chat_open.ok().flatten().unwrap_or(true),
            dock_drag: DockDrag::Idle,
            drawer_cache: Ephemeral::default(),
            runtime_sync: Ephemeral::default(),
            xray: Ephemeral::default(),
            void_drawer_pos: old.form.void_drawer_pos.ok().flatten().unwrap_or_default(),
            void_drawer_drag: VoidDrawerDrag::Idle,
            window: old.form.window.ok().flatten().unwrap_or_default(),
            window_mode: old.form.window_mode.ok().flatten().unwrap_or(Mode::Windowed),
            window_focused: old.form.window_focused.ok().flatten().unwrap_or(true),
            id: old.form.id.ok().flatten().unwrap_or_else(|| DeskId(text!("desk"))),
            link: old.form.link.ok().flatten().unwrap_or_default(),
            stage_hub: old.form.stage_hub.ok().flatten().unwrap_or_default(),
            queued_messages: old.form.queued_messages.ok().flatten().unwrap_or_default(),
            next_queued_message_id: old.form.next_queued_message_id.ok().flatten().unwrap_or(1),
            active_agent: old.form.active_agent.ok().flatten().unwrap_or_default(),
            open_agent_stage: old.form.open_agent_stage.ok().flatten().unwrap_or_default(),
            agent_notice: AgentConnectionNotice::Healthy,
            agent_rename: InlineAgentRename::Idle,
            followed_agent_session: FollowedAgentSession::None,
            agent_history_open: old.form.agent_history_open.ok().flatten().unwrap_or(false),
            stage_agent_timeline: old.form.stage_agent_timeline.ok().flatten().unwrap_or_default(),
            selected_profile: old.form.selected_profile.ok().flatten().unwrap_or_else(Str::empty),
            selected_model: old.form.selected_model.ok().flatten().unwrap_or_default(),
            session_capabilities: old.form.session_capabilities.ok().flatten().unwrap_or_default(),
            pending_agent_config: PendingAgentConfig::None,
            history_filter: old.form.history_filter.ok().flatten().unwrap_or_default(),
            history_search: old.form.history_search.ok().flatten().unwrap_or_else(Str::empty),
            draft_agent_tabs: old.form.draft_agent_tabs.ok().flatten().unwrap_or_default(),
            open_agent_tabs: old.form.open_agent_tabs.ok().flatten().unwrap_or_default(),
            project_active_agent: Vec::new(),
            next_draft_agent_id: old.form.next_draft_agent_id.ok().flatten().unwrap_or(1),
            last_used_agent_config: old.form.last_used_agent_config.ok().flatten().unwrap_or_default(),
            pending_draft_bind: old.form.pending_draft_bind.ok().flatten().unwrap_or_default(),
        };
        desk.refresh_file_view_cache();
        desk.refresh_review_view_cache();
        Ok(desk)
    }
}

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Desk);

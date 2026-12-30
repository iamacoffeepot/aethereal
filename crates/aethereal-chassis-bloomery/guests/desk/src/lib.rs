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
mod git;
mod items;
mod layout;
mod live;
pub mod pins;
mod review;
mod sabi_view;
mod sandbox;
mod stage;
mod storage;
mod swarm;
mod upgrade;
mod view;
pub use items::pin_chip_preview;
pub mod viewer;
mod xray;

use aethereal_bloomery_desk_ui::review::ReviewDiffRow;
pub use aethereal_bloomery_desk_ui::{DiffLineKind, code, marks, styles, syntax, tool_group};
use aethereal_bloomery_desk_ui::{canvas, state, thread};
use aethereal_bloomery_views::ListedLink;
pub use aethereal_bloomery_views::{DeskId, DeskRequested, PickPin, Stroke, format_attachment_badge};
pub use bloom::{
    BloomActorItem, BloomCapabilityItem, BloomExportState, BloomFilePickTarget, BloomModalState, BloomPickerState,
};
pub use canvas::{DockAnchor, ToolMode};
pub use desk_state::{
    ActiveAgent, AgentConnectionNotice, ArchiveUndoToast, ComposerDraft, ComposerDraftKey, DraftAgentTab,
    FilesPanelMode, HistoryFilter, LastUsedAgentConfig, OpenAgentStage, OpenAgentTab, OpenFileDiffMode, OpenFileTab,
    OpenFileTabId, OpenSwarmTarget, PendingAgentConfig, PlayModeSavedRails, ProjectOpenFiles, ProjectRenameState,
    ProjectSwarmTabs, SessionCapabilities, SessionModelChoice, SettingsTab, StorageRefreshState,
};
use desk_state::{
    DeskWindow, DockDrag, ExpandedWorker, FileIndexRoot, FollowedAgentSession, InlineAgentRename, MergingPatch,
    OpenFile, OpenReview, PenPreview, PendingDraftBind, ProjectClickTracker, ReviewSabiPanel, StageRectSync,
    StepPending, VoidDrawerDrag, VoidDrawerPos,
};
pub use git::{GitEditorMode, GitHeadOptionItem, GitRemoteCardItem, GitTargetSelection};
pub use items::{
    AgentStageTimelineItem, AgentTabItem, ArchivedProjectItem, AttachmentChipItem, ChatItem, ChatSegmentItem,
    ConfigOptionItem, DrawerTab, EffortLevel, FileEntry, FileLineItem, FileTreeRow, HistoryAgentItem,
    HistoryPopoverItem, ModelSubmenuItem, OpenFileTabItem, PatchItem, ProjectSearchResultRow, ProjectSidebarItem,
    ProjectSubtabItem, QueueFilter, QueuedMessage, QueuedMessageItem, RailSide, RecordedFrame, RecordedSequence,
    RecordingSession, StageLens, ThinkingDot, ToolCallItem, WorkerItem, WorkerStepItem,
};
pub use live::{
    DeskAppend, DeskArtifactRead, DeskHead, DeskLink, DeskModelQuery, DeskPatchFileDiff, DeskQuery, DeskStageMedia,
    DeskToolCall,
};
pub use pins::HeldPin;
pub use sandbox::DeskStageSnapshot;
pub use state::{Activity, DeskState, Placement, Submission, Visibility};
pub use styles::WorkbenchTheme;
pub use thread::{ChatMessage, ChatRole, Moment, Thread};
pub use tool_group::{ActivityPill, ActivitySummary, PillTone, Reported, ToolGroup, ToolStatus};
pub use upgrade::{
    STAGE_UPGRADE_FAILED_PROMPT, StageUpgradeDiagnosticLine, StageUpgradeEntry, StageUpgradeEntryStatus,
    build_stage_port_prompt,
};
pub use view::{
    AgentStageNode, AppStageNode, BloomModalNode, ChatPaneNode, ComposerNode, DeskNode, EmptyWorkspaceCardNode,
    ExportPaneNode, FileStageNode, FilesPaneNode, HistoryStageNode, LensStripNode, ProjectsSidebarNode, QueuePaneNode,
    ReviewDomainCardsNode, ReviewPreviewBarNode, ReviewStageNode, RightPanelNode, SettingsModalNode,
    SettingsStoragePaneNode, SettingsViewersPaneNode, SwarmPaneNode, SwarmStageNode, TitlebarNode,
};
pub use viewer::{HexDumpLineItem, RegisteredViewerRowItem, ViewerDefaultRowItem, ViewerMenuCandidateItem};
use xray::{DeskDescribeEntry, DeskInspectPixel, XrayRuntime};

use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Portability, Tick, Turn, Upgrades, actor, path};
use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvent, ProfileModels};
use aethereal_bloomery_journal::{Advanced, Appended, ArtifactRead, HeadIs, Journal, Ref, Staged};
use aethereal_bloomery_reactor::{Reactors, ViewQueried};
use aethereal_bloomery_stage::{
    PatchFileDiffLoaded, ProbePinReply, ProjectId, StageBus, StageBusCommand, StageHubSnapshot, StageId,
    StageRuntimeFault, StageUpgradeNotice,
};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Bound, Ephemeral};
use aethereal_lattice::controls::LightboxState;
use aethereal_math::Vec2;
use aethereal_render::frame::Frame;
use aethereal_render::inspect::{EntryDescribed, Inspected};
use aethereal_render::pass::Interface;
use aethereal_tools::{Called, Sheets, Tools};
use aethereal_ui::First;
use aethereal_ui::markdown::{Blocks, Document};
use aethereal_ui::prelude::*;
use aethereal_window::{
    Closed, ControlsPlacement, Event as WindowEvent, Mode, ModeSet, PickedFile, ReadControlsPlacement,
    Subscribe as WindowSubscribe, Window, WindowId, Windows,
};
use core::time::Duration;

/// Fast, unobtrusive tooltip hover delay.
const TIP_DELAY_MILLIS: Duration = Duration::from_millis(320);

/// Ephemeral copy confirmation badge state for chat oversized code blocks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum CopiedCodeBlock {
    #[default]
    None,
    Block {
        message_id: u64,
        block_index: u32,
    },
}

#[derive(Debug, Default)]
struct DrawerViewCache {
    file_markdown_blocks: Blocks,
    file_line_items: Vec<FileLineItem>,
    file_search_matches: Vec<items::FileSearchMatchItem>,
    file_search_active_match: usize,
    file_search_invalid_regex: bool,
    file_tree: drawer::FileTreeCache,
    project_search: drawer::ProjectSearchCache,
    file_branch_links: Vec<ListedLink>,
    review_markdown_blocks: Blocks,
    review_attention_rows: Vec<items::ReviewAttentionRow>,
    review_collapsible_rows: Vec<ReviewDiffRow>,
    review_file_diffs: review::ReviewFileDiffCache,
    domain_review: review::DomainReviewState,
    chat_threads: Vec<(ActiveAgent, Thread)>,
    agent_capabilities: Vec<(ActiveAgent, SessionCapabilities)>,
    agent_queued_messages: Vec<(ActiveAgent, Vec<QueuedMessage>)>,
    composer_draft_key: ComposerDraftKey,
    composer_drafts: Vec<(ComposerDraftKey, ComposerDraft)>,
    project_rename: ProjectRenameState,
    project_clicks: ProjectClickTracker,
    archive_undo: ArchiveUndoToast,
    project_open_files: ProjectOpenFiles,
    bloom_modal: BloomModalState,
    bloom_export: BloomExportState,
    bloom_picker: BloomPickerState,
    git_editor: git::GitRemoteEditor,
    expanded_code_blocks: Vec<(u64, u32)>,
    copied_code_block: CopiedCodeBlock,
    swarm: swarm::SwarmWorkbenchState,
    stage_upgrades: upgrade::StageUpgradeWorkbench,
    boot_stage_synced: bool,
    open_app_tabs: Vec<ProjectId>,
    known_playable_stages: Vec<ProjectId>,
}

/// Ephemeral in-flight guard that coalesces bursts of `Journal::Advanced` notifications into at most one
/// concurrent `GenesisView` query so heavy tool/build bursts do not flood synchronous view runners.
/// Live ACP model-catalog discovery state for one provider profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelProbeStatus {
    /// Live `QueryProfileModels` RPC is currently in flight to `AcpSessions`.
    Loading,
    /// Waiting for a live `SessionConnected` stream event (e.g. standalone UI bench without `AcpSessions`).
    AwaitingStream,
    /// Provider reported auth-required or unavailable; stop spinning and show `"Default"`.
    Unavailable,
}

#[derive(Debug, Default)]
struct RuntimeSync {
    genesis_in_flight: bool,
    genesis_dirty: bool,
    model_probes: Vec<(Str, ModelProbeStatus)>,
}

/// Bloomery Studio v5 workbench actor.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.desk")]
#[upgrade(now, after = "Self::after_upgrade")]
#[allow(clippy::struct_excessive_bools, reason = "independent workspace toggle flags on the Desk actor")]
pub struct Desk {
    #[upgrade(required)]
    pub ui: Screen,
    pub theme: WorkbenchTheme,
    pub rail_side: RailSide,
    #[upgrade(default = true)]
    pub projects_sidebar_open: bool,
    #[upgrade(reset = PlayModeSavedRails::Inactive)]
    pub play_mode_saved_rails: PlayModeSavedRails,
    #[upgrade(default = vec![StageId::Void])]
    expanded_projects: Vec<StageId>,
    pub archived_stages: Vec<ProjectId>,
    pub deleted_stages: Vec<ProjectId>,
    archived_section_open: bool,
    pub queue_open: bool,
    pub drawer_tab: DrawerTab,
    pub queue_filter: QueueFilter,
    #[upgrade(default = true)]
    workers_section_open: bool,
    #[upgrade(default = true)]
    patches_section_open: bool,
    pub drawer_expanded: bool,
    #[upgrade(
        default = styles::PROJECTS_SIDEBAR_WIDTH_PIXELS,
        map = |w| w.clamp(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, styles::PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS),
    )]
    projects_sidebar_width: f32,
    #[upgrade(default = styles::QUEUE_PANE_WIDTH_PIXELS, map = |w| w.max(260.0))]
    drawer_width: f32,
    #[upgrade(default = styles::SIDEBAR_WIDTH_PIXELS, map = |w| w.max(styles::SIDEBAR_WIDTH_PIXELS))]
    sidebar_width: f32,
    #[upgrade(default = 100)]
    pub ui_scale_percent: u16,
    collapsed_review_files: Vec<Str>,
    #[upgrade(reset = StepPending::Idle)]
    step_pending: StepPending,
    #[upgrade(default = Str::from_static("engine/deployed"))]
    file_branch: Str,
    file_branches: Vec<(Str, Ref<Tree>)>,
    #[upgrade(default = FilesPanelMode::Tree)]
    pub files_panel_mode: FilesPanelMode,
    file_search_query: Str,
    #[upgrade(default = false)]
    file_search_regex: bool,
    #[upgrade(default = Str::empty())]
    project_search_query: Str,
    #[upgrade(default = false)]
    project_search_regex: bool,
    file_dir_stack: Vec<(Str, Ref<Tree>)>,
    file_entries: Vec<FileEntry>,
    file_branch_index: Vec<FileEntry>,
    file_index_root: FileIndexRoot,
    file_index_dirs_visited: u32,
    file_open: OpenFile,
    file_open_lines: Vec<Str>,
    #[upgrade(default = true)]
    file_markdown_rendered: bool,
    #[upgrade(default = Str::from_static("Ready"))]
    file_status: Str,
    pub effort: EffortLevel,
    pub anchor: DockAnchor,
    open_review: OpenReview,
    #[upgrade(reset = MergingPatch::Idle)]
    merging_patch: MergingPatch,
    pub review_sabi_panel: ReviewSabiPanel,
    #[upgrade(reset = StageLens::Empty)]
    pub active_lens: StageLens,
    expanded_worker: ExpandedWorker,
    #[upgrade(reset = StageRectSync::Unsynced)]
    stage_rect_sync: StageRectSync,
    #[upgrade(reset = true)]
    backdrop_visible: bool,
    pub state: DeskState,
    pub now_nanos: u64,
    wall_now_secs: u64,
    pub tool: ToolMode,
    ink: u8,
    strokes: Vec<Stroke>,
    undone_strokes: Vec<Stroke>,
    #[upgrade(reset = PenPreview::Idle)]
    pen_preview: PenPreview,
    pub pins: Vec<HeldPin>,
    pub recording: RecordingSession,
    recordings: Vec<RecordedSequence>,
    #[upgrade(default = 1)]
    next_recording_id: u64,
    #[upgrade(default = 1)]
    next_pin: u32,
    pub sent_attachments: Str,
    #[upgrade(default = true)]
    markdown_raw: bool,
    pub thread: Thread,
    #[upgrade(default = Document::new(state.draft()))]
    draft_doc: Document,
    #[upgrade(default = true)]
    chat_open: bool,
    #[upgrade(reset = DockDrag::Idle)]
    dock_drag: DockDrag,
    #[upgrade(reset)]
    drawer_cache: Ephemeral<DrawerViewCache>,
    #[upgrade(reset)]
    runtime_sync: Ephemeral<RuntimeSync>,
    #[upgrade(reset)]
    xray: Ephemeral<XrayRuntime>,
    void_drawer_pos: VoidDrawerPos,
    #[upgrade(reset = VoidDrawerDrag::Idle)]
    void_drawer_drag: VoidDrawerDrag,
    window: DeskWindow,
    #[upgrade(default = Mode::Windowed)]
    window_mode: Mode,
    #[upgrade(default = true)]
    window_focused: bool,
    #[upgrade(default = ControlsPlacement::Right)]
    window_controls: ControlsPlacement,
    #[upgrade(default = DeskId(text!("desk")))]
    pub id: DeskId,
    link: DeskLink,
    pub stage_hub: StageHubSnapshot,
    pub queued_messages: Vec<QueuedMessage>,
    #[upgrade(default = 1)]
    next_queued_message_id: u64,
    pub active_agent: ActiveAgent,
    pub open_agent_stage: OpenAgentStage,
    #[upgrade(reset = AgentConnectionNotice::Healthy)]
    pub agent_notice: AgentConnectionNotice,
    #[upgrade(reset = InlineAgentRename::Idle)]
    pub agent_rename: InlineAgentRename,
    #[upgrade(reset = FollowedAgentSession::None)]
    pub followed_agent_session: FollowedAgentSession,
    pub agent_history_open: bool,
    pub stage_agent_timeline: Vec<AgentStageTimelineItem>,
    pub selected_profile: Str,
    pub selected_model: SessionModelChoice,
    pub session_capabilities: SessionCapabilities,
    #[upgrade(default = Vec::new())]
    provider_model_catalog: Vec<(Str, Vec<Str>)>,
    #[upgrade(reset = PendingAgentConfig::None)]
    pub pending_agent_config: PendingAgentConfig,
    pub history_filter: HistoryFilter,
    pub history_search: Str,
    pub draft_agent_tabs: Vec<DraftAgentTab>,
    pub open_agent_tabs: Vec<OpenAgentTab>,
    #[upgrade(reset)]
    project_active_agent: Vec<(StageId, ActiveAgent)>,
    #[upgrade(default = 1)]
    next_draft_agent_id: u64,
    pub last_used_agent_config: LastUsedAgentConfig,
    pending_draft_bind: PendingDraftBind,
    #[upgrade(reset)]
    pub review_lightbox: LightboxState,
    #[upgrade(reset = false)]
    pub settings_open: bool,
    #[upgrade(reset = SettingsTab::Appearance)]
    pub settings_tab: SettingsTab,
    #[upgrade(reset)]
    pub storage_refresh: StorageRefreshState,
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
    pub const fn file_search_regex_enabled(&self) -> bool {
        self.file_search_regex
    }

    #[must_use]
    pub const fn files_panel_mode(&self) -> FilesPanelMode {
        self.files_panel_mode
    }

    #[must_use]
    pub fn project_search_query(&self) -> &str {
        self.project_search_query.as_str()
    }

    #[must_use]
    pub const fn project_search_regex_enabled(&self) -> bool {
        self.project_search_regex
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
    pub fn archived_stages(&self) -> &[ProjectId] {
        &self.archived_stages
    }

    /// Stage ids soft-deleted from the archived list (kept on disk/journal and recoverable via `/restore-project`).
    #[must_use]
    pub fn deleted_stages(&self) -> &[ProjectId] {
        &self.deleted_stages
    }

    /// Whether the centered Studio Settings modal (`Appearance | Agents | Git Remotes`) is open.
    #[must_use]
    pub const fn settings_modal_open(&self) -> bool {
        self.settings_open
    }

    /// Active tab inside the centered Studio Settings modal.
    #[must_use]
    pub const fn settings_tab(&self) -> SettingsTab {
        self.settings_tab
    }

    /// Whether the Settings modal is showing the `Appearance` tab.
    #[must_use]
    pub const fn is_settings_tab_appearance(&self) -> bool {
        matches!(self.settings_tab, SettingsTab::Appearance)
    }

    /// Whether the Settings modal is showing the `Agents` tab.
    #[must_use]
    pub const fn is_settings_tab_agents(&self) -> bool {
        matches!(self.settings_tab, SettingsTab::Agents)
    }

    /// Whether the Settings modal is showing the `Git Remotes` tab.
    #[must_use]
    pub const fn is_settings_tab_git_remotes(&self) -> bool {
        matches!(self.settings_tab, SettingsTab::GitRemotes)
    }

    /// Logical width of the centered Settings modal, clamped cleanly to fit narrower or scaled viewports.
    #[must_use]
    pub fn settings_modal_width_pixels(&self) -> f32 {
        let max_width = (self.viewport_width_pixels() - 48.0).max(460.0);
        styles::SETTINGS_MODAL_WIDTH_PIXELS.min(max_width)
    }

    /// Logical height of the centered Settings modal, clamped cleanly to fit shorter or scaled viewports.
    #[must_use]
    pub fn settings_modal_height_pixels(&self) -> f32 {
        let max_height = (self.viewport_height_pixels() - 48.0).max(360.0);
        styles::SETTINGS_MODAL_HEIGHT_PIXELS.min(max_height)
    }

    /// Whether idle agent hibernation is set to 30 minutes (`1800` seconds).
    #[must_use]
    pub fn is_hibernation_30m(&self) -> bool {
        self.stage_hub.runtime_settings.idle_hibernation
            == aethereal_bloomery_stage::StageHibernationPolicy::AfterSeconds(1800)
    }

    /// Whether idle agent hibernation is set to 1 hour (`3600` seconds).
    #[must_use]
    pub fn is_hibernation_1h(&self) -> bool {
        self.stage_hub.runtime_settings.idle_hibernation
            == aethereal_bloomery_stage::StageHibernationPolicy::AfterSeconds(3600)
    }

    /// Toggles the centered Studio Settings modal from the titlebar gear icon.
    pub fn toggle_settings_modal_impl(&mut self) {
        if self.settings_open {
            self.close_settings_modal_impl();
        } else {
            self.close_popovers();
            self.settings_open = true;
            self.settings_tab = SettingsTab::Appearance;
            self.drawer_cache.git_editor.reset_to_list();
            self.settle_focus();
        }
    }

    /// Closes the centered Studio Settings modal and resets any open Git remote form.
    pub fn close_settings_modal_impl(&mut self) {
        self.settings_open = false;
        self.drawer_cache.git_editor.reset_to_list();
        self.settle_focus();
    }

    /// Whether the Studio Settings modal (`Theme`, `UI Scale`, `Dock Side`, etc.) is open.
    #[must_use]
    pub const fn prefs_menu_open(&self) -> bool {
        self.settings_open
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
                if self.review_lightbox.is_open() {
                    self.review_lightbox.close();
                    self.settle_focus();
                } else if self.settings_open {
                    self.close_settings_modal_impl();
                } else if self.bloom_modal_open() {
                    self.dismiss_bloom_modal();
                    self.settle_focus();
                } else if self.tool.captures() {
                    self.cancel_active_tool();
                } else if self.is_renaming_agent() {
                    self.agent_rename.cancel();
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
    /// Rebuilds ephemeral file and review view caches after live-upgrade state takeover.
    fn after_upgrade(&mut self) {
        self.refresh_file_view_cache();
        self.refresh_review_view_cache();
    }

    /// Toggles true full-bleed `F1` Play Mode (collapsing and restoring both sidebars) or dismisses popovers/tools.
    fn toggle_desk_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pen_preview.clear();
        if self.settings_open {
            self.close_settings_modal_impl();
        } else if self.any_popover_open() {
            self.close_popovers();
            self.settle_focus();
        } else if self.tool.captures() {
            self.cancel_active_tool();
        } else {
            self.toggle_true_play_mode(turn)?;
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
            active_stage: StageId::Void,
            stages: vec![aethereal_bloomery_stage::void_stage_state(true)],
            ..StageHubSnapshot::default()
        };
        let theme = WorkbenchTheme::default();
        let mut desk = Self {
            ui,
            theme,
            rail_side: RailSide::default(),
            projects_sidebar_open: true,
            play_mode_saved_rails: PlayModeSavedRails::Inactive,
            expanded_projects: vec![StageId::Void],
            archived_stages: Vec::new(),
            deleted_stages: Vec::new(),
            archived_section_open: false,
            queue_open: false,
            drawer_tab: DrawerTab::Chat,
            queue_filter: QueueFilter::CurrentProject,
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
            files_panel_mode: FilesPanelMode::Tree,
            file_search_query: Str::empty(),
            file_search_regex: false,
            project_search_query: Str::empty(),
            project_search_regex: false,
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
            active_lens: StageLens::Empty,
            expanded_worker: ExpandedWorker::None,
            stage_rect_sync: StageRectSync::Unsynced,
            backdrop_visible: true,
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
            window_controls: ControlsPlacement::Right,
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
            provider_model_catalog: Vec::new(),
            pending_agent_config: PendingAgentConfig::None,
            history_filter: HistoryFilter::All,
            history_search: Str::empty(),
            draft_agent_tabs: Vec::new(),
            open_agent_tabs: Vec::new(),
            project_active_agent: Vec::new(),
            next_draft_agent_id: 1,
            last_used_agent_config: LastUsedAgentConfig::default(),
            pending_draft_bind: PendingDraftBind::None,
            review_lightbox: LightboxState::default(),
            settings_open: false,
            settings_tab: SettingsTab::Appearance,
            storage_refresh: StorageRefreshState::Idle,
        };
        let initial_rect = desk.computed_stage_rect();
        desk.stage_rect_sync = StageRectSync::from_rect(initial_rect);
        desk.focus_line();
        turn.to(path::<Windows>(())).ask_bare(&ReadControlsPlacement)?;
        if desk.is_sandbox() {
            desk.connect_sandbox(&config.name, turn)?;
        } else {
            if let DeskWindow::Main(window_id) = window {
                turn.to(path::<Window>(window_id)).send(&WindowSubscribe)?;
            }
            Self::connect_runtime(&desk.id, initial_rect, theme.is_dark(), turn)?;
            desk.runtime_sync.genesis_in_flight = true;
            desk.runtime_sync.model_probes.push((Str::from_static("agy"), ModelProbeStatus::Loading));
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
            let still_same = self.stage_hub.active_stage == StageId::Project(*stage) && paused;
            if still_same {
                let active = StageId::Project(*stage);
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
    fn stage_snapshot_read(&mut self, (answered, _): (Answered<StageHubSnapshot>, DeskStageSnapshot)) {
        self.on_sandbox_stage_snapshot(answered);
    }

    #[answer]
    fn viewer_pin_probed(&mut self, (answered, ctx): (Answered<ProbePinReply>, viewer::DeskViewerPinProbe)) {
        self.on_viewer_pin_probed(answered, ctx);
    }

    #[answer]
    fn patch_file_diff_loaded(
        &mut self,
        (answered, ctx): (Answered<PatchFileDiffLoaded>, DeskPatchFileDiff),
        turn: &mut Turn<'_, Self>,
    ) {
        self.on_patch_file_diff_loaded(answered, ctx, turn);
    }

    #[tell]
    fn stage_runtime_fault(&mut self, fault: StageRuntimeFault, turn: &mut Turn<'_, Self>) {
        let now_seconds = turn.wall_time().millis() / 1000;
        let reason = text!("{}: {}", fault.source, fault.detail);
        self.agent_notice = AgentConnectionNotice::Detached { reason };
        self.thread.notice(text!("**Runtime fault (`{}`):** {}", fault.source, fault.detail), now_seconds);
        if self.is_waiting() {
            self.end_turn(Str::empty(), now_seconds);
        }
    }

    #[tell]
    fn stage_upgrade_notice(&mut self, notice: StageUpgradeNotice, _: &mut Turn<'_, Self>) {
        self.apply_stage_upgrade_notice(notice);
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
                self.review_lightbox.close();
                self.drawer_cache.review_file_diffs.clear();
                self.drawer_cache.domain_review.reset_for_patch();
                self.review_sabi_panel.close();
                if matches!(self.active_lens, StageLens::Review { .. }) {
                    self.active_lens = self.fallback_lens_after_close();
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
        let prev_storage_loaded = self.stage_hub.storage.loaded;
        let prev_stage = self.stage_hub.active_stage;
        let next_stage = snapshot.active_stage;
        let prev_active_phase = self.active_agent_summary().map(|a| a.phase);
        let prev_git_commit = self.active_git_remote().and_then(|remote| remote.last_bloomery_commit);
        for state in &snapshot.stages {
            if let Some(project) = state.id.project() {
                self.drawer_cache.stage_upgrades.clear_porting(project);
            }
        }
        self.apply_project_roster(&snapshot.project_roster);
        self.stage_hub = snapshot;
        self.reconcile_playable_app_tabs(prev_stage, turn)?;
        let next_git_pull = self.active_git_remote().filter(|remote| {
            remote.last_direction == Some(aethereal_bloomery_stage::GitSyncDirection::Pull)
                && remote.last_bloomery_commit != prev_git_commit
        });
        if !self.is_sandbox() && next_git_pull.is_some() {
            self.request_file_browser_root(turn)?;
        }
        self.reconcile_pending_draft_bind(turn)?;
        let live_boot_sync = !self.is_sandbox()
            && !self.drawer_cache.boot_stage_synced
            && !self.stage_hub.available_profiles.is_empty()
            && self.active_agent.is_main()
            && self.thread.is_empty()
            && !self.state.waits();
        if !self.is_sandbox() && !self.stage_hub.available_profiles.is_empty() {
            let active_profile = self.effective_profile_name();
            self.ensure_profile_models_queried(active_profile.as_str(), turn)?;
        }
        if next_stage != prev_stage || live_boot_sync {
            self.drawer_cache.boot_stage_synced = true;
            self.sync_active_agent_for_stage(prev_stage, next_stage, turn)?;
        }
        self.sync_active_agent_running_state(prev_active_phase, turn)?;
        self.refresh_review_view_cache();
        if self.open_review.patch_id().is_some() {
            self.request_open_review_images(turn);
            self.auto_load_open_review_diffs(turn)?;
        }
        self.reconcile_storage_refresh(prev_storage_loaded);
        self.on_swarm_stage_synced(turn);

        if let OpenAgentStage::Agent(agent_id) = self.open_agent_stage {
            self.query_agent_detail(agent_id, true, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) {
        turn.close();
    }

    #[tell]
    fn journal_advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_journal_advanced(turn)
    }

    #[tell]
    fn stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) {
        self.on_stream_event(event, turn);
    }

    #[answer]
    fn profile_models_queried(&mut self, (answered, query): (Answered<ProfileModels>, DeskModelQuery)) {
        self.on_profile_models_queried(answered, &query);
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
    fn tools_sheets(&mut self, sheets: Sheets) {
        self.on_tools_sheets(&sheets);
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
            DeskToolCall::ListLinks => {
                self.on_branch_links_listed(answered, turn);
                Ok(())
            }
            DeskToolCall::SyncLink | DeskToolCall::ToggleLinkFollow => self.on_branch_link_mutated(answered, turn),
            DeskToolCall::DiffBranch => {
                self.on_branch_diff_loaded(answered, turn);
                Ok(())
            }
            DeskToolCall::SearchTree { generation } => {
                self.on_project_search_completed(generation, answered, turn);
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
    fn artifact_read(
        &mut self,
        (answered, reading): (Answered<ArtifactRead>, DeskArtifactRead),
        turn: &mut Turn<'_, Self>,
    ) {
        self.on_artifact_read(answered, reading, turn);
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
    fn window_mode_set(&mut self, _: Answered<ModeSet>) {}

    #[answer]
    fn window_closed(&mut self, _: Answered<Closed>) {}

    #[answer]
    fn window_controls_read(&mut self, answered: Answered<ControlsPlacement>) {
        if let Answered::Yes(placement) = answered {
            self.window_controls = placement;
        }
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

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Desk);

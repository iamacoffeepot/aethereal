//! [`Desk`]: Bloomery Studio v5 workbench. Pinned on `Screens` at `PinLayer::Top`, Direct Mode coordinates a
//! decluttered Studio Sidebar (`368px` Chat Rail with 42px Rail Header placing `[Q]` on the far right seam, single-row
//! 36px Simulation Stage Deck, virtualized Markdown chat thread, Queued Next interrupt/send rows, and flush embedded
//! composer with Model/Effort chip) plus an outward-expanding `320px` Worker & Patch Queue Pane and full-width Stage
//! Well Code Review (`Diff | Live Preview`), while Void renders a pure draggable
//! floating card over the live themed GPU Sumi/Washi Void with a quiet top-right Studio capsule.

#![forbid(unsafe_code)]

mod agent_config;
mod agents;
mod audio;
mod colony;
mod composer;
mod daemons;
mod desk_state;
mod diff;
mod drawer;
mod environment;
mod events;
mod git;
mod inbox;
mod items;
mod layout;
mod live;
mod outgoing;
mod panel;
pub mod pins;
mod review;
mod sabi_view;
mod stage;
mod storage;
mod upgrade;
mod view;
pub use items::pin_chip_preview;
pub mod viewer;
mod xray;

pub use aethereal_bloomery_desk_ui::{DiffLineKind, code, marks, styles, syntax, tool_group};
use aethereal_bloomery_desk_ui::{canvas, state, thread};
use aethereal_bloomery_views::ListedLink;
pub use aethereal_bloomery_views::{DeskId, DeskRequested, PickPin, Stroke, format_attachment_badge};
pub use audio::{
    AUDIO_PREFS_FORMAT_VERSION, AUDIO_PREFS_PATH, AudioDeviceRowItem, AudioPrefsDocument, AudioPrefsLoadPhase,
    AudioPrefsWritePhase, AudioWatchPhase, DeskAudioState, ReadingAudioPrefs, WritingAudioPrefs, decode_audio_prefs,
    encode_audio_prefs,
};
pub use canvas::{DockAnchor, ToolMode};
pub use colony::{
    AgentCode, AgentLifecycleState, AttentionLevel, CodeSourceState, ColonyCommand, ColonyMoveTargetItem, ColonyNodeId,
    ColonySettings, ColonyTreeChildItem, CompactionThreshold, EphemeralAutoArchive, IdleCacheTtl, MoveOutcome,
};
pub use composer::BUILTIN_SLASH_COMMANDS;
pub use daemons::{
    DaemonControlPhase, DaemonNotice, DaemonRecord, DaemonRowItem, DaemonsAvailability, DaemonsControlBinding,
    DaemonsState, DaemonsWatchPhase, DeskDaemonsList, DeskRestartingDaemon, DeskStoppingDaemon, GrantDaemonsControl,
    ListSyncPhase, format_restart_refused, format_start_refused, format_stop_refused,
};
pub use desk_state::{
    ActiveAgent, AgentConnectionNotice, ComposerDraft, ComposerDraftKey, DraftAgentTab, FilesPanelMode, HistoryFilter,
    LastUsedAgentConfig, MarkupBufferKey, MarkupHistoryEntry, MarkupSurfaceKey, MarkupUndoEntry, OpenAgentStage,
    OpenFileDiffMode, OpenFileTab, OpenFileTabId, PendingAgentConfig, PlayModeSavedRails, ProjectOpenFiles,
    ProjectRenameState, SessionCapabilities, SessionModelChoice, SettingsTab, StageMarkup,
};
use desk_state::{
    DeskWindow, DockDrag, FileIndexRoot, FollowedAgentSession, InlineAgentRename, OpenFile, PenPreview,
    PendingDraftBind, ProjectClickTracker, StageRectSync, StepPending,
};
pub use environment::{DeskStageSnapshot, DeskViewerSnapshot};
pub use git::{GitEditorMode, GitHeadOptionItem, GitRemoteCardItem, GitTargetSelection};
pub use inbox::{InboxAlertItem, InboxEntry, InboxEntryKind, InboxReturnBar};
pub use items::{
    ArchivedProjectItem, AttachmentChipItem, ChatItem, ChatSegmentItem, DrawerTab, EffortLevel, FileEntry,
    FileLineItem, FileTreeRow, HistoryPopoverItem, ModelSubmenuItem, OpenFileTabItem, PatchItem,
    ProjectSearchResultRow, ProjectSidebarItem, QueueFilter, QueuedMessage, QueuedMessageItem, RailSide, RecordedFrame,
    RecordedSequence, RecordingSession, StageLens, ThinkingDot, ToolCallItem,
};
pub use live::{DeskAppend, DeskArtifactRead, DeskLink, DeskModelQuery, DeskQuery, DeskStageMedia, DeskToolCall};
pub use pins::HeldPin;
pub use review::ReviewWorkbenchState;
pub use state::{Activity, DeskState, Placement, Visibility};
pub use storage::{
    BlobCategory, BlobCategoryStat, JournalStorageStats, ReadingStorageJournalStats, StatingStorageUsage,
    StorageLocationKind, StorageLocationStat, StorageLocationStatus, StorageRefreshPhase, StorageSnapshot,
    StorageState, StorageTelemetry, build_storage_snapshot, classify_blob_category, summarize_blob_categories,
};
pub use styles::WorkbenchTheme;
pub use thread::{ChatMessage, ChatPatchRef, ChatRole, MessageSource, Moment, Thread};
pub use tool_group::{ActivityPill, ActivitySummary, PillTone, Reported, ToolGroup, ToolStatus};
pub use upgrade::{
    STAGE_UPGRADE_FAILED_PROMPT, StageUpgradeDiagnosticLine, StageUpgradeEntry, StageUpgradeEntryStatus,
    build_stage_port_prompt,
};
pub use view::{
    AppStageNode, ChatPaneNode, ComposerNode, DeskNode, FileStageNode, FilesPaneNode, InboxPaneNode, InboxStageNode,
    LensStripNode, ProjectsSidebarNode, RightPanelNode, SettingsAudioPaneNode, SettingsDaemonsPaneNode,
    SettingsModalNode, SettingsStoragePaneNode, SettingsViewersPaneNode, TitlebarNode,
};
pub use viewer::{HexDumpLineItem, RegisteredViewerRowItem, ViewerDefaultRowItem, ViewerMenuCandidateItem};
use xray::{DeskDescribeEntry, DeskInspectPixel, XrayRuntime};

use crate::live::DeskWatch;
use aethereal_acp::{Acp, AcpProfiles, ProfileList};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, JobId, Portability, Sleep, Slept, Tick, Turn, Upgrades, actor, path,
};
use aethereal_audio::{Audio, AudioSettingsSnapshot};
use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvent, ProfileModels};
pub use aethereal_bloomery_agent::{ColonyBinding, GrantColony};
use aethereal_bloomery_agent::{ColonySnapshot, ColonyToolResult};
use aethereal_bloomery_git::{GitActivitySnapshot, GitBridge};
use aethereal_bloomery_journal::{Advanced, Appended, ArtifactRead, Journal, Ref, Staged, StatsRead};
use aethereal_bloomery_reactor::{Reactors, ViewAvailable, ViewQueried, ViewUpdated, ViewWatched};
use aethereal_bloomery_stage::{
    ColonyPanelEvent, ColonyPanelProtocol, HistoryPanelEvent, HistoryPanelProtocol, ProbePinReply, ProjectId,
    ReviewActivitySnapshot, ReviewQueue, StageBus, StageBusCommand, StageHubSnapshot, StageId, StageRuntimeFault,
    StageUpgradeNotice, ViewerSnapshot, Viewers,
};
use aethereal_bloomery_tree::Tree;
use aethereal_daemons::{DaemonEvent, DaemonList, Daemons, DaemonsQuery, RestartResult, StopResult};
use aethereal_data::{Bound, Ephemeral};
use aethereal_files::{FileRead, FileWritten, Files, UsageStat};
use aethereal_math::Vec2;
use aethereal_render::frame::Frame;
use aethereal_render::inspect::{EntryDescribed, Inspected};
use aethereal_render::pass::Interface;
use aethereal_tools::{Called, Sheets, Tools};
use aethereal_ui::First;
use aethereal_ui::markdown::{Blocks, Document};
use aethereal_ui::prelude::*;
use aethereal_window::{
    Closed, ControlsPlacement, Event as WindowEvent, Mode, ModeSet, ReadControlsPlacement,
    Subscribe as WindowSubscribe, Window, Windows,
};
use core::time::Duration;

/// Fast, unobtrusive tooltip hover delay.
const TIP_DELAY_MILLIS: Duration = Duration::from_millis(320);
/// Low-frequency idle chat timestamp refresh interval (10 seconds), matching `format_time_ago`'s `"just now"` to
/// `"10s ago"` boundary without subscribing to per-frame `Tick`s while idle.
const CHAT_CLOCK_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

/// Coalescing state for [`Desk`]'s low-frequency idle chat timestamp [`Sleep`] timer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ChatClockTimer {
    /// No idle timestamp refresh timer is currently scheduled.
    #[default]
    Idle,
    /// One coalesced [`Sleep`] timer is currently in flight for `generation`.
    Armed { generation: u64, job_id: JobId },
}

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
    active_thread_sync: agents::ThreadSyncState,
    chat_threads: Vec<(ActiveAgent, agents::CachedAgentThread)>,
    agent_capabilities: Vec<(ActiveAgent, SessionCapabilities)>,
    agent_queued_messages: Vec<(ActiveAgent, Vec<QueuedMessage>)>,
    composer_draft_key: ComposerDraftKey,
    composer_drafts: Vec<(ComposerDraftKey, ComposerDraft)>,
    markup_buffer_key: MarkupBufferKey,
    markup_buffers: Vec<(MarkupBufferKey, StageMarkup)>,
    markup_history: Vec<MarkupHistoryEntry>,
    markup_undone: Vec<MarkupUndoEntry>,
    pending_open_file: Option<(Str, Str)>,
    project_rename: ProjectRenameState,
    project_clicks: ProjectClickTracker,
    project_open_files: ProjectOpenFiles,
    git_editor: git::GitRemoteEditor,
    git_state: git::GitWorkbenchState,
    pub review: review::ReviewWorkbenchState,
    expanded_code_blocks: Vec<(u64, u32)>,
    copied_code_block: CopiedCodeBlock,
    file_diff: diff::FileDiffState,
    stage_upgrades: upgrade::StageUpgradeWorkbench,
    boot_stage_synced: bool,
    open_app_tabs: Vec<ProjectId>,
    known_playable_stages: Vec<ProjectId>,
    pub colony: colony::ColonyWorkbenchState,
    pub inbox: inbox::InboxWorkbenchState,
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
    chat_clock_timer: ChatClockTimer,
    next_chat_clock_generation: u64,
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
    #[upgrade(default = Vec::new())]
    expanded_projects: Vec<StageId>,
    pub archived_stages: Vec<ProjectId>,
    pub deleted_stages: Vec<ProjectId>,
    archived_section_open: bool,
    pub queue_open: bool,
    pub drawer_tab: DrawerTab,
    pub queue_filter: QueueFilter,
    #[upgrade(default = true)]
    patches_section_open: bool,
    #[upgrade(
        default = styles::PROJECTS_SIDEBAR_WIDTH_PIXELS,
        map = |w| w.clamp(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, styles::PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS),
    )]
    projects_sidebar_width: f32,
    #[upgrade(default = styles::SIDEBAR_WIDTH_PIXELS, map = |w| w.max(styles::SIDEBAR_WIDTH_PIXELS))]
    sidebar_width: f32,
    #[upgrade(default = 100)]
    pub ui_scale_percent: u16,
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
    #[upgrade(reset = StageLens::Empty)]
    pub active_lens: StageLens,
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
    window: DeskWindow,
    #[upgrade(default = Mode::Windowed)]
    window_mode: Mode,
    #[upgrade(default = true)]
    window_focused: bool,
    #[upgrade(default = ControlsPlacement::Right)]
    window_controls: ControlsPlacement,
    #[upgrade(default = DeskId(text!("desk")))]
    pub id: DeskId,
    #[portable]
    #[upgrade(required, map = DeskLink::carried)]
    link: DeskLink,
    pub stage_hub: StageHubSnapshot,
    pub viewer: ViewerSnapshot,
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
    pub selected_profile: Str,
    pub selected_model: SessionModelChoice,
    pub session_capabilities: SessionCapabilities,
    #[upgrade(default = Vec::new())]
    provider_model_catalog: Vec<(Str, Vec<Str>)>,
    #[upgrade(reset = PendingAgentConfig::None)]
    pub pending_agent_config: PendingAgentConfig,
    pub history_search: Str,
    pub draft_agent_tabs: Vec<DraftAgentTab>,
    #[upgrade(reset)]
    project_active_agent: Vec<(StageId, ActiveAgent)>,
    #[upgrade(default = 1)]
    next_draft_agent_id: u64,
    pub last_used_agent_config: LastUsedAgentConfig,
    pending_draft_bind: PendingDraftBind,
    #[upgrade(reset = false)]
    pub settings_open: bool,
    #[upgrade(reset = SettingsTab::Appearance)]
    pub settings_tab: SettingsTab,
    #[upgrade(reset)]
    pub storage: StorageState,
    #[upgrade(default = DaemonsControlBinding::ReadOnly)]
    daemons_control: DaemonsControlBinding,
    #[upgrade(default = ColonyBinding::Unbound)]
    colony_binding: ColonyBinding,
    panel_slots: panel::PanelSlots,
    #[upgrade(reset)]
    pub daemons: DaemonsState,
    #[upgrade(reset)]
    pub audio: DeskAudioState,
}

#[aethereal_ui::events]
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
    pub const fn project_search_regex_enabled(&self) -> bool {
        self.project_search_regex
    }

    #[must_use]
    pub fn draft_agent_tabs(&self) -> &[DraftAgentTab] {
        &self.draft_agent_tabs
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
        self.drawer_cache.review.runtime_settings.idle_hibernation
            == aethereal_bloomery_stage::StageHibernationPolicy::AfterSeconds(1800)
    }

    /// Whether idle agent hibernation is set to 1 hour (`3600` seconds).
    #[must_use]
    pub fn is_hibernation_1h(&self) -> bool {
        self.drawer_cache.review.runtime_settings.idle_hibernation
            == aethereal_bloomery_stage::StageHibernationPolicy::AfterSeconds(3600)
    }

    /// Toggles the centered Studio Settings modal from the titlebar gear icon.
    pub fn toggle_settings_modal(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.settings_open {
            self.close_settings_modal(turn)?;
        } else {
            self.close_popovers();
            self.settings_open = true;
            self.settings_tab = SettingsTab::Appearance;
            self.drawer_cache.git_editor.reset_to_list();
            self.open_daemons_subscription(turn)?;
            self.settle_focus();
        }

        Ok(())
    }

    /// Closes the centered Studio Settings modal, unsubscribing from `Daemons`, and resets any open Git remote form.
    pub fn close_settings_modal(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.settings_open = false;
        self.drawer_cache.git_editor.reset_to_list();
        self.close_daemons_subscription(turn)?;
        self.close_audio_subscription(turn)?;
        self.settle_focus();

        Ok(())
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

    /// Whether full-bleed Play Mode (`Play` / `F1`) is explicitly active (distinct from collapsing rails independently).
    #[must_use]
    pub fn strokes(&self) -> &[Stroke] {
        &self.strokes
    }

    pub const fn is_play_mode_active(&self) -> bool {
        matches!(self.play_mode_saved_rails, PlayModeSavedRails::Saved { .. })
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

    /// Current reactive review, agent roster, build activity, and ACP profile state owned by [`Desk`].
    #[must_use]
    pub fn review_state(&self) -> &review::ReviewWorkbenchState {
        &self.drawer_cache.review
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
                if self.settings_open {
                    self.close_settings_modal(turn)?;
                } else if self.tool.captures() {
                    self.cancel_active_tool();
                } else if self.drawer_cache.project_rename.is_editing() {
                    self.cancel_project_rename(turn)?;
                    self.settle_focus();
                } else if self.is_renaming_agent() {
                    self.agent_rename.cancel();
                    self.settle_focus();
                } else if self.show_slash_tool_autocomplete() {
                    self.dismiss_slash_tool_autocomplete();
                } else if self.is_play_mode_active() {
                    self.toggle_true_play_mode(turn)?;
                } else {
                    self.close_popovers();
                }
            }
            Some(KeyCode::ArrowDown) if self.show_slash_tool_autocomplete() => {
                self.step_slash_palette_selection(1);
            }
            Some(KeyCode::ArrowUp) if self.show_slash_tool_autocomplete() => {
                self.step_slash_palette_selection(-1);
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

    fn timer(&mut self, turn: &mut Turn<'_, Self>, token: u64, answered: Answered<Slept>) -> Result<(), Fault> {
        self.on_chat_clock_ticked(token, answered, turn)
    }
}

impl Desk {
    /// Rebuilds ephemeral file and review view caches after live-upgrade state takeover.
    fn after_upgrade(&mut self) {
        self.refresh_file_view_cache();
    }

    /// Current cached host wall-clock timestamp in whole Unix seconds used to format relative chat ages.
    #[must_use]
    pub const fn wall_now_seconds(&self) -> u64 {
        self.wall_now_secs
    }

    /// Whether the right-panel chat thread is currently visible with at least one message whose relative age needs
    /// periodic idle refresh.
    #[must_use]
    pub fn chat_timestamps_visible(&self) -> bool {
        self.right_panel_visible() && self.is_drawer_chat() && self.chat_open && !self.thread.is_empty()
    }

    /// Refreshes `self.wall_now_secs` from `turn.wall_time()` when the host provides a non-zero Unix timestamp.
    pub fn refresh_wall_clock(&mut self, turn: &Turn<'_, Self>) -> bool {
        let seconds = turn.wall_time().secs();
        if seconds != 0 && self.wall_now_secs != seconds {
            self.wall_now_secs = seconds;
            return true;
        }
        false
    }

    /// Arms or cancels [`Desk`]'s coalesced 10-second idle chat timestamp refresh [`Sleep`] timer.
    ///
    /// At most one timer is ever in flight: armed only while a chat with messages is visible and [`Desk::needs_tick`]
    /// is `false`, and cancelled immediately once the chat is hidden, emptied, or begins actively ticking.
    pub fn sync_chat_clock_timer(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let should_arm = self.chat_timestamps_visible() && !self.needs_tick();
        if should_arm {
            if matches!(self.runtime_sync.chat_clock_timer, ChatClockTimer::Idle) {
                let generation = self.runtime_sync.next_chat_clock_generation.wrapping_add(1);
                self.runtime_sync.next_chat_clock_generation = generation;
                let until = turn.now() + CHAT_CLOCK_REFRESH_INTERVAL;
                let job_id = turn.run(&Sleep { until }, &aethereal_ui::Tipping::ActorTimer { token: generation })?;
                self.runtime_sync.chat_clock_timer = ChatClockTimer::Armed { generation, job_id };
            }
        } else if let ChatClockTimer::Armed { job_id, .. } = self.runtime_sync.chat_clock_timer {
            turn.cancel(job_id);
            self.runtime_sync.chat_clock_timer = ChatClockTimer::Idle;
        }
        Ok(())
    }

    fn on_chat_clock_ticked(
        &mut self,
        generation: u64,
        answered: Answered<Slept>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let matches = matches!(
            self.runtime_sync.chat_clock_timer,
            ChatClockTimer::Armed { generation: armed, .. } if armed == generation
        );
        if !matches {
            return Ok(());
        }
        self.runtime_sync.chat_clock_timer = ChatClockTimer::Idle;
        let Answered::Yes(Slept) = answered else {
            return Ok(());
        };
        self.refresh_wall_clock(turn);
        self.sync_chat_clock_timer(turn)
    }

    /// Toggles true full-bleed `F1` Play Mode (collapsing and restoring both sidebars) or dismisses popovers/tools.
    fn toggle_desk_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pen_preview.clear();
        if self.settings_open {
            self.close_settings_modal(turn)?;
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
    depends(
        Files,
        Audio,
        Journal,
        Reactors,
        AcpSessions,
        Tools,
        StageBus,
        ReviewQueue,
        Acp as AcpProfiles,
        GitBridge,
        Daemons as DaemonsQuery,
        Viewers,
    ),
    spawns(ColonyPanelProtocol, HistoryPanelProtocol),
    with(aethereal_ui::screen)
)]
impl Desk {
    #[allow(clippy::too_many_lines, reason = "initializes flat actor state fields on Desk startup")]
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let window = match (config.frame, config.mode) {
            (Frame::Main(window), PinMode::Live) => DeskWindow::Main(window),
            _ => DeskWindow::Offscreen,
        };
        let target = Target::of::<Interface>(config.frame);
        let mut ui = Screen::begin(target, config.viewport, turn)?;
        if matches!(window, DeskWindow::Offscreen) {
            ui.set_motion_policy(MotionPolicy::Instant);
        }
        let initial_stage_hub = StageHubSnapshot { active_stage: StageId::Void, stages: Vec::new() };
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
            patches_section_open: true,
            projects_sidebar_width: styles::PROJECTS_SIDEBAR_WIDTH_PIXELS,
            sidebar_width: styles::SIDEBAR_WIDTH_PIXELS,
            ui_scale_percent: 100,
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
            active_lens: StageLens::Empty,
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
            window,
            window_mode: Mode::Windowed,
            window_focused: true,
            window_controls: ControlsPlacement::Right,
            id: DeskId(text!("{}", config.name)),
            link: DeskLink::default(),
            stage_hub: initial_stage_hub,
            viewer: ViewerSnapshot::default(),
            queued_messages: Vec::new(),
            next_queued_message_id: 1,
            active_agent: ActiveAgent::None,
            open_agent_stage: OpenAgentStage::None,
            agent_notice: AgentConnectionNotice::Healthy,
            agent_rename: InlineAgentRename::Idle,
            followed_agent_session: FollowedAgentSession::None,
            selected_profile: Str::empty(),
            selected_model: SessionModelChoice::ProviderDefault,
            session_capabilities: SessionCapabilities::default(),
            provider_model_catalog: Vec::new(),
            pending_agent_config: PendingAgentConfig::None,
            history_search: Str::empty(),
            draft_agent_tabs: Vec::new(),
            project_active_agent: Vec::new(),
            next_draft_agent_id: 1,
            last_used_agent_config: LastUsedAgentConfig::default(),
            pending_draft_bind: PendingDraftBind::None,
            settings_open: false,
            settings_tab: SettingsTab::Appearance,
            storage: StorageState::default(),
            daemons_control: DaemonsControlBinding::ReadOnly,
            colony_binding: ColonyBinding::Unbound,
            panel_slots: panel::PanelSlots::new(config.frame, config.mode),
            daemons: DaemonsState::default(),
            audio: DeskAudioState::default(),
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
            desk.connect_runtime(initial_rect, theme.is_dark(), turn)?;
            desk.start_audio_prefs_load(turn)?;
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
            self.sync_chat_clock_timer(turn)?;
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
    fn viewer_snapshot_read(&mut self, (answered, _): (Answered<ViewerSnapshot>, DeskViewerSnapshot)) {
        self.on_sandbox_viewer_snapshot(answered);
    }

    #[answer]
    fn viewer_pin_probed(&mut self, (answered, ctx): (Answered<ProbePinReply>, viewer::DeskViewerPinProbe)) {
        self.on_viewer_pin_probed(answered, ctx);
    }

    #[tell]
    fn stage_runtime_fault(&mut self, fault: StageRuntimeFault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_seconds = turn.wall_time().secs();
        self.refresh_wall_clock(turn);
        let reason = text!("{}: {}", fault.source, fault.detail);
        self.agent_notice = AgentConnectionNotice::Detached { reason };
        self.thread.notice(text!("**Runtime fault (`{}`):** {}", fault.source, fault.detail), now_seconds);
        if self.is_waiting() {
            self.end_turn(Str::empty(), now_seconds);
        }
        self.sync_chat_clock_timer(turn)
    }

    #[tell]
    fn stage_upgrade_notice(&mut self, notice: StageUpgradeNotice, _: &mut Turn<'_, Self>) {
        self.apply_stage_upgrade_notice(notice);
    }

    #[tell]
    fn stage_hub_snapshot(&mut self, snapshot: StageHubSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prev_stage = self.stage_hub.active_stage;
        let next_stage = snapshot.active_stage;
        for state in &snapshot.stages {
            if let Some(project) = state.id.project() {
                self.drawer_cache.stage_upgrades.clear_porting(project);
            }
        }
        self.stage_hub = snapshot;
        self.reconcile_playable_app_tabs(prev_stage, turn)?;
        self.reconcile_standalone_stage_tabs(self.viewer.active_stage_tab, turn)?;
        self.ensure_git_subscriptions(turn)?;
        self.ensure_review_subscriptions(turn)?;
        self.ensure_colony_subscription(turn)?;
        let live_boot_sync = !self.is_sandbox()
            && !self.drawer_cache.boot_stage_synced
            && !self.drawer_cache.review.available_profiles.is_empty()
            && self.active_agent.is_main()
            && self.thread.is_empty()
            && !self.state.waits();
        if !self.is_sandbox() && !self.drawer_cache.review.available_profiles.is_empty() {
            let active_profile = self.effective_profile_name();
            self.ensure_profile_models_queried(active_profile.as_str(), turn)?;
        }
        if next_stage != prev_stage {
            self.sync_files_for_stage_switch(prev_stage, next_stage, turn)?;
        }
        if next_stage != prev_stage || live_boot_sync {
            self.drawer_cache.boot_stage_synced = true;
            self.sync_active_agent_for_stage(prev_stage, next_stage, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    #[tell]
    fn viewer_snapshot(&mut self, snapshot: ViewerSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prev_active_stage_tab = self.viewer.active_stage_tab;
        let prev_viewer_revision = self.viewer.revision;
        self.viewer = snapshot;
        if self.viewer.revision != prev_viewer_revision {
            self.refresh_file_tree_cache();
        }
        self.reconcile_standalone_stage_tabs(prev_active_stage_tab, turn)?;
        self.sync_stage_rect(turn)
    }

    #[tell]
    fn on_colony_command(&mut self, command: ColonyCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_colony_command(command, turn)
    }

    #[tell]
    fn on_colony_directive(
        &mut self,
        directive: aethereal_bloomery_stage::ColonyDeskDirective,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.apply_colony_directive(directive, turn)
    }

    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) {
        turn.close();
    }

    #[tell]
    fn journal_advanced(&mut self, advanced: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_journal_advanced(advanced, turn)
    }

    #[tell]
    fn stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_stream_event(event, turn)
    }

    #[answer]
    fn profile_models_queried(&mut self, (answered, query): (Answered<ProfileModels>, DeskModelQuery)) {
        self.on_profile_models_queried(answered, &query);
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, _): (Answered<Appended>, DeskAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_appended(answered, turn)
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
    fn view_watched(
        &mut self,
        (answered, context): (Answered<ViewWatched>, DeskWatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            DeskWatch::Git(ticket) => self.on_git_view_watched(ticket, answered, turn),
            DeskWatch::Review(ticket) => self.on_review_view_watched(ticket, answered, turn),
            DeskWatch::Agents(ticket) => self.on_agent_view_watched(ticket, answered, turn),
            DeskWatch::Build(ticket) => self.on_build_view_watched(ticket, answered, turn),
        }
    }

    #[answer]
    fn view_available(
        &mut self,
        (answered, context): (Answered<ViewAvailable>, review::DeskAwaitView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_view_available(context, answered, turn)
    }

    #[tell]
    fn view_updated(&mut self, updated: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_git_view_updated(&updated, turn)?;
        self.on_review_views_updated(&updated, turn)
    }

    #[tell]
    fn git_activity(&mut self, snapshot: GitActivitySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_git_activity(snapshot, turn)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn review_activity(&mut self, snapshot: ReviewActivitySnapshot) -> Result<(), Fault> {
        self.on_review_activity(snapshot);
        Ok(())
    }

    #[answer]
    fn acp_profiles(
        &mut self,
        (answered, _): (Answered<ProfileList>, review::DeskAcpProfiles),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_acp_profiles(answered, turn)
    }

    #[tell]
    fn colony_snapshot(&mut self, snapshot: ColonySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_colony_snapshot(snapshot, turn)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn colony_tool_result(&mut self, result: ColonyToolResult, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_colony_tool_result(result, turn);
        Ok(())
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
    fn storage_journal_stats_read(
        &mut self,
        (answered, context): (Answered<StatsRead>, ReadingStorageJournalStats),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_storage_journal_stats(answered, context, turn)
    }

    #[answer]
    fn storage_usage_stated(
        &mut self,
        (answered, context): (Answered<UsageStat>, StatingStorageUsage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_storage_usage_stat(answered, context, turn)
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

    #[tell]
    fn grant_daemons_control(&mut self, grant: GrantDaemonsControl) {
        self.on_grant_daemons_control(grant);
    }

    #[tell]
    fn grant_colony(&mut self, grant: GrantColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_grant_colony(grant, turn)
    }

    #[tell]
    fn colony_panel_event(&mut self, event: ColonyPanelEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_colony_panel_event(event, turn)
    }

    #[tell]
    fn history_panel_event(&mut self, event: HistoryPanelEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_history_panel_event(event, turn)
    }

    #[tell]
    fn daemon_event(&mut self, event: DaemonEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_daemon_event(event, turn)
    }

    #[answer]
    fn daemons_list_read(
        &mut self,
        (answered, _): (Answered<DaemonList>, DeskDaemonsList),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_daemons_list_answered(answered, turn)
    }

    #[answer]
    fn daemon_restarted(
        &mut self,
        (answered, DeskRestartingDaemon { id }): (Answered<RestartResult>, DeskRestartingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_daemon_restarted(id, answered, turn)
    }

    #[answer]
    fn daemon_stopped(
        &mut self,
        (answered, DeskStoppingDaemon { id }): (Answered<StopResult>, DeskStoppingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_daemon_stopped(id, answered, turn)
    }

    #[tell]
    fn audio_settings_snapshot(&mut self, snapshot: AudioSettingsSnapshot) {
        self.on_audio_settings_snapshot(snapshot);
    }

    #[answer]
    fn audio_prefs_read(
        &mut self,
        (answered, _): (Answered<FileRead>, ReadingAudioPrefs),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_audio_prefs_read(answered, turn)
    }

    #[answer]
    fn audio_prefs_written(
        &mut self,
        (answered, _): (Answered<FileWritten>, WritingAudioPrefs),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_audio_prefs_written(answered, turn)
    }
}

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Desk);

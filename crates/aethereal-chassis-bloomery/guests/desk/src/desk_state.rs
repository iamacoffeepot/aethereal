//! Explicit non-nullable state machines owned by [`crate::Desk`], replacing paired `Option`/`bool` fields.

use crate::canvas::{DockAnchor, Stroke};
use crate::items::{EffortLevel, RecordedSequence};
use crate::pins::HeldPin;
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_stage::{AgentId, ProjectId, StageId, StageRect, SwarmRunId};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Plain, Str};
use aethereal_math::Vec2;
use aethereal_window::WindowId;
use core::mem;

/// Multi-frame animated step queue active on the current paused stage.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.step_pending")]
pub enum StepPending {
    #[default]
    Idle,
    Stepping {
        stage: ProjectId,
        frames: u32,
    },
}

impl StepPending {
    pub const fn is_active(&self) -> bool {
        matches!(self, Self::Stepping { .. })
    }

    pub fn enqueue(&mut self, stage: ProjectId, remaining: u32) {
        if let Self::Stepping { stage: current, frames } = self {
            if *current == stage {
                *frames = frames.saturating_add(remaining);
                return;
            }
        }

        *self = Self::Stepping { stage, frames: remaining };
    }

    pub fn clear(&mut self) {
        *self = Self::Idle;
    }
}

/// Currently open file inside the Drawer File Viewer.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.open_file")]
pub enum OpenFile {
    #[default]
    Closed,
    Open(Str),
}

impl OpenFile {
    pub fn as_deref(&self) -> Option<&str> {
        match self {
            Self::Closed => None,
            Self::Open(path) => Some(path.as_str()),
        }
    }

    pub const fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }

    pub const fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }

    pub fn close(&mut self) {
        *self = Self::Closed;
    }
}

/// In-flight patch merge state preventing duplicate Merge clicks while `QueueBridge` merges and deploys.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.merging_patch")]
pub enum MergingPatch {
    #[default]
    Idle,
    Merging(u64),
}

impl MergingPatch {
    pub const fn is_patch(self, id: u64) -> bool {
        matches!(self, Self::Merging(active) if active == id)
    }

    pub const fn patch_id(self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::Merging(id) => Some(id),
        }
    }

    pub fn clear(&mut self) {
        *self = Self::Idle;
    }
}

/// Patch currently opened in the Full-Stage Review tab.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.open_review")]
pub enum OpenReview {
    #[default]
    None,
    Patch(u64),
}

impl OpenReview {
    pub const fn patch_id(self) -> Option<u64> {
        match self {
            Self::None => None,
            Self::Patch(id) => Some(id),
        }
    }

    pub const fn is_patch(self, id: u64) -> bool {
        matches!(self, Self::Patch(open) if open == id)
    }

    pub fn close(&mut self) -> Option<u64> {
        let prev = self.patch_id();
        *self = Self::None;
        prev
    }
}

/// Worker row currently expanded inside the Queue drawer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.expanded_worker")]
pub enum ExpandedWorker {
    #[default]
    None,
    Worker(u64),
}

impl ExpandedWorker {
    pub const fn id(self) -> Option<u64> {
        match self {
            Self::None => None,
            Self::Worker(id) => Some(id),
        }
    }

    pub const fn is_expanded(self, id: u64) -> bool {
        matches!(self, Self::Worker(open) if open == id)
    }

    pub fn toggle(&mut self, id: u64) {
        *self = if self.is_expanded(id) {
            Self::None
        } else {
            Self::Worker(id)
        };
    }

    pub fn clear(&mut self) {
        *self = Self::None;
    }
}

/// Synchronization state of the stage viewport rectangle sent to `StageBus`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.stage_rect_sync")]
pub enum StageRectSync {
    #[default]
    Unsynced,
    SyncedVoid,
    Synced(StageRect),
}

impl StageRectSync {
    pub fn from_rect(rect: Option<StageRect>) -> Self {
        rect.map_or(Self::SyncedVoid, Self::Synced)
    }

    pub fn matches_rect(self, next: Option<StageRect>) -> bool {
        match (self, next) {
            (Self::SyncedVoid, None) => true,
            (Self::Synced(current), Some(rect)) => current == rect,
            _ => false,
        }
    }
}

/// Live in-progress markup stroke on the annotation canvas.
#[derive(Debug, Default, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.pen_preview")]
pub enum PenPreview {
    #[default]
    Idle,
    Drawing(Stroke),
}

impl PenPreview {
    pub fn as_option(&self) -> Option<Stroke> {
        match self {
            Self::Idle => None,
            Self::Drawing(stroke) => Some(stroke.clone()),
        }
    }

    pub fn finish(&mut self) -> Option<Stroke> {
        let prev = mem::take(self);
        match prev {
            Self::Idle => None,
            Self::Drawing(stroke) => Some(stroke),
        }
    }

    pub fn clear(&mut self) {
        *self = Self::Idle;
    }
}

/// Active Void-mode floating dock drag operation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.dock_drag")]
pub enum DockDrag {
    #[default]
    Idle,
    Dragging {
        pos: Vec2,
        target: DockAnchor,
    },
}

impl DockDrag {
    pub const fn pos(self) -> Option<Vec2> {
        match self {
            Self::Idle => None,
            Self::Dragging { pos, .. } => Some(pos),
        }
    }

    pub const fn target(self) -> Option<DockAnchor> {
        match self {
            Self::Idle => None,
            Self::Dragging { target, .. } => Some(target),
        }
    }

    pub fn clear(&mut self) {
        *self = Self::Idle;
    }
}

/// Optional user-placed position for the floating Queue/Files drawer on the Void stage.
#[derive(Debug, Default, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.void_drawer_pos")]
pub enum VoidDrawerPos {
    #[default]
    Auto,
    Placed(Vec2),
}

impl VoidDrawerPos {
    pub const fn position(self) -> Option<Vec2> {
        match self {
            Self::Auto => None,
            Self::Placed(pos) => Some(pos),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::Auto;
    }
}

/// Active pointer drag offset while repositioning the floating Void drawer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.void_drawer_drag")]
pub enum VoidDrawerDrag {
    #[default]
    Idle,
    Dragging(Vec2),
}

impl VoidDrawerDrag {
    pub const fn offset(self) -> Option<Vec2> {
        match self {
            Self::Idle => None,
            Self::Dragging(offset) => Some(offset),
        }
    }

    pub fn clear(&mut self) {
        *self = Self::Idle;
    }
}

/// Host window bound to [`crate::Desk`] when pinned onto a main window frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.desk_window")]
pub enum DeskWindow {
    #[default]
    Offscreen,
    Main(WindowId),
}

impl DeskWindow {
    pub const fn id(self) -> Option<WindowId> {
        match self {
            Self::Offscreen => None,
            Self::Main(id) => Some(id),
        }
    }
}

/// Expandable Sabi verification card currently open inside the Full-Stage Review canvas.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.review_sabi_panel")]
pub enum ReviewSabiPanel {
    #[default]
    Closed,
    Cost,
    Attention,
}

impl ReviewSabiPanel {
    pub const fn is_cost(self) -> bool {
        matches!(self, Self::Cost)
    }

    pub const fn is_attention(self) -> bool {
        matches!(self, Self::Attention)
    }

    pub fn toggle_cost(&mut self) {
        *self = if self.is_cost() {
            Self::Closed
        } else {
            Self::Cost
        };
    }

    pub fn toggle_attention(&mut self) {
        *self = if self.is_attention() {
            Self::Closed
        } else {
            Self::Attention
        };
    }

    pub fn open_attention(&mut self) {
        *self = Self::Attention;
    }

    pub fn close(&mut self) {
        *self = Self::Closed;
    }
}

/// Which agent conversation is currently loaded in [`crate::Desk`]'s right chat dock.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.active_agent")]
pub enum ActiveAgent {
    #[default]
    Main,
    Agent(AgentId),
    Draft(u64),
}

impl ActiveAgent {
    #[must_use]
    pub const fn agent_id(self) -> Option<AgentId> {
        match self {
            Self::Main | Self::Draft(_) => None,
            Self::Agent(id) => Some(id),
        }
    }

    #[must_use]
    pub const fn draft_id(self) -> Option<u64> {
        match self {
            Self::Draft(id) => Some(id),
            Self::Main | Self::Agent(_) => None,
        }
    }

    #[must_use]
    pub const fn is_main(self) -> bool {
        matches!(self, Self::Main)
    }

    #[must_use]
    pub const fn is_draft(self) -> bool {
        matches!(self, Self::Draft(_))
    }

    #[must_use]
    pub fn is_agent(self, id: AgentId) -> bool {
        matches!(self, Self::Agent(current) if current == id)
    }
}

/// One open chat tab tracked for the active project (either an uninitialized local draft or a live peer agent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.open_agent_tab")]
pub enum OpenAgentTab {
    Draft(u64),
    Agent(AgentId),
}

/// Local draft agent tab created immediately on `+` before its first prompt initializes a branch and ACP session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.draft_agent_tab")]
pub struct DraftAgentTab {
    pub id: u64,
    pub project: StageId,
    pub title: Str,
    pub custom_title: bool,
    pub profile: Str,
    pub model: SessionModelChoice,
    pub effort: EffortLevel,
}

/// Typed key scoping unsent composer drafts strictly to one `(project, chat_tab)` pair.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.composer_draft_key")]
pub struct ComposerDraftKey {
    pub project: StageId,
    pub agent: ActiveAgent,
}

/// Unsent composer prompt, markup attachments, and Markdown preview toggle preserved per `(project, chat_tab)`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComposerDraft {
    pub text: Str,
    pub strokes: Vec<Stroke>,
    pub undone_strokes: Vec<Stroke>,
    pub pins: Vec<HeldPin>,
    pub recordings: Vec<RecordedSequence>,
    pub md_preview: bool,
}

impl ComposerDraft {
    /// Whether this stashed draft carries no unsent text, markup, or preview toggle state.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
            && self.strokes.is_empty()
            && self.undone_strokes.is_empty()
            && self.pins.is_empty()
            && self.recordings.is_empty()
            && !self.md_preview
    }
}

/// Saved workspace rail visibility captured when entering full-bleed `F1` Play Mode and restored on exit.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.play_mode_saved_rails")]
pub enum PlayModeSavedRails {
    #[default]
    Inactive,
    Saved {
        projects_open: bool,
        right_panel_open: bool,
    },
}

/// Sticky last-used `(provider, model, effort)` remembered across new draft tabs and direct model clicks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.last_used_agent_config")]
pub struct LastUsedAgentConfig {
    pub profile: Str,
    pub model: SessionModelChoice,
    pub effort: EffortLevel,
}

/// Tracks whether a draft tab whose first prompt was dispatched via `StageAgentAction::Create` awaits its assigned `AgentId`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.pending_draft_bind")]
pub enum PendingDraftBind {
    #[default]
    None,
    Awaiting {
        draft_id: u64,
        project: StageId,
        title: Str,
        known_max_agent_id: AgentId,
    },
}

/// Active branch root currently indexed for recursive file search.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.file_index_root")]
pub enum FileIndexRoot {
    #[default]
    Idle,
    Indexing(Ref<Tree>),
}

impl FileIndexRoot {
    #[must_use]
    pub fn matches(self, root: Ref<Tree>) -> bool {
        matches!(self, Self::Indexing(current) if current == root)
    }
}

/// Which agent is popped out into the full-stage `StageLens::Agent` canvas (while the dock stays on Main).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.open_agent_stage")]
pub enum OpenAgentStage {
    #[default]
    None,
    Agent(AgentId),
}

impl OpenAgentStage {
    #[must_use]
    pub const fn agent_id(self) -> Option<AgentId> {
        match self {
            Self::None => None,
            Self::Agent(id) => Some(id),
        }
    }

    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Agent(_))
    }

    pub fn close(&mut self) {
        *self = Self::None;
    }
}

/// Non-blocking degraded-connection status banner for the active agent conversation.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.agent_connection_notice")]
pub enum AgentConnectionNotice {
    #[default]
    Healthy,
    Hibernated,
    Detached {
        reason: Str,
    },
    ProviderUnavailable {
        detail: Str,
    },
    AuthRequired {
        detail: Str,
    },
}

impl AgentConnectionNotice {
    #[must_use]
    pub const fn is_visible(&self) -> bool {
        !matches!(self, Self::Healthy)
    }

    #[must_use]
    pub const fn is_severe(&self) -> bool {
        matches!(self, Self::Detached { .. } | Self::ProviderUnavailable { .. } | Self::AuthRequired { .. })
    }

    #[must_use]
    pub const fn is_detached(&self) -> bool {
        matches!(self, Self::Detached { .. })
    }
}

/// Inline agent title editor active beneath the right chat header.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.inline_agent_rename")]
pub enum InlineAgentRename {
    #[default]
    Idle,
    Editing {
        agent_id: AgentId,
        draft: Str,
    },
    EditingDraft {
        draft_id: u64,
        draft: Str,
    },
}

impl InlineAgentRename {
    #[must_use]
    pub const fn is_editing(&self) -> bool {
        matches!(self, Self::Editing { .. } | Self::EditingDraft { .. })
    }

    #[must_use]
    pub fn draft(&self) -> &str {
        match self {
            Self::Idle => "",
            Self::Editing { draft, .. } | Self::EditingDraft { draft, .. } => draft.as_str(),
        }
    }

    pub fn set_draft(&mut self, next: Str) {
        if let Self::Editing { draft, .. } | Self::EditingDraft { draft, .. } = self {
            *draft = next;
        }
    }

    pub fn cancel(&mut self) {
        *self = Self::Idle;
    }
}

/// Live ACP session stream currently subscribed for a non-Main agent conversation.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.followed_agent_session")]
pub enum FollowedAgentSession {
    #[default]
    None,
    Session(aethereal_bloomery_llm::SessionId),
}

impl FollowedAgentSession {
    #[must_use]
    pub fn matches(&self, session: &aethereal_bloomery_llm::SessionId) -> bool {
        matches!(self, Self::Session(current) if current == session)
    }

    #[must_use]
    pub const fn session(&self) -> Option<&aethereal_bloomery_llm::SessionId> {
        match self {
            Self::None => None,
            Self::Session(session) => Some(session),
        }
    }

    pub fn take(&mut self) -> Option<aethereal_bloomery_llm::SessionId> {
        match mem::take(self) {
            Self::None => None,
            Self::Session(session) => Some(session),
        }
    }
}

/// Explicit or provider-default model choice selected in the composer footer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.session_model_choice")]
pub enum SessionModelChoice {
    #[default]
    ProviderDefault,
    Explicit(Str),
}

impl SessionModelChoice {
    /// Returns the explicit model identifier, if one was chosen.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::ProviderDefault => None,
            Self::Explicit(model) => (!model.is_empty()).then_some(model.as_str()),
        }
    }

    /// Wire string carried across `StageBus` (empty string means provider default).
    #[must_use]
    pub fn to_wire(&self) -> Str {
        match self {
            Self::ProviderDefault => Str::empty(),
            Self::Explicit(model) => model.clone(),
        }
    }

    /// Parses a wire model string into [`SessionModelChoice`].
    #[must_use]
    pub fn from_wire(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            Self::ProviderDefault
        } else {
            Self::Explicit(Str::copy_str(trimmed))
        }
    }
}

/// Live provider capabilities reported by `StreamEvent::SessionConnected` for the active chat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.session_capabilities")]
pub struct SessionCapabilities {
    pub profile: Str,
    pub current_model: SessionModelChoice,
    pub available_models: Vec<Str>,
}

impl SessionCapabilities {
    /// Resets reported model capabilities when switching to another agent or provider.
    pub fn clear(&mut self) {
        self.profile = Str::empty();
        self.current_model = SessionModelChoice::ProviderDefault;
        self.available_models.clear();
    }
}

/// Configuration switch queued while a turn is currently running, applied on turn settle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.pending_agent_config")]
pub enum PendingAgentConfig {
    #[default]
    None,
    Queued {
        profile: Str,
        model: SessionModelChoice,
        effort: EffortLevel,
    },
}

impl PendingAgentConfig {
    /// Whether a configuration change is queued for the next turn.
    #[must_use]
    pub const fn is_queued(&self) -> bool {
        matches!(self, Self::Queued { .. })
    }
}

/// Bucket filter inside full-stage `StageLens::History`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.history_filter")]
pub enum HistoryFilter {
    #[default]
    All,
    Recent,
    Archived,
}

/// Target shown inside an instanced Center Stage `Swarm` tab (either a lazy draft or a launched run).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenSwarmTarget {
    Draft(u64),
    Run(SwarmRunId),
}

/// One per-project instanced closable Center Stage `Swarm` tab entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenProjectSwarmTab {
    pub project: StageId,
    pub target: OpenSwarmTarget,
}

/// Per-project instanced Center Stage `Swarm` tabs, scoped strictly to each project.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProjectSwarmTabs {
    entries: Vec<OpenProjectSwarmTab>,
}

impl ProjectSwarmTabs {
    /// Opens or updates the instanced Center `Swarm` tab for `project`.
    pub fn open(&mut self, project: StageId, target: OpenSwarmTarget) {
        if let Some(entry) = self.entries.iter_mut().find(|item| item.project == project) {
            entry.target = target;
            return;
        }

        self.entries.push(OpenProjectSwarmTab { project, target });
    }

    /// Closes the instanced Center `Swarm` tab for `project` without cancelling any running swarm.
    pub fn close(&mut self, project: StageId) {
        self.entries.retain(|item| item.project != project);
    }

    /// Returns the open Center `Swarm` target for `project`, if an instanced tab is open.
    #[must_use]
    pub fn target_for_project(&self, project: StageId) -> Option<OpenSwarmTarget> {
        self.entries.iter().find(|item| item.project == project).map(|item| item.target)
    }

    /// Whether `project` currently has an open instanced Center `Swarm` tab.
    #[must_use]
    pub fn is_open(&self, project: StageId) -> bool {
        self.target_for_project(project).is_some()
    }

    /// Promotes an open draft tab on `project` to its newly launched run id.
    pub fn promote_draft_to_run(&mut self, project: StageId, run_id: SwarmRunId) {
        if let Some(entry) = self.entries.iter_mut().find(|item| item.project == project) {
            if matches!(entry.target, OpenSwarmTarget::Draft(_)) {
                entry.target = OpenSwarmTarget::Run(run_id);
            }
        }
    }
}

/// Active view mode inside the Right Panel `Files` tab (`Tree | Search | Changed`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.files_panel_mode")]
pub enum FilesPanelMode {
    #[default]
    Tree,
    Search,
    Changed,
}

impl FilesPanelMode {
    /// Segment index used by the 3-mode `SegmentedControl` (`0 = Tree`, `1 = Search`, `2 = Changed`).
    #[must_use]
    pub const fn segment_index(self) -> u32 {
        match self {
            Self::Tree => 0,
            Self::Search => 1,
            Self::Changed => 2,
        }
    }

    /// Resolves a segment index back into its typed [`FilesPanelMode`].
    #[must_use]
    pub const fn from_segment_index(index: u32) -> Self {
        match index {
            1 => Self::Search,
            2 => Self::Changed,
            _ => Self::Tree,
        }
    }
}

/// Stable typed identifier for one instanced open file tab in the Center Stage lens strip.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.desk.open_file_tab_id")]
pub struct OpenFileTabId(pub u32);

impl OpenFileTabId {
    /// Constructs a typed open file tab identifier.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Raw numeric identifier used for UI `ItemKey` projection.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Whether an open file tab shows raw file contents or a read-only branch diff against a base branch.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.open_file_diff_mode")]
pub enum OpenFileDiffMode {
    #[default]
    File,
    DiffVs {
        base: Str,
    },
}

impl OpenFileDiffMode {
    /// Whether this tab is displaying a branch diff rather than a plain file.
    #[must_use]
    pub const fn is_diff(&self) -> bool {
        matches!(self, Self::DiffVs { .. })
    }

    /// Base branch name when this tab displays a branch diff.
    #[must_use]
    pub fn base(&self) -> Option<&str> {
        match self {
            Self::File => None,
            Self::DiffVs { base } => Some(base.as_str()),
        }
    }
}

/// One instanced closable file tab owned by a single project (`StageId`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFileTab {
    pub id: OpenFileTabId,
    pub path: Str,
    pub branch: Str,
    pub lines: Vec<Str>,
    pub markdown_rendered: bool,
    pub active_line: Option<u32>,
    pub diff_mode: OpenFileDiffMode,
}

impl OpenFileTab {
    /// Whether this tab displays a Markdown file in non-diff mode.
    #[must_use]
    pub fn is_markdown(&self) -> bool {
        if self.diff_mode.is_diff() {
            return false;
        }
        self.path
            .as_str()
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
    }

    /// Short display title for the center tab strip (basename, annotated with ` · diff` when in diff mode).
    #[must_use]
    pub fn tab_label(&self) -> Str {
        let base = self.path.as_str().rsplit_once('/').map_or(self.path.as_str(), |(_, name)| name);
        if self.diff_mode.is_diff() {
            aethereal_data::text!("{base} · diff")
        } else {
            Str::copy_str(base)
        }
    }
}

/// Open file tabs and active tab selection scoped to one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFileTabSet {
    pub project: StageId,
    pub tabs: Vec<OpenFileTab>,
    pub active_tab: Option<OpenFileTabId>,
}

/// Per-project multi-file open tab store so switching projects preserves each project's exact open file tabs.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProjectOpenFiles {
    next_id: u32,
    projects: Vec<ProjectFileTabSet>,
}

impl ProjectOpenFiles {
    fn alloc_id(&mut self) -> OpenFileTabId {
        let raw = self.next_id.max(1);
        self.next_id = raw.saturating_add(1);
        OpenFileTabId::new(raw)
    }

    fn set_for_mut(&mut self, project: StageId) -> &mut ProjectFileTabSet {
        if let Some(pos) = self.projects.iter().position(|item| item.project == project) {
            return &mut self.projects[pos];
        }
        self.projects.push(ProjectFileTabSet { project, tabs: Vec::new(), active_tab: None });
        let last = self.projects.len() - 1;
        &mut self.projects[last]
    }

    /// Looks up an existing open tab matching `(branch, path, is_diff)` for `project`.
    #[must_use]
    pub fn find_existing(&self, project: StageId, branch: &str, path: &str, is_diff: bool) -> Option<OpenFileTabId> {
        let set = self.projects.iter().find(|item| item.project == project)?;
        set.tabs
            .iter()
            .find(|tab| {
                tab.branch.as_str() == branch && tab.path.as_str() == path && tab.diff_mode.is_diff() == is_diff
            })
            .map(|tab| tab.id)
    }

    /// Opens a new instanced file tab or focuses the existing tab for `(branch, path, diff_mode)`.
    #[allow(clippy::too_many_arguments, reason = "explicit typed tab payload fields")]
    pub fn open_or_focus(
        &mut self,
        project: StageId,
        branch: Str,
        path: Str,
        lines: Vec<Str>,
        markdown_rendered: bool,
        active_line: Option<u32>,
        diff_mode: OpenFileDiffMode,
    ) -> OpenFileTabId {
        let is_diff = diff_mode.is_diff();
        if let Some(existing_id) = self.find_existing(project, branch.as_str(), path.as_str(), is_diff) {
            let set = self.set_for_mut(project);
            if let Some(tab) = set.tabs.iter_mut().find(|item| item.id == existing_id) {
                if !lines.is_empty() {
                    tab.lines = lines;
                }
                tab.diff_mode = diff_mode;
                if let Some(line) = active_line {
                    tab.active_line = Some(line);
                }
            }
            set.active_tab = Some(existing_id);
            return existing_id;
        }

        let id = self.alloc_id();
        let set = self.set_for_mut(project);
        set.tabs.push(OpenFileTab { id, path, branch, lines, markdown_rendered, active_line, diff_mode });
        set.active_tab = Some(id);
        id
    }

    /// Focuses `id` within `project` if present, returning whether it existed.
    pub fn select_tab(&mut self, project: StageId, id: OpenFileTabId) -> bool {
        let Some(set) = self.projects.iter_mut().find(|item| item.project == project) else {
            return false;
        };
        if set.tabs.iter().any(|tab| tab.id == id) {
            set.active_tab = Some(id);
            return true;
        }
        false
    }

    /// Closes ONLY `id` in `project`, focusing its adjacent neighbor when `id` was active, and returns the new active tab.
    pub fn close_tab(&mut self, project: StageId, id: OpenFileTabId) -> Option<OpenFileTabId> {
        let set = self.projects.iter_mut().find(|item| item.project == project)?;
        let pos = set.tabs.iter().position(|tab| tab.id == id)?;
        set.tabs.remove(pos);

        if set.active_tab == Some(id) {
            set.active_tab = if pos < set.tabs.len() {
                Some(set.tabs[pos].id)
            } else if pos > 0 {
                Some(set.tabs[pos - 1].id)
            } else {
                None
            };
        }

        set.active_tab
    }

    /// Clears all open file tabs for `project`.
    pub fn clear_for_project(&mut self, project: StageId) {
        self.projects.retain(|item| item.project != project);
    }

    /// Returns all open file tabs for `project` in tab-bar order.
    #[must_use]
    pub fn tabs_for_project(&self, project: StageId) -> &[OpenFileTab] {
        self.projects.iter().find(|item| item.project == project).map_or(&[], |set| set.tabs.as_slice())
    }

    /// Returns the active tab identifier for `project`, if any tab is open.
    #[must_use]
    pub fn active_tab_id(&self, project: StageId) -> Option<OpenFileTabId> {
        let set = self.projects.iter().find(|item| item.project == project)?;
        let active = set.active_tab?;
        set.tabs.iter().any(|tab| tab.id == active).then_some(active).or_else(|| set.tabs.first().map(|tab| tab.id))
    }

    /// Returns the active open file tab for `project`, if any.
    #[must_use]
    pub fn active_tab(&self, project: StageId) -> Option<&OpenFileTab> {
        let active = self.active_tab_id(project)?;
        let set = self.projects.iter().find(|item| item.project == project)?;
        set.tabs.iter().find(|tab| tab.id == active)
    }

    /// Returns a mutable reference to the active open file tab for `project`, if any.
    pub fn active_tab_mut(&mut self, project: StageId) -> Option<&mut OpenFileTab> {
        let active = self.active_tab_id(project)?;
        let set = self.projects.iter_mut().find(|item| item.project == project)?;
        set.tabs.iter_mut().find(|tab| tab.id == active)
    }
}

/// Transient 1-click Undo toast displayed after archiving a project from the Projects sidebar.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum ArchiveUndoToast {
    #[default]
    Hidden,
    Visible {
        project: ProjectId,
        title: Str,
    },
}

impl ArchiveUndoToast {
    /// Whether the undo toast is currently visible.
    #[must_use]
    pub const fn is_visible(&self) -> bool {
        matches!(self, Self::Visible { .. })
    }

    /// Archived project id held by the toast, if visible.
    #[must_use]
    pub const fn project(&self) -> Option<ProjectId> {
        match self {
            Self::Hidden => None,
            Self::Visible { project, .. } => Some(*project),
        }
    }

    /// Archived project title held by the toast, if visible.
    #[must_use]
    pub fn title(&self) -> &str {
        match self {
            Self::Hidden => "",
            Self::Visible { title, .. } => title.as_str(),
        }
    }

    /// Dismisses the toast.
    pub fn clear(&mut self) {
        *self = Self::Hidden;
    }
}

/// Ephemeral in-place rename state for renaming a project directly on its row in the Projects sidebar.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum ProjectRenameState {
    #[default]
    Idle,
    Editing {
        stage: ProjectId,
        original: Str,
        draft: Str,
    },
}

impl ProjectRenameState {
    /// Whether `project` is currently being renamed inline.
    #[must_use]
    pub fn is_editing_project(&self, project: ProjectId) -> bool {
        matches!(self, Self::Editing { stage, .. } if *stage == project)
    }

    /// Whether any project rename input is open.
    #[must_use]
    pub const fn is_editing(&self) -> bool {
        matches!(self, Self::Editing { .. })
    }

    /// Placeholder showing the existing project title while the clean draft is empty.
    #[must_use]
    pub fn placeholder(&self) -> Str {
        match self {
            Self::Idle => Str::empty(),
            Self::Editing { original, .. } => original.clone(),
        }
    }
}

/// Double-click detection window in milliseconds for in-place project rename on sidebar rows.
const PROJECT_DOUBLE_CLICK_WINDOW_MILLIS: u64 = 500;

/// Tracks the last project row click so double-clicking an active project opens in-place rename.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ProjectClickTracker {
    #[default]
    Idle,
    Clicked {
        project: ProjectId,
        at_millis: u64,
    },
}

impl ProjectClickTracker {
    /// Records a click on `project` at `now_millis` and returns `true` when it completes a double-click.
    pub fn record_and_is_double_click(&mut self, project: ProjectId, now_millis: u64) -> bool {
        let is_double = match *self {
            Self::Clicked { project: prev, at_millis } => {
                let same_project = prev == project;
                let within_window = now_millis.saturating_sub(at_millis) <= PROJECT_DOUBLE_CLICK_WINDOW_MILLIS;
                same_project && within_window
            }
            Self::Idle => false,
        };

        if is_double {
            *self = Self::Idle;
            return true;
        }

        *self = Self::Clicked { project, at_millis: now_millis };
        false
    }

    /// Resets click tracking.
    pub fn clear(&mut self) {
        *self = Self::Idle;
    }
}

/// Active navigation tab inside the centered Studio Settings modal.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.settings_tab")]
pub enum SettingsTab {
    #[default]
    Appearance,
    Agents,
    GitRemotes,
    FileViewers,
    Storage,
}

/// Asynchronous refresh state for `Settings -> Storage` telemetry.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.storage_refresh_state")]
pub enum StorageRefreshState {
    #[default]
    Idle,
    Refreshing {
        since_revision: u64,
    },
}

impl StorageRefreshState {
    /// Whether a storage stats refresh request is currently in flight.
    #[must_use]
    pub const fn is_refreshing(self) -> bool {
        matches!(self, Self::Refreshing { .. })
    }

    /// Marks a refresh request in flight starting after `current_revision`.
    pub fn begin(&mut self, current_revision: u64) {
        *self = Self::Refreshing { since_revision: current_revision };
    }

    /// Clears the refreshing state once a newer loaded storage snapshot arrives from `StageBus`.
    pub fn reconcile(&mut self, prev_loaded: bool, next_loaded: bool, next_revision: u64) {
        if let Self::Refreshing { since_revision } = *self {
            if next_loaded && (!prev_loaded || next_revision > since_revision) {
                *self = Self::Idle;
            }
        }
    }
}

#[cfg(test)]
mod scoping_and_undo_tests {
    use super::{
        ArchiveUndoToast, FilesPanelMode, OpenFileDiffMode, OpenSwarmTarget, ProjectClickTracker, ProjectOpenFiles,
        ProjectRenameState, ProjectSwarmTabs,
    };
    use aethereal_bloomery_stage::{ProjectId, StageId, SwarmRunId};
    use aethereal_data::Str;

    #[test]
    fn project_swarm_tabs_are_instanced_closable_and_project_scoped() {
        // Catches Swarm tabs leaking across projects or failing to promote a draft tab to its launched run.
        let mut tabs = ProjectSwarmTabs::default();
        let project_a = StageId::Project(ProjectId::new(1));
        let project_b = StageId::Project(ProjectId::new(2));

        assert!(!tabs.is_open(StageId::Void));
        assert!(!tabs.is_open(project_a));

        tabs.open(project_a, OpenSwarmTarget::Draft(7));
        assert_eq!(tabs.target_for_project(project_a), Some(OpenSwarmTarget::Draft(7)));
        assert!(!tabs.is_open(project_b));
        assert!(!tabs.is_open(StageId::Void));

        tabs.promote_draft_to_run(project_a, SwarmRunId::new(42));
        assert_eq!(tabs.target_for_project(project_a), Some(OpenSwarmTarget::Run(SwarmRunId::new(42))));

        tabs.close(project_a);
        assert!(!tabs.is_open(project_a));
    }

    #[test]
    fn project_open_files_supports_multi_tabs_dedup_neighbor_focus_and_project_isolation() {
        // Catches multi-file tab replacement, duplicate tabs for identical (branch, path), wrong neighbor focus on close,
        // or Void's open tabs leaking into a user project.
        let mut files = ProjectOpenFiles::default();
        let project_a = StageId::Project(ProjectId::new(1));

        let tab_cargo = files.open_or_focus(
            StageId::Void,
            Str::from_static("engine/deployed"),
            Str::from_static("Cargo.toml"),
            vec![Str::from_static("[workspace]")],
            false,
            None,
            OpenFileDiffMode::File,
        );
        let tab_readme = files.open_or_focus(
            StageId::Void,
            Str::from_static("engine/deployed"),
            Str::from_static("README.md"),
            vec![Str::from_static("# Bloomery")],
            true,
            None,
            OpenFileDiffMode::File,
        );
        let tab_lib = files.open_or_focus(
            StageId::Void,
            Str::from_static("engine/deployed"),
            Str::from_static("src/slide_deck.rs"),
            vec![Str::from_static("pub fn main() {}")],
            false,
            Some(1),
            OpenFileDiffMode::File,
        );

        assert_eq!(files.tabs_for_project(StageId::Void).len(), 3);
        assert_eq!(files.active_tab_id(StageId::Void), Some(tab_lib));
        assert!(files.tabs_for_project(project_a).is_empty());

        // Re-opening Cargo.toml focuses existing tab without creating a 4th tab.
        let focused = files.open_or_focus(
            StageId::Void,
            Str::from_static("engine/deployed"),
            Str::from_static("Cargo.toml"),
            Vec::new(),
            false,
            Some(4),
            OpenFileDiffMode::File,
        );
        assert_eq!(focused, tab_cargo);
        assert_eq!(files.tabs_for_project(StageId::Void).len(), 3);
        assert_eq!(files.active_tab(StageId::Void).and_then(|tab| tab.active_line), Some(4));

        // Closing the active middle tab focuses its right neighbor.
        assert!(files.select_tab(StageId::Void, tab_readme));
        assert_eq!(files.close_tab(StageId::Void, tab_readme), Some(tab_lib));
        assert_eq!(files.tabs_for_project(StageId::Void).len(), 2);

        // Closing the rightmost active tab focuses its left neighbor.
        assert_eq!(files.close_tab(StageId::Void, tab_lib), Some(tab_cargo));
        assert_eq!(files.tabs_for_project(StageId::Void).len(), 1);

        // Closing the final tab leaves no active tab.
        assert_eq!(files.close_tab(StageId::Void, tab_cargo), None);
        assert!(files.tabs_for_project(StageId::Void).is_empty());

        assert_eq!(FilesPanelMode::from_segment_index(FilesPanelMode::Tree.segment_index()), FilesPanelMode::Tree);
        assert_eq!(FilesPanelMode::from_segment_index(FilesPanelMode::Search.segment_index()), FilesPanelMode::Search);
        assert_eq!(
            FilesPanelMode::from_segment_index(FilesPanelMode::Changed.segment_index()),
            FilesPanelMode::Changed
        );
    }

    #[test]
    fn archive_undo_toast_and_project_double_click_rename_state_work_cleanly() {
        // Catches broken 1-click archive Undo state or double-click threshold regressions.
        let project = ProjectId::new(3);
        let mut toast = ArchiveUndoToast::Visible { project, title: Str::from_static("Bubble Shiba") };
        assert!(toast.is_visible());
        assert_eq!(toast.project(), Some(project));
        assert_eq!(toast.title(), "Bubble Shiba");
        toast.clear();
        assert!(!toast.is_visible());

        let mut clicks = ProjectClickTracker::default();
        assert!(!clicks.record_and_is_double_click(project, 1000));
        assert!(clicks.record_and_is_double_click(project, 1300));
        assert!(!clicks.record_and_is_double_click(project, 1400));
        assert!(!clicks.record_and_is_double_click(project, 2500));

        let rename = ProjectRenameState::Editing {
            stage: project,
            original: Str::from_static("Bubble Shiba"),
            draft: Str::empty(),
        };
        assert!(rename.is_editing_project(project));
        assert!(!rename.is_editing_project(ProjectId::new(4)));
        assert_eq!(rename.placeholder().as_str(), "Bubble Shiba");
    }
}

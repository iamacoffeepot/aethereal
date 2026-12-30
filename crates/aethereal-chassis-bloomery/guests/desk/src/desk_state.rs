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

/// Saved open file viewer state scoped to a single project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectOpenFileEntry {
    pub project: StageId,
    pub path: Str,
    pub branch: Str,
    pub lines: Vec<Str>,
    pub markdown_rendered: bool,
}

/// Per-project open file viewer tabs so switching projects never leaks open code tabs across projects.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProjectOpenFiles {
    entries: Vec<ProjectOpenFileEntry>,
}

impl ProjectOpenFiles {
    /// Saves or replaces the open file state for `project`.
    pub fn save(&mut self, entry: ProjectOpenFileEntry) {
        if let Some(existing) = self.entries.iter_mut().find(|item| item.project == entry.project) {
            *existing = entry;
            return;
        }

        self.entries.push(entry);
    }

    /// Clears any saved open file for `project`.
    pub fn clear_for_project(&mut self, project: StageId) {
        self.entries.retain(|item| item.project != project);
    }

    /// Looks up the saved open file for `project`, if any.
    #[must_use]
    pub fn get_for_project(&self, project: StageId) -> Option<&ProjectOpenFileEntry> {
        self.entries.iter().find(|item| item.project == project)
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
}

#[cfg(test)]
mod scoping_and_undo_tests {
    use super::{
        ArchiveUndoToast, OpenSwarmTarget, ProjectClickTracker, ProjectOpenFileEntry, ProjectOpenFiles,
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
    fn project_open_files_isolates_open_tabs_per_project() {
        // Catches Void's open Cargo.toml tab leaking into a new Blank project.
        let mut files = ProjectOpenFiles::default();
        let blank_project = StageId::Project(ProjectId::new(1));

        files.save(ProjectOpenFileEntry {
            project: StageId::Void,
            path: Str::from_static("Cargo.toml"),
            branch: Str::from_static("engine/deployed"),
            lines: vec![Str::from_static("[workspace]")],
            markdown_rendered: true,
        });

        assert!(files.get_for_project(StageId::Void).is_some());
        assert!(files.get_for_project(blank_project).is_none());

        files.clear_for_project(StageId::Void);
        assert!(files.get_for_project(StageId::Void).is_none());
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

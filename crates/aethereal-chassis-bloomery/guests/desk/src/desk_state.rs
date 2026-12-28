//! Explicit non-nullable state machines owned by [`crate::Desk`], replacing paired `Option`/`bool` fields.

use crate::canvas::{DockAnchor, Stroke};
use crate::items::EffortLevel;
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_stage::{AgentId, ProjectId, StageId, StageRect};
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
    pub profile: Str,
    pub model: SessionModelChoice,
    pub effort: EffortLevel,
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
}

impl InlineAgentRename {
    #[must_use]
    pub const fn is_editing(&self) -> bool {
        matches!(self, Self::Editing { .. })
    }

    #[must_use]
    pub fn draft(&self) -> &str {
        match self {
            Self::Idle => "",
            Self::Editing { draft, .. } => draft.as_str(),
        }
    }

    pub fn set_draft(&mut self, next: Str) {
        if let Self::Editing { draft, .. } = self {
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

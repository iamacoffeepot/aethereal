//! Explicit non-nullable state machines owned by [`crate::Desk`], replacing paired `Option`/`bool` fields.

use crate::canvas::{DockAnchor, Stroke};
use aethereal_bloomery_stage::StageRect;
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
        stage: Str,
        frames: u32,
    },
}

impl StepPending {
    pub const fn is_active(&self) -> bool {
        matches!(self, Self::Stepping { .. })
    }

    pub fn enqueue(&mut self, stage: Str, remaining: u32) {
        if let Self::Stepping { stage: current, frames } = self {
            if current == &stage {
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

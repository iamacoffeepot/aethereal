#![allow(clippy::suboptimal_flops, reason = "procedural canvas rendering prioritizes readability over FMA")]

//! Full-viewport transparent markup & introspection canvas for `Desk`: supports freehand `Pen`, crisp
//! `Arrow`, outline `Box`, spatial `Pick` pins (`:pin_N:`), and `Inspect` X-ray element/actor introspection (`Alt` or
//! toolbar button) showing live metadata tags and inserting structured `:actor/element:` references into the prompt.

mod chrome;
mod inspect;
mod markup;

pub use aethereal_bloomery_views::{PickPin, PinTarget, Stroke};
pub use chrome::{DrawerDragHandle, GripHandle, GripState, NoState, ResizeHandle, TitlebarDrag, WindowResizeEdge};
pub use inspect::{HoveredInspect, InspectOverlay};
pub use markup::MarkupCanvas;

use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::Colour;
use aethereal_window::ResizeDirection;

/// Four luminous Bloomery annotation ink colours (linear light): Sakura Rose, Iris Violet, Jade Mint, Warm Gold.
pub const INKS: [Colour; 4] = [
    Colour::opaque(0.672, 0.102, 0.274), // Sakura Rose (#d65a8f)
    Colour::opaque(0.386, 0.258, 0.955), // Iris Violet (#a78bfa)
    Colour::opaque(0.034, 0.651, 0.328), // Jade Mint (#34d399)
    Colour::opaque(0.955, 0.521, 0.019), // Warm Gold (#fbbf24)
];

/// Typed pointer events raised by [`InspectOverlay`] for X-Ray hover and picking.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.inspect_action")]
pub enum InspectAction {
    Hover(Vec2),
    Leave,
    Pick(Vec2),
}

/// Typed pointer events raised by [`MarkupCanvas`] for stage clicks, spatial pins, and pen/arrow/box strokes.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.stage_canvas_action")]
pub enum StageCanvasAction {
    StageClick,
    Pin(Vec2),
    StrokeDown(Vec2),
    StrokeMove(Vec2),
    StrokeUp(Vec2),
}

/// Typed 2D drag events raised by [`GripHandle`] and [`DrawerDragHandle`].
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.drag_action")]
pub enum DragAction {
    Down(Vec2),
    Move(Vec2),
    Up(Vec2),
    Reset,
}

/// Typed horizontal resize events raised by [`ResizeHandle`].
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.resize_action")]
pub enum ResizeAction {
    Down(f32),
    Move(f32),
    Up(f32),
    Reset,
}

/// Typed window chrome events raised by [`TitlebarDrag`] and [`WindowResizeEdge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.window_chrome_action")]
pub enum WindowChromeAction {
    Drag,
    ToggleMaximize,
    Resize(ResizeDirection),
}

/// Active interaction mode on the desk's markup & introspection canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.tool_mode")]
pub enum ToolMode {
    /// Normal pointer pass-through to the workspace board.
    #[default]
    None,
    /// Freehand ink pen.
    Pen,
    /// Directed annotation arrow.
    Arrow,
    /// Outline selection box.
    Box,
    /// Spatial pin: hover reticle + click drops a numbered `:pin_N:` marker and inserts its token into the prompt.
    Pick,
    /// X-ray introspection mode (`Alt` or toolbar button): highlights UI / actor layers with type & coordinate
    /// metadata and inserts a structured `:ref:` identifier on click.
    Inspect,
}

impl ToolMode {
    /// Whether this mode captures pointer events on the viewport canvas.
    #[must_use]
    pub const fn captures(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Whether this mode is one of the three paint tools (`Pen`, `Arrow`, `Box`).
    #[must_use]
    pub const fn is_paint(self) -> bool {
        matches!(self, Self::Pen | Self::Arrow | Self::Box)
    }
}

/// Per-widget pointer tracking state for [`MarkupCanvas`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "bloomery.canvas_state")]
pub enum CanvasState {
    #[default]
    Idle,
    Drawing {
        last: Vec2,
    },
    Hovering {
        at: Vec2,
    },
}

/// Six flex-grid docking anchors where the composer bar & chat column can snap cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.dock_anchor")]
pub enum DockAnchor {
    #[default]
    BottomCenter,
    BottomLeft,
    BottomRight,
    TopCenter,
    LeftCenter,
    RightCenter,
}

impl DockAnchor {
    /// All six flex-grid slots in display order.
    pub const ALL: [Self; 6] =
        [Self::TopCenter, Self::LeftCenter, Self::RightCenter, Self::BottomLeft, Self::BottomCenter, Self::BottomRight];

    /// Human-readable slot name shown inside the magnetic snap target during drag.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::BottomCenter => "Bottom Center",
            Self::BottomLeft => "Bottom Left",
            Self::BottomRight => "Bottom Right",
            Self::TopCenter => "Top Center (chat below)",
            Self::LeftCenter => "Left Rail",
            Self::RightCenter => "Right Rail",
        }
    }

    /// Whether chat messages should flow BELOW the composer bar instead of rising above it.
    #[must_use]
    pub const fn chat_below(self) -> bool {
        matches!(self, Self::TopCenter)
    }

    /// Computes the nearest flex-grid anchor for logical pointer coordinate `pt` within viewport `(vw, vh)`.
    #[must_use]
    pub fn nearest(pt: Vec2, vw: f32, vh: f32) -> Self {
        let nx = (pt.x / vw.max(1.0)).clamp(0.0, 1.0);
        let ny = (pt.y / vh.max(1.0)).clamp(0.0, 1.0);
        if ny < 0.28 {
            Self::TopCenter
        } else if ny > 0.66 {
            if nx < 0.34 {
                Self::BottomLeft
            } else if nx > 0.66 {
                Self::BottomRight
            } else {
                Self::BottomCenter
            }
        } else if nx < 0.38 {
            Self::LeftCenter
        } else if nx > 0.62 {
            Self::RightCenter
        } else {
            Self::BottomCenter
        }
    }

    /// Target preview card rectangle in screen pixels for this anchor inside `viewport`.
    pub fn preview_rect(self, viewport: Rect2, scale: f32) -> Rect2 {
        let s = scale.max(0.001);
        let (gx, gt, gb) = dock_gutters(viewport.width() / s, viewport.height() / s);
        let pad_x = gx * scale;
        let pad_top = gt * scale;
        let pad_bottom = gb * scale;
        let usable_w = (viewport.width() - pad_x * 2.0).max(200.0);
        let slot_max_w = ((usable_w - 24.0 * scale) / 3.0).max(160.0 * scale);
        let card_w = (580.0 * scale).min(slot_max_w).min(usable_w);
        let card_h = 96.0 * scale;
        let cx = viewport.min.x + (viewport.width() - card_w) * 0.5;
        let cy = viewport.min.y + (viewport.height() - card_h) * 0.5;
        let x = match self {
            Self::BottomLeft | Self::LeftCenter => viewport.min.x + pad_x,
            Self::BottomRight | Self::RightCenter => viewport.max.x - pad_x - card_w,
            Self::BottomCenter | Self::TopCenter => cx,
        };
        let y = match self {
            Self::TopCenter => viewport.min.y + pad_top,
            Self::LeftCenter | Self::RightCenter => cy,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => viewport.max.y - pad_bottom - card_h,
        };
        Rect2 { min: Vec2::new(x, y), max: Vec2::new(x + card_w, y + card_h) }
    }
}

/// Generous outer breathing gutters `(horizontal, top, bottom)` in logical pixels so docked elements and magnetic
/// snap slots never crowd or suffocate against the window edges.
#[must_use]
pub fn dock_gutters(vw: f32, vh: f32) -> (f32, f32, f32) {
    let gx = if vw > 100.0 {
        (vw * 0.055).clamp(48.0, 112.0)
    } else {
        64.0
    };
    let gt = if vh > 100.0 {
        (vh * 0.04).clamp(32.0, 52.0)
    } else {
        36.0
    };
    let gb = if vh > 100.0 {
        (vh * 0.03).clamp(26.0, 40.0)
    } else {
        32.0
    };
    (gx, gt, gb)
}

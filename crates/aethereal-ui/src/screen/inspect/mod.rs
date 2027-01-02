//! First-class layout introspection, deterministic UX auditing, and synthetic sandbox input for [`Screen`]
//! (ADR-0056).
//!
//! Every screen built with `#[actor(with(aethereal_ui::screen))]` handles [`InspectScreen`] and [`SandboxInput`]
//! automatically, whether mounted on a live window (`Frame::Main`) or an offscreen GPU texture (`Frame::Texture`).

mod audit;
mod dispatch;
#[cfg(test)]
mod tests;
mod verify;

pub use verify::{
    AuditLevel, DEFAULT_LAYOUT_SHIFT_TOLERANCE_PIXELS, LayoutShift, LayoutShiftKind, PopupDismiss, ScreenDriver,
    UiInvariantError, assert_disabled_inert, assert_focus_shown, assert_interactive_hover, assert_lands,
    assert_no_layout_shift, assert_popup_dismisses, assert_screen_clean, check_disabled_inert, check_focus_shown,
    check_interactive_hover, check_lands, check_no_layout_shift, check_popup_dismisses, check_screen_clean,
};

use super::Screen;
use super::input::Heard;
use crate::input::First;
use aethereal_actor::{ProtocolRef, Time, protocol};
use aethereal_data::{Plain, Str};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::inspect::SourceLocation;
use aethereal_window::Hearer;

/// Asks a [`Screen`] for its laid-out widget tree and automatic UX/layout audit findings.
///
/// Setting `focus_path` to a canonical [`KeyPath`](crate::KeyPath) string (as returned by X-ray or a prior inspection)
/// scopes both `nodes` and `findings` to that widget and its descendants.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.inspect_screen")]
pub struct InspectScreen {
    pub focus_path: Option<Str>,
    pub include_non_interactive: bool,
}

impl Default for InspectScreen {
    fn default() -> Self {
        Self { focus_path: None, include_non_interactive: true }
    }
}

/// Snapshot of a [`Screen`]'s laid-out nodes and deterministic UX/layout audit findings.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.screen_inspected")]
pub struct ScreenInspected {
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub ui_scale: f32,
    pub focused_path: Option<Str>,
    pub node_count: u32,
    pub nodes: Vec<InspectedNode>,
    pub findings: Vec<LayoutFinding>,
}

/// Whether a laid-out widget is completely visible, partially clipped, or completely offscreen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.node_visibility")]
pub enum NodeVisibility {
    Full,
    Clipped,
    Offscreen,
}

/// One laid-out widget in [`ScreenInspected`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.inspected_node")]
pub struct InspectedNode {
    pub path: Str,
    pub name: Option<Str>,
    pub text: Str,
    pub rect: Rect2,
    pub visible: Rect2,
    pub visibility: NodeVisibility,
    pub interactive: bool,
    pub is_scroll: bool,
    pub source: Option<SourceLocation>,
}

/// Category of deterministic UX/layout defect detected on a laid-out [`Screen`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.layout_finding_kind")]
pub enum LayoutFindingKind {
    /// A non-scroll-contained widget extends past the screen viewport bounds.
    ViewportOverflow,
    /// A non-scroll-contained visible widget or text box is clipped by its parent clip box.
    ClippedContent,
    /// Two non-nested interactive hit targets overlap significantly in the same layer.
    OverlappingInteractive,
    /// An interactive widget laid out with zero width or zero height and cannot be clicked.
    ZeroSizeInteractive,
    /// A visible interactive widget is smaller than the minimum comfortable pointer target size.
    SmallHitTarget,
    /// An open interactive popup surface blends into the surface beneath it without distinct elevation fill or border.
    PopupSurfaceBlend,
    /// Visible text has insufficient foreground-to-background luminance contrast against its effective opaque surface.
    LowContrastText,
    /// A visible non-empty text widget laid out with zero width or zero height.
    CollapsedText,
    /// A non-scroll-contained child container or widget extends past its parent container's bounds.
    ParentOverflow,
}

/// Severity of one [`LayoutFinding`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.layout_severity")]
pub enum LayoutSeverity {
    Error,
    Warning,
}

/// One deterministic layout or UX defect flagged by [`Screen::inspect`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.layout_finding")]
pub struct LayoutFinding {
    pub kind: LayoutFindingKind,
    pub severity: LayoutSeverity,
    pub path: Str,
    pub other_path: Option<Str>,
    pub rect: Rect2,
    pub detail: Str,
}

/// Synthetic pointer, wheel, or keyboard action delivered directly to a [`Screen`] without touching an OS window.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.sandbox_input")]
pub struct SandboxInput {
    pub action: SandboxAction,
}

/// One synthetic interaction performed on a [`Screen`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.sandbox_action")]
pub enum SandboxAction {
    /// Moves to and clicks the top-most hit target at `at` (in screen pixels).
    ClickAt { at: Vec2 },
    /// Finds the visible hit box for `path`, aims at its center, and clicks through normal top-most hit resolution.
    ClickPath { path: Str },
    /// Finds the visible hit box for `path`, aims at its center, and hovers through normal top-most hit resolution.
    HoverPath { path: Str },
    /// Finds the first visible interactive widget whose `name` or extracted label text matches `text` (trimmed),
    /// aims at its center, and clicks through normal top-most hit resolution.
    ClickLabel { text: Str },
    /// Finds the first visible interactive widget whose `name` or extracted label text matches `text` (trimmed),
    /// aims at its center, and hovers through normal top-most hit resolution.
    HoverLabel { text: Str },
    /// Moves the pointer to `at` (in screen pixels) without pressing a button.
    HoverAt { at: Vec2 },
    /// Presses the primary pointer at `from`, drags through `steps` interpolated moves (default 4) to `to`, and releases.
    Drag { from: Vec2, to: Vec2, steps: Option<u32> },
    /// Sends a mouse wheel delta at `at` (in screen pixels), bubbling through stacked hit targets such as scrolls.
    WheelAt { at: Vec2, delta: Vec2 },
    /// Presses and releases one keyboard key (`code` and `key` as W3C UI Events names).
    Key { code: Str, key: Str },
    /// Types UTF-8 text into the currently focused widget.
    TypeText { text: Str },
}

/// Outcome of applying one [`SandboxInput`] to a [`Screen`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.sandbox_input_applied")]
pub struct SandboxInputApplied {
    pub hit_path: Option<Str>,
    pub hit_point: Option<Vec2>,
    pub focused_path: Option<Str>,
    pub applied: bool,
    pub raised_events: u32,
}

/// Protocol spoken by every [`Screen`] actor for live and offscreen inspection and synthetic input driving.
#[protocol(
    InspectScreen(answers = ScreenInspected),
    SandboxInput(answers = SandboxInputApplied),
)]
pub struct Sandboxable;

impl Screen {
    /// Inspects the screen's most recent laid-out tree and runs deterministic UX/layout checks.
    #[must_use]
    pub fn inspect(&self, request: &InspectScreen) -> ScreenInspected {
        audit::inspect_screen(self, request)
    }

    /// Resolves and applies one synthetic [`SandboxInput`] directly against this screen's hit boxes and key entries.
    pub fn sandbox_input(
        &mut self,
        input: SandboxInput,
        first: &[First],
        me: ProtocolRef<Hearer>,
        now: Time,
    ) -> (SandboxInputApplied, Vec<Heard>) {
        dispatch::apply_sandbox_input(self, input, first, me, now)
    }
}

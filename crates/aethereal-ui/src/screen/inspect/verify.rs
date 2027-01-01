//! Reusable behavioral and layout UI invariant verifiers built on [`Screen::inspect`] and [`SandboxInput`].
//!
//! Each check returns a structured [`Result`] (`check_*`) and ships a concise `assert_*` wrapper that formats rich,
//! human-readable diagnostics on failure. Every interactive check is generic over [`ScreenDriver`], which [`Screen`]
//! implements directly and actor-harness screen tests can implement in a few lines.

use super::dispatch::{collect_hit_targets, top_hit_at};
use super::{
    InspectScreen, InspectedNode, LayoutFinding, LayoutSeverity, NodeVisibility, SandboxAction, SandboxInput,
    SandboxInputApplied, ScreenInspected,
};
use crate::fonts::Texts;
use crate::screen::{Last, Screen};
use crate::tree::KeyPath;
use crate::widget::{Draws, Focused, Lit};
use aethereal_actor::{ProtocolRef, SeatNumber, Seated, Time};
use aethereal_data::{ActorId, Str};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_window::{Cursor, Hearer};
use core::error::Error;
use core::fmt::{self, Write as _};

/// Default bounding-rect tolerance used by [`assert_no_layout_shift`], in logical pixels.
pub const DEFAULT_LAYOUT_SHIFT_TOLERANCE_PIXELS: f32 = 0.5;

/// Pointer coordinate strictly outside any viewport (`[0, width) x [0, height)`) used to trigger `PointerLeft`.
const OFF_VIEWPORT_POINT: Vec2 = Vec2::new(-1.0, -1.0);

/// Strictness level applied when checking [`Screen::inspect`] audit findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuditLevel {
    /// Rejects both [`LayoutSeverity::Error`] and [`LayoutSeverity::Warning`] findings.
    #[default]
    Strict,
    /// Rejects only [`LayoutSeverity::Error`] findings, allowing warnings.
    ErrorsOnly,
}

impl AuditLevel {
    const fn includes(self, severity: LayoutSeverity) -> bool {
        match self {
            Self::Strict => true,
            Self::ErrorsOnly => matches!(severity, LayoutSeverity::Error),
        }
    }
}

/// How an open popup is expected to dismiss during [`check_popup_dismisses`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupDismiss {
    /// Press and release the `Escape` key.
    Escape,
    /// Click an uncovered point inside the viewport outside the popup rectangle.
    OutsideClick,
    /// Move the pointer off the popup and its trigger so hover popups receive `PointerLeft`.
    PointerLeave,
}

/// Reason a tracked node failed [`check_no_layout_shift`].
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutShiftKind {
    /// Absent from the `before` snapshot.
    MissingBefore,
    /// Absent from the `after` snapshot.
    MissingAfter,
    /// Absent from both snapshots.
    MissingBoth,
    /// Moved or resized beyond `tolerance_pixels` (deltas in logical pixels).
    Moved {
        before: Rect2,
        after: Rect2,
        delta_x_pixels: f32,
        delta_y_pixels: f32,
        delta_width_pixels: f32,
        delta_height_pixels: f32,
    },
}

/// One node that disappeared or shifted beyond tolerance between two [`ScreenInspected`] snapshots.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutShift {
    pub path: Str,
    pub kind: LayoutShiftKind,
}

impl fmt::Display for LayoutShift {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            LayoutShiftKind::MissingBefore => write!(f, "`{}`: missing from `before` snapshot", self.path),
            LayoutShiftKind::MissingAfter => write!(f, "`{}`: missing from `after` snapshot", self.path),
            LayoutShiftKind::MissingBoth => write!(f, "`{}`: missing from both snapshots", self.path),
            LayoutShiftKind::Moved {
                before,
                after,
                delta_x_pixels,
                delta_y_pixels,
                delta_width_pixels,
                delta_height_pixels,
            } => write!(
                f,
                "`{}` shifted by (dx={delta_x_pixels:+.2}px, dy={delta_y_pixels:+.2}px, \
                 dw={delta_width_pixels:+.2}px, dh={delta_height_pixels:+.2}px) \
                 [before=({:.1},{:.1} {:.1}x{:.1}) -> after=({:.1},{:.1} {:.1}x{:.1})]",
                self.path,
                before.min.x,
                before.min.y,
                before.width(),
                before.height(),
                after.min.x,
                after.min.y,
                after.width(),
                after.height(),
            ),
        }
    }
}

/// Structured failure returned by the behavioral UI invariant checks.
#[derive(Debug, Clone, PartialEq)]
pub enum UiInvariantError {
    /// One or more [`Screen::inspect`] findings violated the requested [`AuditLevel`].
    AuditFindings { findings: Vec<LayoutFinding> },
    /// One or more nodes moved, resized, or disappeared across a state transition.
    LayoutShifts { shifts: Vec<LayoutShift> },
    /// Target node could not be located in the current [`ScreenInspected`] snapshot.
    NodeNotFound { path: Str },
    /// Target node is completely offscreen or has an empty visible rectangle.
    NodeNotVisible { path: Str, visibility: NodeVisibility },
    /// Nothing was there to take the action, or text was typed with the focus nowhere.
    NothingHit { action: SandboxAction },
    /// A click aimed at the node landed on another that covers it.
    ClickObstructed { path: Str, hit_path: Option<Str> },
    /// Expected an interactive node (`interactive == true`), but it reported `interactive == false`.
    NodeNotInteractive { path: Str },
    /// Moving the pointer over the node center did not hit the node or any of its descendants.
    HoverObstructed { path: Str, hit_path: Option<Str> },
    /// Hovering an interactive node produced neither a non-default cursor nor hover draw/state feedback.
    MissingHoverFeedback { path: Str, hit_path: Str },
    /// The click meant to give a widget the focus gave none.
    NothingFocused,
    /// A widget Tab reaches drew the same with the focus on it as without.
    FocusNotShown { path: Str },
    /// Disabled node reported `interactive == true` in [`Screen::inspect`].
    DisabledReportedInteractive { path: Str },
    /// Moving over a disabled node displayed a non-default pointer cursor.
    DisabledNonDefaultCursor { path: Str, cursor: Cursor },
    /// Clicking a disabled node raised one or more widget events.
    DisabledRaisedEvents { path: Str, event_count: u32 },
    /// Applying the popup's open action did not make `path` visible.
    PopupDidNotOpen { path: Str },
    /// Applying `dismiss` left the popup visible.
    PopupDidNotDismiss { path: Str, dismiss: PopupDismiss },
}

impl fmt::Display for UiInvariantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuditFindings { findings } => write!(f, "{}", format_findings(findings)),
            Self::LayoutShifts { shifts } => write!(f, "{}", format_shifts(shifts)),
            Self::NodeNotFound { path } => write!(f, "UI invariant failed: node `{path}` not found in screen snapshot"),
            Self::NodeNotVisible { path, visibility } => {
                write!(f, "UI invariant failed: node `{path}` is not visible (visibility={visibility:?})")
            }
            Self::NothingHit { action } => {
                write!(f, "UI invariant failed: nothing was there to take {action:?}")
            }
            Self::ClickObstructed { path, hit_path } => write!(
                f,
                "UI invariant failed: clicking `{path}` was obstructed (top hit was {:?})",
                hit_path.as_deref(),
            ),
            Self::NodeNotInteractive { path } => {
                write!(f, "UI invariant failed: node `{path}` reported interactive=false")
            }
            Self::HoverObstructed { path, hit_path } => write!(
                f,
                "UI invariant failed: hovering `{path}` was obstructed (top hit was {:?})",
                hit_path.as_deref(),
            ),
            Self::MissingHoverFeedback { path, hit_path } => write!(
                f,
                "UI invariant failed: interactive node `{path}` (hit `{hit_path}`) gave neither a non-default cursor \
                 nor hover draw/state feedback",
            ),
            Self::NothingFocused => write!(f, "UI invariant failed: the click to start from gave no widget the focus"),
            Self::FocusNotShown { path } => {
                write!(f, "UI invariant failed: node `{path}` takes the focus from Tab and draws nothing to show it")
            }
            Self::DisabledReportedInteractive { path } => {
                write!(f, "UI invariant failed: disabled node `{path}` reported interactive=true")
            }
            Self::DisabledNonDefaultCursor { path, cursor } => write!(
                f,
                "UI invariant failed: disabled node `{path}` showed cursor {cursor:?} instead of Cursor::Default",
            ),
            Self::DisabledRaisedEvents { path, event_count } => write!(
                f,
                "UI invariant failed: clicking disabled node `{path}` raised {event_count} event(s), expected 0",
            ),
            Self::PopupDidNotOpen { path } => {
                write!(f, "UI invariant failed: popup `{path}` did not become visible after open action")
            }
            Self::PopupDidNotDismiss { path, dismiss } => {
                write!(f, "UI invariant failed: popup `{path}` remained visible after {dismiss:?}")
            }
        }
    }
}

impl Error for UiInvariantError {}

/// Drives a [`Screen`] for behavioral UI invariant checks, either directly (`&mut Screen`) or through a test harness.
pub trait ScreenDriver {
    /// Borrows the current laid-out [`Screen`] for inspection.
    fn screen(&mut self) -> &Screen;

    /// Delivers one synthetic [`SandboxAction`], settles any resulting layout/render turns, and returns the outcome.
    fn drive(&mut self, action: SandboxAction) -> SandboxInputApplied;
}

impl ScreenDriver for Screen {
    fn screen(&mut self) -> &Screen {
        self
    }

    fn drive(&mut self, action: SandboxAction) -> SandboxInputApplied {
        let (applied, _) = self.sandbox_input(SandboxInput { action }, &[], synthetic_hearer(), Time::ZERO);
        self.settle_for_verify();
        applied
    }
}

/// Inspects `screen` and ensures zero [`LayoutFinding`]s at or above `level`.
///
/// Returns the full [`ScreenInspected`] snapshot on success so callers can chain geometry or path lookups without
/// re-inspecting.
pub fn check_screen_clean(screen: &Screen, level: AuditLevel) -> Result<ScreenInspected, Vec<LayoutFinding>> {
    let inspected = screen.inspect(&InspectScreen::default());
    let failed: Vec<LayoutFinding> =
        inspected.findings.iter().filter(|finding| level.includes(finding.severity)).cloned().collect();
    if failed.is_empty() {
        Ok(inspected)
    } else {
        Err(failed)
    }
}

/// Asserts that `screen` passes [`check_screen_clean`] at [`AuditLevel::Strict`], returning the [`ScreenInspected`]
/// snapshot on success.
///
/// # Panics
///
/// Panics with formatted finding diagnostics if [`Screen::inspect`] reports any warning or error.
#[track_caller]
#[allow(clippy::must_use_candidate, reason = "callers may assert cleanliness without needing the returned snapshot")]
pub fn assert_screen_clean(screen: &Screen) -> ScreenInspected {
    match check_screen_clean(screen, AuditLevel::Strict) {
        Ok(inspected) => inspected,
        Err(findings) => panic!("{}", format_findings(&findings)),
    }
}

/// Verifies every node named in `paths` exists in both `before` and `after` and did not move or resize by more than
/// `tolerance_pixels`.
///
/// Each entry in `paths` matches first by exact canonical [`KeyPath`], then by exact node `name`, and finally by exact
/// node `text` (deepest match).
pub fn check_no_layout_shift(
    before: &ScreenInspected,
    after: &ScreenInspected,
    paths: &[&str],
    tolerance_pixels: f32,
) -> Result<(), Vec<LayoutShift>> {
    let mut shifts = Vec::new();

    for &selector in paths {
        let before_node = find_node(before, selector);
        let after_node = find_node(after, selector);
        match (before_node, after_node) {
            (None, None) => {
                shifts.push(LayoutShift { path: Str::copy_str(selector), kind: LayoutShiftKind::MissingBoth });
            }
            (None, Some(_)) => {
                shifts.push(LayoutShift { path: Str::copy_str(selector), kind: LayoutShiftKind::MissingBefore });
            }
            (Some(_), None) => {
                shifts.push(LayoutShift { path: Str::copy_str(selector), kind: LayoutShiftKind::MissingAfter });
            }
            (Some(b), Some(a)) => {
                let origin_delta = a.rect.min - b.rect.min;
                let delta_width_pixels = a.rect.width() - b.rect.width();
                let delta_height_pixels = a.rect.height() - b.rect.height();
                let moved = origin_delta.x.abs() > tolerance_pixels
                    || origin_delta.y.abs() > tolerance_pixels
                    || delta_width_pixels.abs() > tolerance_pixels
                    || delta_height_pixels.abs() > tolerance_pixels;
                if moved {
                    shifts.push(LayoutShift {
                        path: Str::copy_str(selector),
                        kind: LayoutShiftKind::Moved {
                            before: b.rect,
                            after: a.rect,
                            delta_x_pixels: origin_delta.x,
                            delta_y_pixels: origin_delta.y,
                            delta_width_pixels,
                            delta_height_pixels,
                        },
                    });
                }
            }
        }
    }

    if shifts.is_empty() {
        Ok(())
    } else {
        Err(shifts)
    }
}

/// Asserts that every node in `paths` stayed within [`DEFAULT_LAYOUT_SHIFT_TOLERANCE_PIXELS`] (`0.5` px) between
/// `before` and `after`.
///
/// # Panics
///
/// Panics with exact per-node pixel deltas if any tracked node disappeared or moved/resized past tolerance.
#[track_caller]
pub fn assert_no_layout_shift(before: &ScreenInspected, after: &ScreenInspected, paths: &[&str]) {
    if let Err(shifts) = check_no_layout_shift(before, after, paths, DEFAULT_LAYOUT_SHIFT_TOLERANCE_PIXELS) {
        panic!("{}", format_shifts(&shifts));
    }
}

/// Delivers `action` and verifies that it landed: that something was there to take it, that a click or hover aimed at a
/// path reached that widget or one within it rather than one that covers it, and that typed text had a focused widget
/// to go to.
///
/// [`SandboxInputApplied`] only reports these, so a test that drives a screen without reading it goes on to check a
/// screen its input never reached.
pub fn check_lands<D: ScreenDriver + ?Sized>(
    driver: &mut D,
    action: SandboxAction,
) -> Result<SandboxInputApplied, UiInvariantError> {
    let outcome = driver.drive(action.clone());
    let reached = |path: &Str| outcome.hit_path.as_ref().is_some_and(|hit| path_is_same_or_descendant(hit, path));

    match action {
        _ if !outcome.applied => Err(UiInvariantError::NothingHit { action }),
        SandboxAction::TypeText { .. } if outcome.focused_path.is_none() => {
            Err(UiInvariantError::NothingHit { action })
        }
        SandboxAction::ClickPath { path } if !reached(&path) => {
            Err(UiInvariantError::ClickObstructed { path, hit_path: outcome.hit_path })
        }
        SandboxAction::HoverPath { path } if !reached(&path) => {
            Err(UiInvariantError::HoverObstructed { path, hit_path: outcome.hit_path })
        }
        _ => Ok(outcome),
    }
}

/// Delivers `action`, and asserts that it landed where it was aimed.
///
/// # Panics
///
/// Panics if [`check_lands`] fails for `action`.
#[track_caller]
#[allow(clippy::must_use_candidate, reason = "callers may drive a screen without needing the outcome")]
pub fn assert_lands<D: ScreenDriver + ?Sized>(driver: &mut D, action: SandboxAction) -> SandboxInputApplied {
    match check_lands(driver, action) {
        Ok(outcome) => outcome,
        Err(error) => panic!("{error}"),
    }
}

/// Verifies that the visible interactive node at `path` provides tangible hover feedback (non-default cursor,
/// hover draw invalidation, or widget state transition) when the pointer moves over its center.
pub fn check_interactive_hover<D: ScreenDriver + ?Sized>(driver: &mut D, path: &str) -> Result<(), UiInvariantError> {
    let before = driver.screen().inspect(&InspectScreen::default());
    let Some(node) = find_node(&before, path) else {
        return Err(UiInvariantError::NodeNotFound { path: Str::copy_str(path) });
    };
    if !is_visible(node) {
        return Err(UiInvariantError::NodeNotVisible { path: node.path.clone(), visibility: node.visibility });
    }
    if !node.interactive {
        return Err(UiInvariantError::NodeNotInteractive { path: node.path.clone() });
    }

    let node_path = node.path.clone();
    let center = rect_center(node.visible);

    // Clear any pre-existing hover on the target so we observe a clean enter transition.
    if is_path_reached(driver.screen(), node_path.as_str()) {
        let _ = driver.drive(SandboxAction::HoverAt { at: OFF_VIEWPORT_POINT });
    }

    let state_before = widget_state_bytes(driver.screen(), node_path.as_str());
    let applied = driver.drive(SandboxAction::HoverAt { at: center });

    let Some(hit_path) = applied.hit_path else {
        return Err(UiInvariantError::HoverObstructed { path: node_path, hit_path: None });
    };
    if !path_is_same_or_descendant(hit_path.as_str(), node_path.as_str()) {
        return Err(UiInvariantError::HoverObstructed { path: node_path, hit_path: Some(hit_path) });
    }

    let cursor = resolved_cursor_at(driver.screen(), center, hit_path.as_str());
    let has_cursor = cursor != Cursor::Default;
    let has_draw_feedback = hover_affects_draw_for_str(driver.screen(), hit_path.as_str());
    let state_after = widget_state_bytes(driver.screen(), node_path.as_str());
    let has_state_change = state_after != state_before;

    let _ = driver.drive(SandboxAction::HoverAt { at: OFF_VIEWPORT_POINT });

    if has_cursor || has_draw_feedback || has_state_change {
        Ok(())
    } else {
        Err(UiInvariantError::MissingHoverFeedback { path: node_path, hit_path })
    }
}

/// Asserts that the visible interactive node at `path` provides hover feedback when pointed at.
///
/// # Panics
///
/// Panics if [`check_interactive_hover`] fails for `path`.
#[track_caller]
pub fn assert_interactive_hover<D: ScreenDriver + ?Sized>(driver: &mut D, path: &str) {
    if let Err(error) = check_interactive_hover(driver, path) {
        panic!("{error}");
    }
}

/// Gives the focus to a widget with `start`, a click on one, as a screen with no focus takes no Tab, then presses Tab
/// until the focus comes back to where it has been, and verifies that each widget it stops at draws otherwise with the
/// focus than without, as the focus ring ([`ring`](crate::widgets::ring)) does. Returns the stops' paths, in order, so a
/// caller can say which it expected.
pub fn check_focus_shown<D: ScreenDriver + ?Sized>(
    driver: &mut D,
    start: SandboxAction,
) -> Result<Vec<Str>, UiInvariantError> {
    if driver.drive(start).focused_path.is_none() {
        return Err(UiInvariantError::NothingFocused);
    }

    let mut stops = Vec::new();
    loop {
        let applied = driver.drive(SandboxAction::Key { code: Str::from_static("Tab"), key: Str::from_static("Tab") });
        let Some(path) = applied.focused_path.filter(|path| !stops.contains(path)) else {
            return Ok(stops);
        };
        if !draws_focus(driver.screen(), path.as_str()) {
            return Err(UiInvariantError::FocusNotShown { path });
        }
        stops.push(path);
    }
}

/// Asserts that every widget Tab reaches shows that it has the focus, returning their paths in order.
///
/// # Panics
///
/// Panics if [`check_focus_shown`] fails.
#[track_caller]
#[allow(clippy::must_use_candidate, reason = "callers may assert the focus shows without needing the stops")]
pub fn assert_focus_shown<D: ScreenDriver + ?Sized>(driver: &mut D, start: SandboxAction) -> Vec<Str> {
    match check_focus_shown(driver, start) {
        Ok(stops) => stops,
        Err(error) => panic!("{error}"),
    }
}

/// Verifies that the node at `path` is inert while disabled: it reports `interactive == false`, hovering its center
/// keeps [`Cursor::Default`], and clicking its center raises zero widget events.
pub fn check_disabled_inert<D: ScreenDriver + ?Sized>(driver: &mut D, path: &str) -> Result<(), UiInvariantError> {
    let inspected = driver.screen().inspect(&InspectScreen::default());
    let Some(node) = find_node(&inspected, path) else {
        return Err(UiInvariantError::NodeNotFound { path: Str::copy_str(path) });
    };
    if node.interactive {
        return Err(UiInvariantError::DisabledReportedInteractive { path: node.path.clone() });
    }
    if !is_visible(node) {
        return Err(UiInvariantError::NodeNotVisible { path: node.path.clone(), visibility: node.visibility });
    }

    let node_path = node.path.clone();
    let center = rect_center(node.visible);

    let hovered = driver.drive(SandboxAction::HoverAt { at: center });
    let hit_str = hovered.hit_path.as_deref().unwrap_or(node_path.as_str());
    let cursor = resolved_cursor_at(driver.screen(), center, hit_str);
    if cursor != Cursor::Default {
        let _ = driver.drive(SandboxAction::HoverAt { at: OFF_VIEWPORT_POINT });
        return Err(UiInvariantError::DisabledNonDefaultCursor { path: node_path, cursor });
    }

    let clicked = driver.drive(SandboxAction::ClickAt { at: center });
    let _ = driver.drive(SandboxAction::HoverAt { at: OFF_VIEWPORT_POINT });

    if clicked.raised_events > 0 {
        return Err(UiInvariantError::DisabledRaisedEvents { path: node_path, event_count: clicked.raised_events });
    }

    Ok(())
}

/// Asserts that the disabled node at `path` reports `interactive == false`, keeps [`Cursor::Default`], and raises zero
/// events when clicked.
///
/// # Panics
///
/// Panics if [`check_disabled_inert`] fails for `path`.
#[track_caller]
pub fn assert_disabled_inert<D: ScreenDriver + ?Sized>(driver: &mut D, path: &str) {
    if let Err(error) = check_disabled_inert(driver, path) {
        panic!("{error}");
    }
}

/// Verifies a popup lifecycle end-to-end: applies `open_action`, asserts `popup_path` becomes visible and passes
/// [`check_screen_clean`] at [`AuditLevel::Strict`], performs `dismiss`, and asserts `popup_path` is no longer visible.
pub fn check_popup_dismisses<D: ScreenDriver + ?Sized>(
    driver: &mut D,
    open_action: SandboxAction,
    popup_path: &str,
    dismiss: PopupDismiss,
) -> Result<(), UiInvariantError> {
    let open_point = match &open_action {
        SandboxAction::ClickAt { at } | SandboxAction::HoverAt { at } => Some(*at),
        _ => None,
    };
    let _ = driver.drive(open_action);

    let opened = driver.screen().inspect(&InspectScreen::default());
    let Some(popup_node) = find_node(&opened, popup_path) else {
        return Err(UiInvariantError::PopupDidNotOpen { path: Str::copy_str(popup_path) });
    };
    if !is_visible(popup_node) {
        return Err(UiInvariantError::PopupDidNotOpen { path: Str::copy_str(popup_path) });
    }
    let outside_point = pick_outside_point(&opened, popup_node, open_point);

    if let Err(findings) = check_screen_clean(driver.screen(), AuditLevel::Strict) {
        return Err(UiInvariantError::AuditFindings { findings });
    }

    let dismiss_action = match dismiss {
        PopupDismiss::Escape => {
            SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") }
        }
        PopupDismiss::OutsideClick => SandboxAction::ClickAt { at: outside_point },
        PopupDismiss::PointerLeave => SandboxAction::HoverAt { at: OFF_VIEWPORT_POINT },
    };
    let _ = driver.drive(dismiss_action);

    let after = driver.screen().inspect(&InspectScreen::default());
    if find_node(&after, popup_path).is_some_and(is_visible) {
        return Err(UiInvariantError::PopupDidNotDismiss { path: Str::copy_str(popup_path), dismiss });
    }

    // Leave pointer off-viewport after non-leave dismissals so repeated hover-open checks start cleanly.
    if dismiss != PopupDismiss::PointerLeave {
        let _ = driver.drive(SandboxAction::HoverAt { at: OFF_VIEWPORT_POINT });
    }

    Ok(())
}

/// Asserts that opening a popup via `open_action` makes `popup_path` visible with zero audit findings, and that
/// `dismiss` closes it cleanly.
///
/// # Panics
///
/// Panics if [`check_popup_dismisses`] fails for `popup_path`.
#[track_caller]
pub fn assert_popup_dismisses<D: ScreenDriver + ?Sized>(
    driver: &mut D,
    open_action: SandboxAction,
    popup_path: &str,
    dismiss: PopupDismiss,
) {
    if let Err(error) = check_popup_dismisses(driver, open_action, popup_path, dismiss) {
        panic!("{error}");
    }
}

fn find_node<'a>(report: &'a ScreenInspected, selector: &str) -> Option<&'a InspectedNode> {
    if let Some(exact) = report.nodes.iter().find(|node| node.path.as_str() == selector) {
        return Some(exact);
    }
    if let Some(named) = report.nodes.iter().find(|node| node.name.as_deref() == Some(selector)) {
        return Some(named);
    }

    report.nodes.iter().filter(|node| node.text.as_str() == selector).max_by_key(|node| node.path.len())
}

fn is_visible(node: &InspectedNode) -> bool {
    node.visibility != NodeVisibility::Offscreen && !node.visible.is_empty()
}

fn rect_center(rect: Rect2) -> Vec2 {
    Vec2::new((rect.min.x + rect.max.x) * 0.5, (rect.min.y + rect.max.y) * 0.5)
}

fn path_is_same_or_descendant(candidate: &str, ancestor: &str) -> bool {
    if candidate == ancestor {
        return true;
    }

    candidate.strip_prefix(ancestor).is_some_and(|rest| rest.starts_with('/'))
}

fn is_path_reached(screen: &Screen, target_path: &str) -> bool {
    screen.reached.iter().any(|reached| path_is_same_or_descendant(reached.format_str().as_str(), target_path))
}

fn find_key_path(screen: &Screen, path_str: &str) -> Option<KeyPath> {
    screen.unkept.placed.iter().find(|(path, _)| path.format_str().as_str() == path_str).map(|(path, _)| path.clone())
}

fn widget_state_bytes(screen: &Screen, path_str: &str) -> Vec<u8> {
    let Last::Built(tree) = &screen.unkept.last else {
        return Vec::new();
    };
    let Some(key_path) = find_key_path(screen, path_str) else {
        return Vec::new();
    };
    let Some(node) = tree.find(&key_path) else {
        return Vec::new();
    };

    screen.table.held(&key_path, node.widget().state_kind()).unwrap_or_default().to_vec()
}

fn hover_affects_draw_for_str(screen: &Screen, path_str: &str) -> bool {
    let Some(key_path) = find_key_path(screen, path_str) else {
        return false;
    };

    screen.hover_affects_draw(&key_path)
}

/// Whether the widget at `path_str`, drawn by itself as it stands, draws otherwise with the focus than without.
fn draws_focus(screen: &Screen, path_str: &str) -> bool {
    let Last::Built(tree) = &screen.unkept.last else {
        return false;
    };
    let placed = screen.unkept.placed.iter().find(|(path, _)| path.format_str().as_str() == path_str);
    let Some((key_path, laid)) = placed else {
        return false;
    };
    let Some(node) = tree.find(key_path) else {
        return false;
    };
    let state = screen.table.held(key_path, node.widget().state_kind()).unwrap_or_default();
    let mut texts = Texts::default();
    let mut drawn = |focused| {
        let mut pieces = Vec::new();
        let mut measuring = screen.unkept.fonts.measuring(&mut texts, laid.scale);
        let mut draws = Draws::new(&mut pieces, &mut measuring, focused, Lit::No);
        node.widget().draw(state, node.style(), laid, &mut draws);

        pieces
    };

    drawn(Focused::Visible) != drawn(Focused::No)
}

fn resolved_cursor_at(screen: &Screen, at: Vec2, hit_path: &str) -> Cursor {
    let targets = collect_hit_targets(screen);
    if let Some(target) = top_hit_at(&targets, at) {
        if target.cursor != Cursor::Default {
            return target.cursor.clone();
        }
    }

    let Last::Built(tree) = &screen.unkept.last else {
        return Cursor::Default;
    };
    let Some(key_path) = find_key_path(screen, hit_path) else {
        return Cursor::Default;
    };
    let Some(node) = tree.find(&key_path) else {
        return Cursor::Default;
    };
    let state = screen.table.held(&key_path, node.widget().state_kind()).unwrap_or_default();
    match node.widget().pointer(state) {
        Pointer::Blocks(cursor) | Pointer::Passes(cursor) => cursor,
        Pointer::Presses | Pointer::Ignores => Cursor::Default,
    }
}

fn pick_outside_point(report: &ScreenInspected, popup_node: &InspectedNode, open_point: Option<Vec2>) -> Vec2 {
    let width = report.viewport_width;
    let height = report.viewport_height;
    let margin = 2.0_f32.min(width * 0.25).min(height * 0.25);

    let mut avoid: Vec<Rect2> = vec![popup_node.rect];
    let mut cursor_path = popup_node.path.as_str();
    while let Some((parent, _)) = cursor_path.rsplit_once('/') {
        if let Some(ancestor) = report.nodes.iter().find(|n| n.path.as_str() == parent) {
            let full_viewport = ancestor.rect.width() >= width * 0.9 && ancestor.rect.height() >= height * 0.9;
            if !full_viewport {
                avoid.push(ancestor.rect);
            }
        }
        cursor_path = parent;
    }

    let candidates = [
        Vec2::new(width - margin, height - margin),
        Vec2::new(margin, height - margin),
        Vec2::new(width - margin, margin),
        Vec2::new(margin, margin),
        Vec2::new(width * 0.5, height - margin),
        Vec2::new(width - margin, height * 0.5),
        Vec2::new(width * 0.5, margin),
        Vec2::new(margin, height * 0.5),
    ];

    for point in candidates {
        let near_open = open_point.is_some_and(|open| (point - open).length() < 4.0);
        if !near_open && avoid.iter().all(|rect| !rect_contains(*rect, point)) {
            return point;
        }
    }

    for point in candidates {
        if !rect_contains(popup_node.rect, point) {
            return point;
        }
    }

    Vec2::new(width - margin, height - margin)
}

fn rect_contains(rect: Rect2, point: Vec2) -> bool {
    point.x >= rect.min.x && point.x <= rect.max.x && point.y >= rect.min.y && point.y <= rect.max.y
}

fn synthetic_hearer() -> ProtocolRef<Hearer> {
    ProtocolRef::found(Seated { id: ActorId::new(1), seat: SeatNumber::new(1) })
}

fn format_findings(findings: &[LayoutFinding]) -> String {
    let mut out = format!("UI audit failed with {} finding(s):\n", findings.len());
    for finding in findings {
        let _ = write!(
            out,
            "  - [{:?}] {:?} at `{}` (rect=({:.1},{:.1} {:.1}x{:.1}))",
            finding.severity,
            finding.kind,
            finding.path,
            finding.rect.min.x,
            finding.rect.min.y,
            finding.rect.width(),
            finding.rect.height(),
        );
        if let Some(other) = &finding.other_path {
            let _ = write!(out, " vs `{other}`");
        }
        let _ = writeln!(out, ": {}", finding.detail);
    }

    out
}

fn format_shifts(shifts: &[LayoutShift]) -> String {
    let mut out = format!("UI layout shift detected across {} node(s):\n", shifts.len());
    for shift in shifts {
        let _ = writeln!(out, "  - {shift}");
    }

    out
}

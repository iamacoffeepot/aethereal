//! Window chrome, viewport/rail/drawer geometry, popover positioning, themes, and drag-resize handlers for [`Desk`].

use crate::desk_state::{DockDrag, PlayModeSavedRails, VoidDrawerDrag, VoidDrawerPos};
use crate::items::RailSide;
use crate::{Desk, TIP_DELAY_MILLIS};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_desk_ui::canvas::{DockAnchor, DragAction, ResizeAction, ToolMode, WindowChromeAction};
use aethereal_bloomery_desk_ui::marks;
use aethereal_bloomery_desk_ui::state::{Placement, Visibility};
use aethereal_bloomery_desk_ui::styles::{self, WorkbenchTheme};
use aethereal_bloomery_desk_ui::thinking;
use aethereal_bloomery_stage::StageRect;
use aethereal_lattice::icons::Icon;
use aethereal_math::Vec2;
use aethereal_render::text::Colour;
use aethereal_ui::markdown::Images;
use aethereal_ui::prelude::*;
use aethereal_window::{
    CloseWindow, ControlsPlacement, DragResize, DragWindow, MinimizeWindow, Mode, ResizeDirection, SetMode, Windows,
};
use core::mem;
use core::time::Duration;

/// Viewport width below which left/right rails clamp responsively so the center stage retains `>= 50%` width.
pub const COMPACT_VIEWPORT_BREAKPOINT_PIXELS: f32 = 1160.0;
/// Viewport width below which the right panel tightens further so both rails stay within 50% at `1024px`.
const TIGHT_VIEWPORT_BREAKPOINT_PIXELS: f32 = 1080.0;
const COMPACT_PROJECTS_MAX_PIXELS: f32 = 200.0;
const COMPACT_RIGHT_MIN_PIXELS: f32 = 280.0;
const COMPACT_RIGHT_TIGHT_MAX_PIXELS: f32 = 300.0;
const COMPACT_RIGHT_MID_MAX_PIXELS: f32 = 340.0;

/// Computes responsive `(projects_sidebar_width, right_panel_width)` in logical pixels so viewports below `1160px`
/// always preserve at least `50%` width for the Center Stage (`>= 512px` at `1024px`).
#[must_use]
pub fn responsive_rail_widths(
    viewport_width: f32,
    projects_open: bool,
    right_open: bool,
    desired_projects: f32,
    desired_right: f32,
) -> (f32, f32) {
    if viewport_width >= COMPACT_VIEWPORT_BREAKPOINT_PIXELS {
        let left = if projects_open {
            let left_max = styles::PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS.min(
                (viewport_width - styles::SIDEBAR_WIDTH_PIXELS - 200.0).max(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS),
            );
            desired_projects.clamp(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, left_max)
        } else {
            0.0
        };
        let right = if right_open {
            let right_max = (viewport_width - left - 240.0).max(styles::SIDEBAR_WIDTH_PIXELS);
            desired_right.clamp(styles::SIDEBAR_WIDTH_PIXELS, right_max)
        } else {
            0.0
        };
        return (left, right);
    }

    let rail_budget = (viewport_width * 0.50).floor().max(0.0);
    match (projects_open, right_open) {
        (false, false) => (0.0, 0.0),
        (true, false) => {
            let max_left = styles::PROJECTS_SIDEBAR_WIDTH_PIXELS.min(rail_budget);
            let min_left = styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS.min(max_left);
            (desired_projects.clamp(min_left, max_left), 0.0)
        }
        (false, true) => {
            let max_right = styles::SIDEBAR_WIDTH_PIXELS.min(rail_budget);
            let min_right = COMPACT_RIGHT_MIN_PIXELS.min(max_right);
            (0.0, desired_right.clamp(min_right, max_right))
        }
        (true, true) => {
            let min_combined = styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS + COMPACT_RIGHT_MIN_PIXELS;
            if rail_budget < min_combined {
                let max_right = styles::SIDEBAR_WIDTH_PIXELS.min(rail_budget);
                let min_right = COMPACT_RIGHT_MIN_PIXELS.min(max_right);
                return (0.0, desired_right.clamp(min_right, max_right));
            }
            let left_cap = COMPACT_PROJECTS_MAX_PIXELS
                .min((rail_budget - COMPACT_RIGHT_MIN_PIXELS).max(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS));
            let left = desired_projects.clamp(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, left_cap);
            let right_ceiling = if viewport_width < TIGHT_VIEWPORT_BREAKPOINT_PIXELS {
                COMPACT_RIGHT_TIGHT_MAX_PIXELS
            } else {
                COMPACT_RIGHT_MID_MAX_PIXELS
            };
            let right_cap = right_ceiling.min((rail_budget - left).max(COMPACT_RIGHT_MIN_PIXELS));
            let right = desired_right.clamp(COMPACT_RIGHT_MIN_PIXELS, right_cap);
            (left, right)
        }
    }
}

impl Desk {
    /// Active logical pixel width of the collapsible, resizable left Projects Sidebar (`0px` collapsed).
    #[must_use]
    pub fn projects_sidebar_width_pixels(&self) -> f32 {
        responsive_rail_widths(
            self.viewport_width_pixels(),
            self.projects_sidebar_open(),
            self.right_panel_open(),
            self.projects_sidebar_width,
            self.sidebar_width,
        )
        .0
    }

    /// Maximum logical pixel width currently available to the left Projects Sidebar without overflowing the viewport.
    #[must_use]
    pub fn projects_sidebar_max_width_pixels(&self) -> f32 {
        let viewport_width = self.viewport_width_pixels();
        if viewport_width < COMPACT_VIEWPORT_BREAKPOINT_PIXELS {
            let rail_budget = (viewport_width * 0.50).floor().max(0.0);
            if self.right_panel_open() {
                return COMPACT_PROJECTS_MAX_PIXELS
                    .min((rail_budget - COMPACT_RIGHT_MIN_PIXELS).max(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS));
            }
            return styles::PROJECTS_SIDEBAR_WIDTH_PIXELS
                .min(rail_budget)
                .max(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS);
        }
        let viewport_limit_pixels =
            (viewport_width - styles::SIDEBAR_WIDTH_PIXELS - 200.0).max(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS);
        styles::PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS.min(viewport_limit_pixels)
    }

    /// Active horizontal width of the single unified Right Panel (`Chat | Queue | Files`).
    #[must_use]
    pub fn sidebar_width_pixels(&self) -> f32 {
        responsive_rail_widths(
            self.viewport_width_pixels(),
            self.projects_sidebar_open(),
            true,
            self.projects_sidebar_width,
            self.sidebar_width,
        )
        .1
    }

    /// Whether the left-edge `>` reopen pull-tab is shown (whenever the left Projects sidebar is collapsed).
    #[must_use]
    pub fn show_projects_edge_handle(&self) -> bool {
        !self.projects_sidebar_open()
    }

    /// Whether the left Projects pull-tab shares the left edge with the collapsed Left-docked Right Panel.
    #[must_use]
    pub fn projects_edge_handle_stacked(&self) -> bool {
        self.is_left_rail() && !self.right_panel_open()
    }

    /// Right-pointing chevron inside the left-edge Projects reopen pull-tab.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn projects_edge_handle_chevron(&self) -> SvgSource {
        Icon::ChevronRight.source()
    }

    /// Top inset in logical pixels for the floating `Exit X-Ray (Esc)` pill.
    #[must_use]
    pub fn xray_cancel_top_pixels(&self) -> f32 {
        self.titlebar_height_pixels() + 38.0
    }

    /// Right inset in logical pixels for the floating `Exit X-Ray (Esc)` pill.
    #[must_use]
    pub fn xray_cancel_right_pixels(&self) -> f32 {
        match self.rail_side {
            RailSide::Right => self.dock_width_pixels() + 14.0,
            RailSide::Left => 14.0,
        }
    }

    /// Toggles true full-bleed `F1` Play Mode: collapses both sidebars while saving their prior visibility, and
    /// restores both cleanly on exit.
    pub fn toggle_true_play_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.projects_sidebar_open() || self.right_panel_open() {
            self.play_mode_saved_rails = PlayModeSavedRails::Saved {
                projects_open: self.projects_sidebar_open,
                right_panel_open: self.right_panel_open(),
            };
            self.projects_sidebar_open = false;
            return self.enter_play_mode(turn);
        }
        let (restore_projects, restore_right) = match mem::take(&mut self.play_mode_saved_rails) {
            PlayModeSavedRails::Saved { projects_open, right_panel_open } if projects_open || right_panel_open => {
                (projects_open, right_panel_open)
            }
            PlayModeSavedRails::Inactive | PlayModeSavedRails::Saved { .. } => (true, true),
        };
        self.projects_sidebar_open = restore_projects;
        if restore_projects {
            let active_id = self.active_stage_id();
            self.ensure_project_expanded(active_id);
        }
        if restore_right {
            self.enter_direct_mode(turn)
        } else {
            self.sync_stage_rect(turn)?;
            self.settle_focus();
            Ok(())
        }
    }

    #[must_use]
    pub fn desired_drawer_width_pixels(&self) -> f32 {
        self.sidebar_width_pixels()
    }

    /// Active logical width reserved by the Right Panel (`0px` when collapsed, independent of Projects Sidebar).
    #[must_use]
    pub fn dock_width_pixels(&self) -> f32 {
        if self.right_panel_open() {
            self.sidebar_width_pixels()
        } else {
            0.0
        }
    }

    /// Logical width of Queue/Files content inside the single unified Right Panel.
    #[must_use]
    pub fn queue_pane_width_pixels(&self) -> f32 {
        self.sidebar_width_pixels()
    }

    /// Logical pixel height of the unified Studio Titlebar (`36px` windowed/maximized, `0px` fullscreen).
    #[must_use]
    pub const fn titlebar_height_pixels(&self) -> f32 {
        if matches!(self.window_mode, Mode::Fullscreen) {
            0.0
        } else {
            styles::TITLEBAR_HEIGHT_PIXELS
        }
    }

    /// Whether the custom Studio Titlebar is visible (hidden in Fullscreen mode).
    #[must_use]
    pub const fn show_titlebar(&self) -> bool {
        !matches!(self.window_mode, Mode::Fullscreen)
    }

    /// Which side of the Studio Titlebar hosts the window controls (`Left` on macOS, `Right` on Linux/Windows).
    #[must_use]
    pub const fn window_controls(&self) -> ControlsPlacement {
        self.window_controls
    }

    /// Whether window controls render on the top-left in macOS order (`Close`, `Minimize`, `Maximize/Restore`).
    #[must_use]
    pub const fn window_controls_on_left(&self) -> bool {
        self.window_controls.is_left()
    }

    /// Horizontal padding for the Studio Titlebar grid, keeping tighter outer padding beside the window controls.
    #[must_use]
    pub const fn titlebar_row_padding(&self) -> Edges<Space> {
        if self.window_controls_on_left() {
            Edges {
                left: Space::Pixels(6.0),
                right: Space::Pixels(10.0),
                top: Space::Pixels(0.0),
                bottom: Space::Pixels(0.0),
            }
        } else {
            Edges {
                left: Space::Pixels(10.0),
                right: Space::Pixels(6.0),
                top: Space::Pixels(0.0),
                bottom: Space::Pixels(0.0),
            }
        }
    }

    /// Column tracks for the 5-slot Studio Titlebar grid (`controls · sep · left · drag · right` on macOS;
    /// `left · drag · right · sep · controls` on Linux/Windows).
    #[must_use]
    pub fn titlebar_row_columns(&self) -> Vec<Track> {
        if self.window_controls_on_left() {
            vec![Track::Auto, Track::Auto, Track::Auto, Track::Fraction(1.0), Track::Auto]
        } else {
            vec![Track::Auto, Track::Fraction(1.0), Track::Auto, Track::Auto, Track::Auto]
        }
    }

    /// Grid column for the left brand and `Projects` cluster inside the Studio Titlebar.
    #[must_use]
    pub const fn titlebar_left_cluster_column(&self) -> Placed {
        if self.window_controls_on_left() {
            Placed::At { line: 3, span: 1 }
        } else {
            Placed::At { line: 1, span: 1 }
        }
    }

    /// Grid column for the expandable center drag and status slot inside the Studio Titlebar.
    #[must_use]
    pub const fn titlebar_drag_slot_column(&self) -> Placed {
        if self.window_controls_on_left() {
            Placed::At { line: 4, span: 1 }
        } else {
            Placed::At { line: 2, span: 1 }
        }
    }

    /// Grid column for the right Preferences and `Panel` cluster inside the Studio Titlebar.
    #[must_use]
    pub const fn titlebar_right_cluster_column(&self) -> Placed {
        if self.window_controls_on_left() {
            Placed::At { line: 5, span: 1 }
        } else {
            Placed::At { line: 3, span: 1 }
        }
    }

    /// Grid column for the 1px vertical separator between window controls and studio tools.
    #[must_use]
    pub const fn titlebar_sep_column(&self) -> Placed {
        if self.window_controls_on_left() {
            Placed::At { line: 2, span: 1 }
        } else {
            Placed::At { line: 4, span: 1 }
        }
    }

    /// Grid column for the window controls cluster inside the Studio Titlebar.
    #[must_use]
    pub const fn titlebar_win_cluster_column(&self) -> Placed {
        if self.window_controls_on_left() {
            Placed::At { line: 1, span: 1 }
        } else {
            Placed::At { line: 5, span: 1 }
        }
    }

    /// Grid column for the `Close` button inside the window controls cluster (`1` on macOS, `3` on Linux/Windows).
    #[must_use]
    pub const fn win_close_btn_column(&self) -> Placed {
        if self.window_controls_on_left() {
            Placed::At { line: 1, span: 1 }
        } else {
            Placed::At { line: 3, span: 1 }
        }
    }

    /// Grid column for the `Minimize` button inside the window controls cluster (`2` on macOS, `1` on Linux/Windows).
    #[must_use]
    pub const fn win_min_btn_column(&self) -> Placed {
        if self.window_controls_on_left() {
            Placed::At { line: 2, span: 1 }
        } else {
            Placed::At { line: 1, span: 1 }
        }
    }

    /// Grid column for the `Maximize/Restore` button inside the window controls cluster (`3` on macOS, `2` on Linux/Windows).
    #[must_use]
    pub const fn win_max_btn_column(&self) -> Placed {
        if self.window_controls_on_left() {
            Placed::At { line: 3, span: 1 }
        } else {
            Placed::At { line: 2, span: 1 }
        }
    }

    /// Whether the invisible borderless outer resize hit strips and crisp 1px rim are active.
    #[must_use]
    pub const fn show_window_resize_edges(&self) -> bool {
        matches!(self.window_mode, Mode::Windowed)
    }

    /// Computes the stage well rect in Desk UI logical pixels (used by Desk's own overlays and lens strip).
    #[must_use]
    pub fn stage_well_rect_ui(&self) -> Option<StageRect> {
        let viewport_width = self.viewport_width_pixels();
        let viewport_height = self.viewport_height_pixels();
        let titlebar_h = self.titlebar_height_pixels();
        if !self.show_stage_lens_strip() {
            if titlebar_h > 0.0 {
                return Some(StageRect {
                    x: 0.0,
                    y: titlebar_h,
                    width: viewport_width,
                    height: (viewport_height - titlebar_h).max(200.0),
                });
            }
            return None;
        }
        let pad = styles::STAGE_WELL_PADDING;
        let preview_bar_h = if self.is_review_live_mode() {
            38.0
        } else if self.is_actor_file_viewer_active() || self.show_app_stage_header() {
            styles::FILE_STAGE_HEADER_HEIGHT_PIXELS + 1.0
        } else {
            0.0
        };
        let top = titlebar_h
            + if self.show_stage_lens_strip() {
                styles::STAGE_LENS_STRIP_HEIGHT_PIXELS
            } else {
                pad
            }
            + preview_bar_h;
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        let dock_width = self.dock_width_pixels();
        let stage_width = pad.mul_add(-2.0, viewport_width - left_sidebar_w - dock_width).max(200.0);
        let stage_height = (viewport_height - top - pad).max(200.0);
        let x = match self.rail_side {
            RailSide::Right => left_sidebar_w + pad,
            RailSide::Left => left_sidebar_w + dock_width + pad,
        };
        Some(StageRect { x, y: top, width: stage_width, height: stage_height })
    }

    /// Computes the window-logical [`StageRect`] to send to [`StageBus`](aethereal_bloomery_stage::StageBus) (scaling by `ui_scale` so the embedded game
    /// aligns seamlessly against the scaled Desk chrome).
    #[must_use]
    pub fn computed_stage_rect(&self) -> Option<StageRect> {
        let rect = self.stage_well_rect_ui()?;
        let ui_scale = self.ui.ui_scale();
        Some(StageRect {
            x: rect.x * ui_scale,
            y: rect.y * ui_scale,
            width: rect.width * ui_scale,
            height: rect.height * ui_scale,
        })
    }

    #[must_use]
    pub fn viewport_width_pixels(&self) -> f32 {
        let width = self.ui.logical_size().x;
        if width > 100.0 {
            width
        } else {
            1280.0
        }
    }

    #[must_use]
    pub fn viewport_height_pixels(&self) -> f32 {
        let height = self.ui.logical_size().y;
        if height > 100.0 {
            height
        } else {
            720.0
        }
    }

    #[must_use]
    pub fn is_left_rail(&self) -> bool {
        self.rail_side == RailSide::Left
    }

    #[must_use]
    pub fn is_right_rail(&self) -> bool {
        self.rail_side == RailSide::Right
    }

    #[must_use]
    pub fn is_ui_scale_100(&self) -> bool {
        self.ui_scale_percent == 100
    }

    #[must_use]
    pub fn is_ui_scale_115(&self) -> bool {
        self.ui_scale_percent == 115
    }

    #[must_use]
    pub fn is_ui_scale_130(&self) -> bool {
        self.ui_scale_percent == 130
    }

    #[must_use]
    pub fn show_left_rail_rim(&self) -> bool {
        self.rail_side == RailSide::Right
    }

    #[must_use]
    pub fn show_right_rail_rim(&self) -> bool {
        self.rail_side == RailSide::Left
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn queue_pane_top_pixels(&self) -> f32 {
        0.0
    }

    #[must_use]
    pub fn void_drawer_height_pixels(&self) -> f32 {
        let max_h = (self.viewport_height_pixels() - 84.0).clamp(220.0, 600.0);
        if self.is_drawer_queue() && !self.has_active_workers() && !self.has_ready_patches() {
            220.0_f32.min(max_h)
        } else {
            540.0_f32.min(max_h)
        }
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn reload_icon(&self) -> SvgSource {
        marks::reload()
    }

    #[must_use]
    pub fn close_hover_bg(&self) -> Colour {
        styles::chrome(self.theme).close_hover_bg
    }

    #[must_use]
    pub fn close_press_bg(&self) -> Colour {
        styles::chrome(self.theme).close_press_bg
    }

    pub fn handle_void_drawer_drag(&mut self, action: EventData<DragAction>) {
        match action.0 {
            DragAction::Reset => {
                self.void_drawer_pos.reset();
                self.void_drawer_drag.clear();
            }
            DragAction::Down(pt) => {
                let cur_x = self.queue_pane_left_pixels();
                let cur_y = self.queue_pane_top_pixels();
                self.void_drawer_drag = VoidDrawerDrag::Dragging(Vec2::new(pt.x - cur_x, pt.y - cur_y));
            }
            DragAction::Move(pt) | DragAction::Up(pt) => {
                if let Some(off) = self.void_drawer_drag.offset() {
                    let max_x = (self.viewport_width_pixels() - self.queue_pane_width_pixels() - 12.0).max(12.0);
                    let max_y = (self.viewport_height_pixels() - self.void_drawer_height_pixels() - 48.0).max(8.0);
                    let pos =
                        Vec2::new((pt.x - off.x).clamp(12.0, max_x).round(), (pt.y - off.y).clamp(8.0, max_y).round());
                    self.void_drawer_pos = VoidDrawerPos::Placed(pos);
                }
                if matches!(action.0, DragAction::Up(_)) {
                    self.void_drawer_drag.clear();
                }
            }
        }
    }

    #[must_use]
    pub fn show_queue_left_rim(&self) -> bool {
        self.rail_side == RailSide::Right
    }

    #[must_use]
    pub fn show_queue_right_rim(&self) -> bool {
        self.rail_side == RailSide::Left
    }

    /// Logical left edge of the 368px Chat Rail: stays flush next to the Stage Well even when Queue Pane expands
    /// outward (`[Projects?] | [Stage] | [Chat 368] | [Queue 320]` on Right;
    /// `[Projects?] | [Queue 320] | [Chat 368] | [Stage]` on Left).
    #[must_use]
    pub fn rail_left_pixels(&self) -> f32 {
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        match self.rail_side {
            RailSide::Right => (self.viewport_width_pixels() - self.sidebar_width_pixels()).max(left_sidebar_w),
            RailSide::Left => left_sidebar_w,
        }
    }

    #[must_use]
    pub fn rail_or_void_width_pixels(&self) -> f32 {
        self.sidebar_width_pixels()
    }

    /// Logical left edge of the outward-expanding generalized Studio Drawer.
    #[must_use]
    pub fn queue_pane_left_pixels(&self) -> f32 {
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        match self.rail_side {
            RailSide::Right => self.rail_left_pixels() + self.sidebar_width_pixels(),
            RailSide::Left => left_sidebar_w,
        }
    }

    #[must_use]
    pub fn titlebar_status_label(&self) -> Str {
        if self.recording.active {
            return text!("REC {}f · {}", self.recording.frames.len(), self.active_stage_title());
        }
        if self.state.waits() {
            return text!("Working · {}", self.active_stage_title());
        }
        if self.is_on_void() {
            Str::from_static("Void")
        } else {
            self.active_stage_title()
        }
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn projects_sidebar_icon(&self) -> SvgSource {
        marks::panel_collapse(true)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn archive_icon(&self) -> SvgSource {
        marks::archive()
    }

    #[must_use]
    pub fn projects_new_hover_bg(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if matches!(self.theme, WorkbenchTheme::Washi) {
            palette.accent_bg
        } else {
            palette.btn_bg
        }
    }

    #[must_use]
    pub fn sidebar_hover_bg(&self) -> Colour {
        let ink = styles::chrome(self.theme).ink_primary;
        if matches!(self.theme, WorkbenchTheme::Washi) {
            Colour { alpha: 0.06, ..ink }
        } else {
            // Linear RGB alpha ~0.018 blends to a calm ~7% sRGB lift over dark chrome.
            Colour { alpha: 0.018, ..ink }
        }
    }

    #[must_use]
    pub fn sidebar_press_bg(&self) -> Colour {
        let ink = styles::chrome(self.theme).ink_primary;
        if matches!(self.theme, WorkbenchTheme::Washi) {
            Colour { alpha: 0.11, ..ink }
        } else {
            Colour { alpha: 0.032, ..ink }
        }
    }

    #[must_use]
    pub fn archived_toggle_hover_bg(&self) -> Colour {
        if self.has_archived_projects() {
            self.sidebar_hover_bg()
        } else {
            Colour::CLEAR
        }
    }

    #[must_use]
    pub fn archived_toggle_press_bg(&self) -> Colour {
        if self.has_archived_projects() {
            self.sidebar_press_bg()
        } else {
            Colour::CLEAR
        }
    }

    #[must_use]
    pub fn projects_new_press_bg(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if matches!(self.theme, WorkbenchTheme::Washi) {
            palette.btn_bg
        } else {
            palette.header_bg
        }
    }

    #[must_use]
    pub fn projects_sidebar_tooltip(&self) -> &'static str {
        if self.projects_sidebar_open() {
            "Hide Projects sidebar"
        } else {
            "Show Projects sidebar"
        }
    }

    #[must_use]
    pub fn titlebar_status_dot_visible(&self) -> bool {
        self.recording.active || self.state.waits()
    }

    #[must_use]
    pub fn titlebar_status_dot_colour(&self) -> Colour {
        if self.recording.active {
            styles::HANKO_VERMILION
        } else {
            styles::chrome(self.theme).dot_working
        }
    }

    #[must_use]
    pub fn show_titlebar_collapse_btn(&self) -> bool {
        !self.is_on_void()
    }

    #[must_use]
    pub fn titlebar_collapse_icon(&self) -> SvgSource {
        if self.state.visibility() == Visibility::Minimized {
            self.edge_handle_chevron()
        } else {
            self.collapse_rail_icon()
        }
    }

    #[must_use]
    pub fn titlebar_collapse_tooltip(&self) -> &'static str {
        if self.state.visibility() == Visibility::Minimized {
            "Open Studio dock (F1)"
        } else {
            "Minimize dock to Play mode (F1)"
        }
    }

    #[must_use]
    pub fn window_max_icon(&self) -> SvgSource {
        if matches!(self.window_mode, Mode::Maximized) {
            self.icon(Icon::Copy)
        } else {
            self.icon(Icon::Box)
        }
    }

    #[must_use]
    pub fn window_max_tooltip(&self) -> &'static str {
        if matches!(self.window_mode, Mode::Maximized) {
            "Restore window"
        } else {
            "Maximize window"
        }
    }

    #[must_use]
    pub fn titlebar_close_icon_colour(&self) -> Colour {
        self.titlebar_win_icon_colour()
    }

    #[must_use]
    pub fn titlebar_win_icon_colour(&self) -> Colour {
        if self.window_focused {
            styles::chrome(self.theme).ink_secondary
        } else {
            styles::chrome(self.theme).ink_muted
        }
    }

    /// Quantized clock (`125 ms` steps, ~8 Hz) for subtle pulse/swirl indicators so active turns do not force
    /// 60 FPS full-tree layout and `DrawList` rebuilds inside WebAssembly while tools run.
    #[must_use]
    pub const fn animation_nanos(&self) -> u64 {
        const ANIMATION_QUANTUM_NANOS: u64 = 125_000_000;
        self.now_nanos - (self.now_nanos % ANIMATION_QUANTUM_NANOS)
    }

    /// Whether [`Desk`] currently needs `Tick` updates (active turn, recording pulse, or animated step playback).
    #[must_use]
    pub fn needs_tick(&self) -> bool {
        self.state.waits() || self.step_pending.is_active() || self.recording.active
    }

    /// Swirl phase `[0.0, 1.0)` for the cherry blossom stamp while Bloomery works on a request.
    #[must_use]
    pub fn sakura_swirl(&self) -> f32 {
        const SWIRL_CYCLE_NANOS: u64 = 2_800_000_000;
        if !self.state.waits() {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let phase = (self.animation_nanos() % SWIRL_CYCLE_NANOS) as f32 / SWIRL_CYCLE_NANOS as f32;

        phase
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn tip_delay(&self) -> Duration {
        TIP_DELAY_MILLIS
    }

    #[must_use]
    pub fn sidebar_rim(&self) -> Colour {
        styles::chrome(self.theme).sidebar_rim
    }

    #[must_use]
    pub fn header_rim(&self) -> Colour {
        styles::chrome(self.theme).header_rim
    }

    #[must_use]
    pub fn deck_rim(&self) -> Colour {
        styles::chrome(self.theme).deck_rim
    }

    #[must_use]
    pub fn composer_rim(&self) -> Colour {
        styles::chrome(self.theme).composer_rim
    }

    #[must_use]
    pub fn banner_rim(&self) -> Colour {
        styles::chrome(self.theme).banner_border
    }

    #[must_use]
    pub fn stamp_frame_colour(&self) -> Colour {
        styles::chrome(self.theme).stamp_frame
    }

    #[must_use]
    pub fn stamp_blossom_colour(&self) -> Colour {
        styles::chrome(self.theme).stamp_blossom
    }

    #[must_use]
    pub fn stamp_heart_colour(&self) -> Colour {
        styles::chrome(self.theme).stamp_heart
    }

    #[must_use]
    pub fn grip_colour(&self) -> Colour {
        styles::chrome(self.theme).grip_idle
    }

    #[must_use]
    pub fn grip_hover_colour(&self) -> Colour {
        styles::chrome(self.theme).grip_hover
    }

    #[must_use]
    pub fn accent_ink_colour(&self) -> Colour {
        styles::chrome(self.theme).accent_ink
    }

    #[must_use]
    pub fn working_dot_colour(&self) -> Colour {
        styles::chrome(self.theme).dot_working
    }

    #[must_use]
    pub fn rec_dot_colour(&self) -> Colour {
        let base = styles::chrome(self.theme).dot_danger;
        if !self.is_recording() {
            return base;
        }
        let pulse = thinking::strength(0, self.animation_nanos()).clamp(0.45, 1.0);
        Colour { alpha: pulse, ..base }
    }

    #[must_use]
    pub fn queue_dot_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.has_active_workers() {
            palette.dot_working
        } else {
            palette.dot_ready
        }
    }

    #[must_use]
    pub fn submit_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.ready_to_send() {
            palette.send_ready_ink
        } else {
            palette.send_idle_ink
        }
    }

    #[must_use]
    pub fn tool_icon_colour(&self, active: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if active {
            palette.tool_active_ink
        } else {
            palette.ink_secondary
        }
    }

    #[must_use]
    pub fn pen_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Pen)
    }

    #[must_use]
    pub fn arrow_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Arrow)
    }

    #[must_use]
    pub fn box_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Box)
    }

    #[must_use]
    pub fn pick_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Pick)
    }

    #[must_use]
    pub fn inspect_colour(&self) -> Colour {
        self.tool_icon_colour(self.is_inspect())
    }

    #[must_use]
    pub fn clear_icon_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_secondary
    }

    #[must_use]
    pub fn chevron_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_secondary
    }

    #[must_use]
    pub fn muted_chevron_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_muted
    }

    #[must_use]
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub fn app_play_icon(&self) -> SvgSource {
        marks::play()
    }

    #[must_use]
    pub fn play_pause_icon(&self) -> SvgSource {
        if self.active_stage_paused() {
            marks::play()
        } else {
            marks::pause()
        }
    }

    #[must_use]
    pub fn play_pause_icon_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.active_stage_paused() {
            palette.accent_ink
        } else {
            palette.ink_primary
        }
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn collapse_rail_icon(&self) -> SvgSource {
        marks::panel_collapse(self.is_left_rail())
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn mark_pop_out(&self) -> SvgSource {
        marks::pop_out()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn mark_more_horizontal(&self) -> SvgSource {
        marks::more_horizontal()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn mark_git_branch(&self) -> SvgSource {
        marks::git_branch()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn mark_history(&self) -> SvgSource {
        marks::history()
    }

    #[must_use]
    pub fn right_panel_tooltip(&self) -> &'static str {
        if self.right_panel_open() {
            "Hide Right panel"
        } else {
            "Show Right panel"
        }
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn files_toggle_icon(&self) -> SvgSource {
        marks::folder()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn mark_entry_icon(&self, name: &str, is_dir: bool) -> SvgSource {
        if is_dir {
            return marks::folder();
        }
        match file_entry_category(name) {
            FileEntryCategory::Code => Icon::Inspect.source(),
            FileEntryCategory::Document => Icon::Copy.source(),
            FileEntryCategory::Other => marks::file(),
        }
    }

    #[must_use]
    pub fn entry_icon_colour(&self, name: &str, is_dir: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if is_dir {
            return palette.accent_border;
        }
        match file_entry_category(name) {
            FileEntryCategory::Code => palette.dot_active,
            FileEntryCategory::Document => palette.dot_ready,
            FileEntryCategory::Other => palette.ink_muted,
        }
    }

    #[must_use]
    pub fn edge_handle_chevron(&self) -> SvgSource {
        if self.is_left_rail() {
            Icon::ChevronRight.source()
        } else {
            Icon::ChevronLeft.source()
        }
    }

    #[must_use]
    pub fn resize_handle_colour(&self) -> Colour {
        styles::chrome(self.theme).sidebar_rim
    }

    #[must_use]
    pub fn resize_handle_hover_colour(&self) -> Colour {
        styles::chrome(self.theme).accent_border
    }

    #[must_use]
    pub fn bloom_angle(&self) -> f32 {
        marks::bloom_turn(self.sakura_swirl())
    }

    #[must_use]
    pub fn heart_angle(&self) -> f32 {
        -self.bloom_angle()
    }

    #[must_use]
    pub fn msg_bloom_angle(&self, swirling: bool) -> f32 {
        marks::bloom_turn(self.msg_swirl(swirling))
    }

    #[must_use]
    pub fn msg_heart_angle(&self, swirling: bool) -> f32 {
        -self.msg_bloom_angle(swirling)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn hero_seal(&self) -> SvgSource {
        marks::seal(true)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn mini_seal(&self) -> SvgSource {
        marks::seal(false)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn blossom(&self) -> SvgSource {
        marks::blossom()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn stamens(&self) -> SvgSource {
        marks::stamens()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn icon(&self, icon: Icon) -> SvgSource {
        icon.source()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn empty_images(&self) -> Images {
        Images::default()
    }

    pub fn close_popovers(&mut self) {
        self.ui.shut_popups();
    }

    pub fn handle_grip_drag(&mut self, action: EventData<DragAction>) {
        match action.0 {
            DragAction::Reset => {
                self.anchor = DockAnchor::BottomCenter;
                self.dock_drag.clear();
                if self.thread.is_empty() {
                    self.state.recenter();
                }
            }
            DragAction::Down(pt) | DragAction::Move(pt) => {
                let nearest = DockAnchor::nearest(pt, self.viewport_width_pixels(), self.viewport_height_pixels());
                self.dock_drag = DockDrag::Dragging { pos: pt, target: nearest };
            }
            DragAction::Up(pt) => {
                let nearest = DockAnchor::nearest(pt, self.viewport_width_pixels(), self.viewport_height_pixels());
                self.anchor = nearest;
                self.dock_drag.clear();
                if self.state.placement() == Placement::Centered {
                    self.state.dock_idle();
                }
            }
        }
    }

    pub fn handle_projects_sidebar_resize(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<ResizeAction>,
    ) -> Result<(), Fault> {
        let x = match action.0 {
            ResizeAction::Reset => {
                self.projects_sidebar_width = styles::PROJECTS_SIDEBAR_WIDTH_PIXELS;
                return self.sync_stage_rect(turn);
            }
            ResizeAction::Move(x) => x,
            ResizeAction::Down(_) | ResizeAction::Up(_) => return Ok(()),
        };
        let max_width_pixels = self.projects_sidebar_max_width_pixels();
        let clamped_width_pixels = (x + 3.0).clamp(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, max_width_pixels).round();
        if (self.projects_sidebar_width - clamped_width_pixels).abs() < 0.5 {
            return Ok(());
        }
        self.projects_sidebar_width = clamped_width_pixels;
        self.sync_stage_rect(turn)
    }

    pub fn handle_rail_resize(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<ResizeAction>,
    ) -> Result<(), Fault> {
        let x = match action.0 {
            ResizeAction::Reset => {
                self.sidebar_width = styles::SIDEBAR_WIDTH_PIXELS;
                return self.sync_stage_rect(turn);
            }
            ResizeAction::Down(x) | ResizeAction::Move(x) | ResizeAction::Up(x) => x,
        };
        let vw = self.viewport_width_pixels();
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        let raw_width = match self.rail_side {
            RailSide::Right => vw - x,
            RailSide::Left => x - left_sidebar_w,
        };
        let (min_rail, max_rail) = if vw < COMPACT_VIEWPORT_BREAKPOINT_PIXELS {
            let rail_budget = (vw * 0.50).floor().max(COMPACT_RIGHT_MIN_PIXELS);
            let max_r = (rail_budget - left_sidebar_w).max(COMPACT_RIGHT_MIN_PIXELS);
            (COMPACT_RIGHT_MIN_PIXELS.min(max_r), max_r)
        } else {
            (styles::SIDEBAR_WIDTH_PIXELS, (vw - left_sidebar_w - 240.0).max(styles::SIDEBAR_WIDTH_PIXELS))
        };
        let clamped_w = raw_width.clamp(min_rail, max_rail).round();
        if (self.sidebar_width - clamped_w).abs() < 0.5 {
            return Ok(());
        }
        self.sidebar_width = clamped_w;
        self.sync_stage_rect(turn)
    }

    pub fn handle_drawer_resize(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<ResizeAction>,
    ) -> Result<(), Fault> {
        let x = match action.0 {
            ResizeAction::Reset => {
                self.drawer_expanded = false;
                self.drawer_width = styles::QUEUE_PANE_WIDTH_PIXELS;
                return self.sync_stage_rect(turn);
            }
            ResizeAction::Down(x) | ResizeAction::Move(x) | ResizeAction::Up(x) => x,
        };
        let vw = self.viewport_width_pixels();
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        let rail = self.sidebar_width_pixels();
        let raw_width = match self.rail_side {
            RailSide::Right => vw - x,
            RailSide::Left => x - left_sidebar_w,
        };
        let max_drawer = (vw - left_sidebar_w - rail - 240.0).max(styles::QUEUE_PANE_WIDTH_PIXELS);
        let clamped_w = raw_width.clamp(260.0, max_drawer).round();
        if (self.drawer_width - clamped_w).abs() < 0.5 {
            return Ok(());
        }
        self.drawer_width = clamped_w;
        self.drawer_expanded = self.drawer_width >= 480.0;
        self.sync_stage_rect(turn)
    }

    pub fn handle_window_chrome(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<WindowChromeAction>,
    ) -> Result<(), Fault> {
        match action.0 {
            WindowChromeAction::Drag => self.window_drag(turn),
            WindowChromeAction::ToggleMaximize => self.window_toggle_maximize(turn),
            WindowChromeAction::Resize(dir) => self.window_drag_resize(dir, turn),
        }
    }

    pub fn window_drag(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window.id() {
            turn.to(path::<Windows>(())).send(&DragWindow { window })?;
        }
        Ok(())
    }

    pub fn window_drag_resize(&self, direction: ResizeDirection, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window.id() {
            turn.to(path::<Windows>(())).send(&DragResize { window, direction })?;
        }
        Ok(())
    }

    pub fn window_minimize(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window.id() {
            turn.to(path::<Windows>(())).send(&MinimizeWindow { window })?;
        }
        Ok(())
    }

    pub fn window_toggle_maximize(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let next = if matches!(self.window_mode, Mode::Maximized) {
            Mode::Windowed
        } else {
            Mode::Maximized
        };
        self.window_mode = next;
        if let Some(window) = self.window.id() {
            turn.to(path::<Windows>(())).ask_bare(&SetMode { window, mode: next })?;
        }
        self.sync_stage_rect(turn)
    }

    pub fn window_close(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window.id() {
            turn.to(path::<Windows>(())).ask_bare(&CloseWindow { window })?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileEntryCategory {
    Code,
    Document,
    Other,
}

fn file_entry_category(name: &str) -> FileEntryCategory {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return FileEntryCategory::Other;
    };
    let lower = ext.to_ascii_lowercase();
    match lower.as_str() {
        "rs" | "toml" | "json" | "js" | "ts" | "tsx" | "jsx" | "py" | "wgsl" | "glsl" | "yaml" | "yml" | "sh"
        | "html" | "css" => FileEntryCategory::Code,
        "md" | "markdown" | "txt" => FileEntryCategory::Document,
        _ => FileEntryCategory::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::responsive_rail_widths;
    use crate::styles::{PROJECTS_SIDEBAR_WIDTH_PIXELS, SIDEBAR_WIDTH_PIXELS};

    #[test]
    fn responsive_rail_widths_preserves_half_viewport_stage_below_1160() {
        // 1024x700 viewport: both rails clamp cleanly so Center Stage retains >= 50% (>= 512px).
        let (left_1024, right_1024) =
            responsive_rail_widths(1024.0, true, true, PROJECTS_SIDEBAR_WIDTH_PIXELS, SIDEBAR_WIDTH_PIXELS);
        let stage_1024 = 1024.0 - left_1024 - right_1024;
        assert!((left_1024 - 200.0).abs() < 0.01, "left rail clamps to 200px at 1024px, got {left_1024}");
        assert!((right_1024 - 300.0).abs() < 0.01, "right rail clamps to 300px at 1024px, got {right_1024}");
        assert!(stage_1024 >= 512.0, "center stage must stay >= 50% at 1024px, got {stage_1024}");

        // Narrow 800px viewport still reserves >= 50% (400px) for Center Stage.
        let (left_800, right_800) =
            responsive_rail_widths(800.0, true, true, PROJECTS_SIDEBAR_WIDTH_PIXELS, SIDEBAR_WIDTH_PIXELS);
        assert!(800.0 - left_800 - right_800 >= 400.0 - 0.01);

        // Wide 1280px+ viewports preserve exact user rail widths unchanged.
        let (left_1280, right_1280) =
            responsive_rail_widths(1280.0, true, true, PROJECTS_SIDEBAR_WIDTH_PIXELS, SIDEBAR_WIDTH_PIXELS);
        assert!((left_1280 - PROJECTS_SIDEBAR_WIDTH_PIXELS).abs() < 0.01);
        assert!((right_1280 - SIDEBAR_WIDTH_PIXELS).abs() < 0.01);

        // Single open rail never shrinks the collapsed rail or leaks phantom width.
        let (left_only, right_closed) =
            responsive_rail_widths(1024.0, true, false, PROJECTS_SIDEBAR_WIDTH_PIXELS, SIDEBAR_WIDTH_PIXELS);
        assert!((left_only - PROJECTS_SIDEBAR_WIDTH_PIXELS).abs() < 0.01);
        assert!((right_closed - 0.0).abs() < 0.01);
    }
}

//! Window chrome, viewport/rail/drawer geometry, popover positioning, themes, and drag-resize handlers for [`Desk`].

use crate::items::RailSide;
use crate::live::{DeskWindowClose, DeskWindowMode};
use crate::{Desk, DeskNode, TIP_DELAY_MILLIS};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_desk_ui::canvas::{self, DockAnchor, ToolMode};
use aethereal_bloomery_desk_ui::marks;
use aethereal_bloomery_desk_ui::state::{Placement, Visibility};
use aethereal_bloomery_desk_ui::styles::{self, WorkbenchTheme};
use aethereal_bloomery_desk_ui::thinking;
use aethereal_bloomery_stage::StageRect;
use aethereal_lattice::icons::Icon;
use aethereal_math::Vec2;
use aethereal_render::text::Colour;
use aethereal_ui::markdown::Images;
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;
use aethereal_window::{CloseWindow, DragResize, DragWindow, MinimizeWindow, Mode, ResizeDirection, SetMode, Windows};
use core::time::Duration;

impl Desk {
    /// Active logical pixel width of the collapsible left Projects Sidebar (`196px` open, `0px` collapsed).
    #[must_use]
    pub fn projects_sidebar_width_pixels(&self) -> f32 {
        if self.projects_sidebar_open() {
            styles::PROJECTS_SIDEBAR_WIDTH_PIXELS
        } else {
            0.0
        }
    }
    /// Active horizontal width of the docked Studio Chat Rail (minimum `SIDEBAR_WIDTH_PIXELS`).
    #[must_use]
    pub fn sidebar_width_pixels(&self) -> f32 {
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        let drawer_w = if self.queue_open() {
            self.desired_drawer_width_pixels()
        } else {
            0.0
        };
        let max_rail =
            (self.viewport_width_pixels() - left_sidebar_w - drawer_w - 240.0).max(styles::SIDEBAR_WIDTH_PIXELS);
        self.sidebar_width.clamp(styles::SIDEBAR_WIDTH_PIXELS, max_rail)
    }
    pub(crate) fn desired_drawer_width_pixels(&self) -> f32 {
        self.drawer_width.max(260.0)
    }
    /// Combined logical width of the Studio Dock (`sidebar_width` plus the generalized Drawer when open).
    #[must_use]
    pub fn dock_width_pixels(&self) -> f32 {
        let rail = self.sidebar_width_pixels();
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        if self.queue_open() {
            let min_drawer_total = (rail + 260.0).min((self.viewport_width_pixels() - left_sidebar_w).max(rail));
            let max_allowed = (self.viewport_width_pixels() - left_sidebar_w - 160.0).max(min_drawer_total);
            (rail + self.desired_drawer_width_pixels()).min(max_allowed)
        } else {
            rail
        }
    }
    /// Logical width allocated to the outward-expanding generalized Studio Drawer (resizable, default `320px`).
    #[must_use]
    pub fn queue_pane_width_pixels(&self) -> f32 {
        if self.is_on_void() {
            let max_void = (self.viewport_width_pixels() - 28.0).max(styles::QUEUE_PANE_WIDTH_PIXELS);
            self.desired_drawer_width_pixels().min(max_void)
        } else {
            let rail = self.sidebar_width_pixels();
            (self.dock_width_pixels() - rail).max(200.0)
        }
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
    /// Whether the invisible borderless outer resize hit strips and crisp 1px rim are active.
    #[must_use]
    pub const fn show_window_resize_edges(&self) -> bool {
        matches!(self.window_mode, Mode::Windowed)
    }
    /// Computes the stage well rect in Desk UI logical pixels (used by Desk's own overlays and lens strip).
    #[must_use]
    pub fn stage_well_rect_ui(&self) -> Option<StageRect> {
        if self.is_on_void() {
            return None;
        }
        let viewport_width = self.viewport_width_pixels();
        let viewport_height = self.viewport_height_pixels();
        let titlebar_h = self.titlebar_height_pixels();
        if self.state.visibility() == Visibility::Minimized {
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
        let top = titlebar_h
            + if self.show_stage_lens_strip() {
                styles::STAGE_LENS_STRIP_HEIGHT_PIXELS
            } else {
                pad
            };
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
    pub(crate) fn viewport_width_pixels(&self) -> f32 {
        let width = self.ui.logical_size().x;
        if width > 100.0 {
            width
        } else {
            1280.0
        }
    }
    pub(crate) fn viewport_height_pixels(&self) -> f32 {
        let height = self.ui.logical_size().y;
        if height > 100.0 {
            height
        } else {
            720.0
        }
    }
    pub(crate) fn is_left_rail(&self) -> bool {
        self.rail_side == RailSide::Left
    }
    pub(crate) fn is_right_rail(&self) -> bool {
        self.rail_side == RailSide::Right
    }
    pub(crate) fn is_sumi(&self) -> bool {
        self.theme == WorkbenchTheme::Sumi
    }
    pub(crate) fn is_obsidian(&self) -> bool {
        self.theme == WorkbenchTheme::Obsidian
    }
    pub(crate) fn is_kuro(&self) -> bool {
        self.theme == WorkbenchTheme::Kuro
    }
    pub(crate) fn is_washi(&self) -> bool {
        self.theme == WorkbenchTheme::Washi
    }
    pub(crate) fn is_ui_scale_100(&self) -> bool {
        self.ui_scale_percent == 100
    }
    pub(crate) fn is_ui_scale_115(&self) -> bool {
        self.ui_scale_percent == 115
    }
    pub(crate) fn is_ui_scale_130(&self) -> bool {
        self.ui_scale_percent == 130
    }
    pub(crate) fn show_left_rail_rim(&self) -> bool {
        !self.is_on_void() && self.rail_side == RailSide::Right
    }
    pub(crate) fn show_right_rail_rim(&self) -> bool {
        !self.is_on_void() && self.rail_side == RailSide::Left
    }
    pub(crate) fn queue_pane_top_pixels(&self) -> f32 {
        if self.is_on_void() {
            let max_top = (self.viewport_height_pixels() - self.void_drawer_height_pixels() - 48.0).max(12.0);
            self.void_drawer_pos.map_or(12.0, |pos| pos.y.clamp(8.0, max_top))
        } else {
            0.0
        }
    }
    pub(crate) fn void_drawer_height_pixels(&self) -> f32 {
        let max_h = (self.viewport_height_pixels() - 84.0).clamp(220.0, 600.0);
        if self.is_drawer_queue() && !self.has_active_workers() && !self.has_ready_patches() {
            220.0_f32.min(max_h)
        } else {
            540.0_f32.min(max_h)
        }
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn reload_icon(&self) -> SvgSource {
        marks::reload()
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) const fn close_hover_bg(&self) -> Colour {
        // Deep crimson (#941b22 in sRGB, converted to linear RGB) so the white × keeps crisp contrast on hover.
        Colour::opaque(0.296, 0.011, 0.016)
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) const fn close_press_bg(&self) -> Colour {
        // Darker pressed crimson (#76141a in sRGB, converted to linear RGB).
        Colour::opaque(0.181, 0.007, 0.010)
    }
    pub(crate) fn effort_popover_left_pixels(&self) -> f32 {
        self.ui.laid(&DeskNode::EffortBtn.path()).map_or_else(
            || (self.viewport_width_pixels() - 240.0).max(10.0),
            |laid| {
                let max_left = (self.viewport_width_pixels() - 220.0).max(10.0);
                (laid.rect.min.x / laid.scale.max(0.001)).clamp(10.0, max_left)
            },
        )
    }
    pub(crate) fn effort_popover_top_pixels(&self) -> f32 {
        let popover_height = self
            .ui
            .laid(&DeskNode::EffortPopover.path())
            .map(|laid| laid.rect.height() / laid.scale.max(0.001))
            .filter(|height| *height > 40.0)
            .unwrap_or(132.0);
        self.ui.laid(&DeskNode::EffortBtn.path()).map_or_else(
            || (self.viewport_height_pixels() - popover_height - 46.0).max(42.0),
            |laid| ((laid.rect.min.y / laid.scale.max(0.001)) - popover_height - 6.0).max(42.0),
        )
    }
    pub(crate) fn handle_void_drawer_drag(&mut self, rest: &str) {
        if rest == "reset" {
            self.void_drawer_pos = None;
            self.void_drawer_drag_offset = None;
            return;
        }
        let Some((phase, coords)) = rest.split_once(':') else {
            return;
        };
        let Some((xs, ys)) = coords.split_once(',') else {
            return;
        };
        let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
            return;
        };
        match phase {
            "d" => {
                let cur_x = self.queue_pane_left_pixels();
                let cur_y = self.queue_pane_top_pixels();
                self.void_drawer_drag_offset = Some(Vec2::new(x - cur_x, y - cur_y));
            }
            "m" | "u" => {
                if let Some(off) = self.void_drawer_drag_offset {
                    let max_x = (self.viewport_width_pixels() - self.queue_pane_width_pixels() - 12.0).max(12.0);
                    let max_y = (self.viewport_height_pixels() - self.void_drawer_height_pixels() - 48.0).max(8.0);
                    self.void_drawer_pos =
                        Some(Vec2::new((x - off.x).clamp(12.0, max_x).round(), (y - off.y).clamp(8.0, max_y).round()));
                }
                if phase == "u" {
                    self.void_drawer_drag_offset = None;
                }
            }
            _ => {}
        }
    }
    pub(crate) fn show_queue_left_rim(&self) -> bool {
        self.is_on_void() || self.rail_side == RailSide::Right
    }
    pub(crate) fn show_queue_right_rim(&self) -> bool {
        !self.is_on_void() && self.rail_side == RailSide::Left
    }
    /// Logical left edge of the 368px Chat Rail: stays flush next to the Stage Well even when Queue Pane expands
    /// outward (`[Projects?] | [Stage] | [Chat 368] | [Queue 320]` on Right;
    /// `[Projects?] | [Queue 320] | [Chat 368] | [Stage]` on Left).
    pub(crate) fn rail_left_pixels(&self) -> f32 {
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        if self.is_on_void() {
            return left_sidebar_w;
        }
        match self.rail_side {
            RailSide::Right => (self.viewport_width_pixels() - self.dock_width_pixels()).max(left_sidebar_w),
            RailSide::Left => {
                if self.queue_open {
                    left_sidebar_w + self.queue_pane_width_pixels()
                } else {
                    left_sidebar_w
                }
            }
        }
    }
    pub(crate) fn rail_or_void_width_pixels(&self) -> f32 {
        if self.is_on_void() {
            (self.viewport_width_pixels() - self.projects_sidebar_width_pixels()).max(200.0)
        } else {
            self.sidebar_width_pixels()
        }
    }
    /// Logical left edge of the outward-expanding generalized Studio Drawer.
    pub(crate) fn queue_pane_left_pixels(&self) -> f32 {
        let viewport_width = self.viewport_width_pixels();
        if self.is_on_void() {
            let max_left = (viewport_width - self.queue_pane_width_pixels() - 14.0).max(14.0);
            return self.void_drawer_pos.map_or(max_left, |pos| pos.x.clamp(12.0, max_left));
        }
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        match self.rail_side {
            RailSide::Right => self.rail_left_pixels() + self.sidebar_width_pixels(),
            RailSide::Left => left_sidebar_w,
        }
    }
    pub(crate) fn node_anchor_rect(&self, node: DeskNode) -> Option<(f32, f32, f32, f32)> {
        let laid = self.ui.laid(&node.path())?;
        let scale = laid.scale.max(0.001);
        Some((laid.rect.min.x / scale, laid.rect.max.x / scale, laid.rect.min.y / scale, laid.rect.max.y / scale))
    }
    pub(crate) fn prefs_popover_left_pixels(&self) -> f32 {
        let viewport_width = self.viewport_width_pixels();
        let max_left = (viewport_width - styles::PREFS_POPOVER_WIDTH_PIXELS - 12.0).max(8.0);
        if let Some((_, max_x, _, _)) = self.node_anchor_rect(DeskNode::PrefsBtn) {
            return (max_x - styles::PREFS_POPOVER_WIDTH_PIXELS).clamp(8.0, max_left);
        }
        max_left
    }
    pub(crate) fn prefs_popover_top_pixels(&self) -> f32 {
        if let Some((_, _, _, bottom_y)) = self.node_anchor_rect(DeskNode::PrefsBtn) {
            return (bottom_y + 6.0).max(8.0);
        }
        self.titlebar_height_pixels() + 4.0
    }
    pub(crate) fn titlebar_status_label(&self) -> String {
        if self.recording.active {
            return format!("REC {}f · {}", self.recording.frames.len(), self.active_stage_title());
        }
        if self.state.waits() {
            return format!("Working · {}", self.active_stage_title());
        }
        if self.is_on_void() {
            String::from("Void")
        } else {
            self.active_stage_title()
        }
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn projects_sidebar_icon(&self) -> SvgSource {
        marks::panel_collapse(true)
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn archive_icon(&self) -> SvgSource {
        marks::archive()
    }
    pub(crate) fn projects_new_hover_bg(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if matches!(self.theme, WorkbenchTheme::Washi) {
            palette.accent_bg
        } else {
            palette.btn_bg
        }
    }
    pub(crate) fn sidebar_hover_bg(&self) -> Colour {
        let ink = styles::chrome(self.theme).ink_primary;
        if matches!(self.theme, WorkbenchTheme::Washi) {
            Colour { alpha: 0.06, ..ink }
        } else {
            Colour { alpha: 0.07, ..ink }
        }
    }
    pub(crate) fn sidebar_press_bg(&self) -> Colour {
        let ink = styles::chrome(self.theme).ink_primary;
        if matches!(self.theme, WorkbenchTheme::Washi) {
            Colour { alpha: 0.11, ..ink }
        } else {
            Colour { alpha: 0.12, ..ink }
        }
    }
    pub(crate) fn archived_toggle_hover_bg(&self) -> Colour {
        if self.has_archived_projects() {
            self.sidebar_hover_bg()
        } else {
            Colour::CLEAR
        }
    }
    pub(crate) fn archived_toggle_press_bg(&self) -> Colour {
        if self.has_archived_projects() {
            self.sidebar_press_bg()
        } else {
            Colour::CLEAR
        }
    }
    pub(crate) fn projects_new_press_bg(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if matches!(self.theme, WorkbenchTheme::Washi) {
            palette.btn_bg
        } else {
            palette.header_bg
        }
    }
    pub(crate) fn projects_sidebar_tooltip(&self) -> &'static str {
        if self.projects_sidebar_open() {
            "Hide Projects sidebar"
        } else {
            "Show Projects sidebar"
        }
    }
    pub(crate) fn titlebar_status_dot_visible(&self) -> bool {
        self.recording.active || self.state.waits()
    }
    pub(crate) fn titlebar_status_dot_colour(&self) -> Colour {
        if self.recording.active {
            styles::HANKO_VERMILION
        } else {
            styles::chrome(self.theme).dot_working
        }
    }
    pub(crate) fn show_titlebar_collapse_btn(&self) -> bool {
        !self.is_on_void()
    }
    pub(crate) fn titlebar_collapse_icon(&self) -> SvgSource {
        if self.state.visibility() == Visibility::Minimized {
            self.edge_handle_chevron()
        } else {
            self.collapse_rail_icon()
        }
    }
    pub(crate) fn titlebar_collapse_tooltip(&self) -> &'static str {
        if self.state.visibility() == Visibility::Minimized {
            "Open Studio dock (F1)"
        } else {
            "Minimize dock to Play mode (F1)"
        }
    }
    pub(crate) fn window_max_icon(&self) -> SvgSource {
        if matches!(self.window_mode, Mode::Maximized) {
            self.icon(Icon::Copy)
        } else {
            self.icon(Icon::Box)
        }
    }
    pub(crate) fn window_max_tooltip(&self) -> &'static str {
        if matches!(self.window_mode, Mode::Maximized) {
            "Restore window"
        } else {
            "Maximize window"
        }
    }
    pub(crate) fn titlebar_close_icon_colour(&self) -> Colour {
        self.titlebar_win_icon_colour()
    }
    pub(crate) fn titlebar_win_icon_colour(&self) -> Colour {
        if self.window_focused {
            styles::chrome(self.theme).ink_secondary
        } else {
            styles::chrome(self.theme).ink_muted
        }
    }
    /// Quantized clock (`125 ms` steps, ~8 Hz) for subtle pulse/swirl indicators so active turns do not force
    /// 60 FPS full-tree layout and `DrawList` rebuilds inside WebAssembly while tools run.
    pub(crate) const fn animation_nanos(&self) -> u64 {
        const ANIMATION_QUANTUM_NANOS: u64 = 125_000_000;
        self.now_nanos - (self.now_nanos % ANIMATION_QUANTUM_NANOS)
    }
    /// Whether [`Desk`] currently needs `Tick` updates (active turn, recording pulse, or animated step playback).
    pub(crate) fn needs_tick(&self) -> bool {
        self.state.waits() || self.pending_step_frames > 0 || self.recording.active
    }
    /// Swirl phase `[0.0, 1.0)` for the cherry blossom stamp while Bloomery works on a request.
    pub(crate) fn sakura_swirl(&self) -> f32 {
        const SWIRL_CYCLE_NANOS: u64 = 2_800_000_000;
        if !self.state.waits() {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let phase = (self.animation_nanos() % SWIRL_CYCLE_NANOS) as f32 / SWIRL_CYCLE_NANOS as f32;

        phase
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn tip_delay(&self) -> Duration {
        TIP_DELAY_MILLIS
    }
    pub(crate) fn sidebar_rim(&self) -> Colour {
        styles::chrome(self.theme).sidebar_rim
    }
    pub(crate) fn header_rim(&self) -> Colour {
        styles::chrome(self.theme).header_rim
    }
    pub(crate) fn deck_rim(&self) -> Colour {
        styles::chrome(self.theme).deck_rim
    }
    pub(crate) fn composer_rim(&self) -> Colour {
        styles::chrome(self.theme).composer_rim
    }
    pub(crate) fn banner_rim(&self) -> Colour {
        styles::chrome(self.theme).banner_border
    }
    pub(crate) fn stamp_heart_colour(&self) -> Colour {
        styles::chrome(self.theme).stamp_heart
    }
    pub(crate) fn grip_colour(&self) -> Colour {
        styles::chrome(self.theme).grip_idle
    }
    pub(crate) fn grip_hover_colour(&self) -> Colour {
        styles::chrome(self.theme).grip_hover
    }
    pub(crate) fn accent_ink_colour(&self) -> Colour {
        styles::chrome(self.theme).accent_ink
    }
    pub(crate) fn working_dot_colour(&self) -> Colour {
        styles::chrome(self.theme).dot_working
    }
    pub(crate) fn rec_dot_colour(&self) -> Colour {
        let base = styles::chrome(self.theme).dot_danger;
        if !self.is_recording() {
            return base;
        }
        let pulse = thinking::strength(0, self.animation_nanos()).clamp(0.45, 1.0);
        Colour { alpha: pulse, ..base }
    }
    pub(crate) fn queue_dot_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.has_active_workers() {
            palette.dot_working
        } else {
            palette.dot_ready
        }
    }
    pub(crate) fn submit_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.ready_to_send() {
            palette.send_ready_ink
        } else {
            palette.send_idle_ink
        }
    }
    pub(crate) fn tool_icon_colour(&self, active: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if active {
            palette.tool_active_ink
        } else {
            palette.ink_secondary
        }
    }
    pub(crate) fn pen_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Pen)
    }
    pub(crate) fn arrow_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Arrow)
    }
    pub(crate) fn box_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Box)
    }
    pub(crate) fn pick_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Pick)
    }
    pub(crate) fn inspect_colour(&self) -> Colour {
        self.tool_icon_colour(self.is_inspect())
    }
    pub(crate) fn clear_icon_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_secondary
    }
    pub(crate) fn chevron_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_secondary
    }
    pub(crate) fn muted_chevron_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_muted
    }
    pub(crate) fn play_pause_icon(&self) -> SvgSource {
        if self.active_stage_paused() {
            marks::play()
        } else {
            marks::pause()
        }
    }
    pub(crate) fn play_pause_icon_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.active_stage_paused() {
            palette.accent_ink
        } else {
            palette.ink_primary
        }
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn collapse_rail_icon(&self) -> SvgSource {
        marks::panel_collapse(false)
    }
    pub(crate) fn edge_handle_chevron(&self) -> SvgSource {
        if self.is_left_rail() {
            Icon::ChevronRight.source()
        } else {
            Icon::ChevronLeft.source()
        }
    }
    pub(crate) fn resize_handle_colour(&self) -> Colour {
        styles::chrome(self.theme).sidebar_rim
    }
    pub(crate) fn resize_handle_hover_colour(&self) -> Colour {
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
    pub(crate) fn msg_bloom_angle(&self, swirling: bool) -> f32 {
        marks::bloom_turn(self.msg_swirl(swirling))
    }
    pub(crate) fn msg_heart_angle(&self, swirling: bool) -> f32 {
        -self.msg_bloom_angle(swirling)
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn hero_seal(&self) -> SvgSource {
        marks::seal(true)
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn mini_seal(&self) -> SvgSource {
        marks::seal(false)
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn blossom(&self) -> SvgSource {
        marks::blossom()
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn stamens(&self) -> SvgSource {
        marks::stamens()
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn icon(&self, icon: Icon) -> SvgSource {
        icon.source()
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn empty_images(&self) -> Images {
        Images::default()
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn brush_pixels(&self) -> Pixels {
        canvas::brush_disc()
    }
    pub(crate) fn close_popovers(&mut self) {
        self.prefs_menu_open = false;
        self.effort_menu_open = false;
    }
    pub(crate) fn handle_grip_event(&mut self, rest: &str) {
        if rest == "reset" {
            self.anchor = DockAnchor::BottomCenter;
            self.drag_pos = None;
            self.drag_target = None;
            if self.thread.is_empty() {
                self.state.recenter();
            }
            return;
        }
        let Some((phase, coords)) = rest.split_once(':') else {
            return;
        };
        let Some((xs, ys)) = coords.split_once(',') else {
            return;
        };
        let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
            return;
        };
        let pt = Vec2::new(x, y);
        let left_inset = self.projects_sidebar_width_pixels();
        let top_inset = self.titlebar_height_pixels();
        let void_w = (self.viewport_width_pixels() - left_inset).max(100.0);
        let void_h = (self.viewport_height_pixels() - top_inset).max(100.0);
        let rel = Vec2::new((pt.x - left_inset).max(0.0), (pt.y - top_inset).max(0.0));
        let nearest = DockAnchor::nearest(rel, void_w, void_h);
        match phase {
            "d" | "m" => {
                self.drag_pos = Some(pt);
                self.drag_target = Some(nearest);
            }
            "u" => {
                self.anchor = nearest;
                self.drag_pos = None;
                self.drag_target = None;
                if self.state.placement() == Placement::Centered {
                    self.state.dock_idle();
                }
            }
            _ => {}
        }
    }
    pub(crate) fn handle_resize_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if rest == "reset" {
            self.sidebar_width = styles::SIDEBAR_WIDTH_PIXELS;
            return self.sync_stage_rect(turn);
        }
        let Some((phase, xs)) = rest.split_once(':') else {
            return Ok(());
        };
        if !matches!(phase, "d" | "m" | "u") {
            return Ok(());
        }
        let Ok(x) = xs.parse::<f32>() else {
            return Ok(());
        };
        let vw = self.viewport_width_pixels();
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        let drawer_w = if self.queue_open() {
            self.desired_drawer_width_pixels()
        } else {
            0.0
        };
        let raw_width = match self.rail_side {
            RailSide::Right => (vw - drawer_w) - x,
            RailSide::Left => x - left_sidebar_w - drawer_w,
        };
        let max_rail = (vw - left_sidebar_w - drawer_w - 240.0).max(styles::SIDEBAR_WIDTH_PIXELS);
        let clamped_w = raw_width.clamp(styles::SIDEBAR_WIDTH_PIXELS, max_rail).round();
        if (self.sidebar_width - clamped_w).abs() < 0.5 {
            return Ok(());
        }
        self.sidebar_width = clamped_w;
        self.sync_stage_rect(turn)
    }
    pub(crate) fn handle_drawer_resize_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if rest == "reset" {
            self.drawer_expanded = false;
            self.drawer_width = styles::QUEUE_PANE_WIDTH_PIXELS;
            return self.sync_stage_rect(turn);
        }
        let Some((phase, xs)) = rest.split_once(':') else {
            return Ok(());
        };
        if !matches!(phase, "d" | "m" | "u") {
            return Ok(());
        }
        let Ok(x) = xs.parse::<f32>() else {
            return Ok(());
        };
        let vw = self.viewport_width_pixels();
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        let rail = self.sidebar_width_pixels();
        let raw_width = if self.is_on_void() {
            let right_edge = self.queue_pane_left_pixels() + self.queue_pane_width_pixels();
            right_edge - x
        } else {
            match self.rail_side {
                RailSide::Right => vw - x,
                RailSide::Left => x - left_sidebar_w,
            }
        };
        let max_drawer = if self.is_on_void() {
            (vw - 28.0).max(styles::QUEUE_PANE_WIDTH_PIXELS)
        } else {
            (vw - left_sidebar_w - rail - 240.0).max(styles::QUEUE_PANE_WIDTH_PIXELS)
        };
        let clamped_w = raw_width.clamp(260.0, max_drawer).round();
        if (self.drawer_width - clamped_w).abs() < 0.5 {
            return Ok(());
        }
        if self.is_on_void()
            && let Some(pos) = self.void_drawer_pos
        {
            let old_right = pos.x + self.drawer_width;
            self.void_drawer_pos = Some(Vec2::new((old_right - clamped_w).max(12.0), pos.y));
        }
        self.drawer_width = clamped_w;
        self.drawer_expanded = self.drawer_width >= 480.0;
        self.sync_stage_rect(turn)
    }
    pub(crate) fn handle_window_chrome_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if rest == "drag" {
            return self.window_drag(turn);
        }
        if rest == "max" {
            return self.window_toggle_maximize(turn);
        }
        if let Some(dir_code) = rest.strip_prefix("rs:") {
            let dir = match dir_code {
                "n" => ResizeDirection::North,
                "s" => ResizeDirection::South,
                "e" => ResizeDirection::East,
                "w" => ResizeDirection::West,
                "ne" => ResizeDirection::NorthEast,
                "nw" => ResizeDirection::NorthWest,
                "se" => ResizeDirection::SouthEast,
                "sw" => ResizeDirection::SouthWest,
                _ => return Ok(()),
            };
            return self.window_drag_resize(dir, turn);
        }
        Ok(())
    }
    pub(crate) fn window_drag(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).send(&DragWindow { window })?;
        }
        Ok(())
    }
    pub(crate) fn window_drag_resize(
        &self,
        direction: ResizeDirection,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).send(&DragResize { window, direction })?;
        }
        Ok(())
    }
    pub(crate) fn window_minimize(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).send(&MinimizeWindow { window })?;
        }
        Ok(())
    }
    pub(crate) fn window_toggle_maximize(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let next = if matches!(self.window_mode, Mode::Maximized) {
            Mode::Windowed
        } else {
            Mode::Maximized
        };
        self.window_mode = next;
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).ask(&SetMode { window, mode: next }, &DeskWindowMode)?;
        }
        self.sync_stage_rect(turn)
    }
    pub(crate) fn window_close(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).ask(&CloseWindow { window }, &DeskWindowClose)?;
        }
        Ok(())
    }
}

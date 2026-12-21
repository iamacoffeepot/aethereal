//! Window chrome, viewport/rail/drawer geometry, popover positioning, themes, and drag-resize handlers for [`Desk`].

use crate::desk_state::{DockDrag, VoidDrawerDrag, VoidDrawerPos};
use crate::items::RailSide;
use crate::live::{DeskWindowClose, DeskWindowMode};
use crate::{Desk, DeskNode, TIP_DELAY_MILLIS};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_desk_ui::canvas::{DockAnchor, ToolMode};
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
use aethereal_window::{CloseWindow, DragResize, DragWindow, MinimizeWindow, Mode, ResizeDirection, SetMode, Windows};
use core::time::Duration;

impl Desk {
    /// Active logical pixel width of the collapsible, resizable left Projects Sidebar (`0px` collapsed).
    #[must_use]
    pub fn projects_sidebar_width_pixels(&self) -> f32 {
        if !self.projects_sidebar_open() {
            return 0.0;
        }
        let max_width_pixels = self.projects_sidebar_max_width_pixels();
        self.projects_sidebar_width.clamp(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, max_width_pixels)
    }

    /// Maximum logical pixel width currently available to the left Projects Sidebar without overflowing the viewport.
    #[must_use]
    pub fn projects_sidebar_max_width_pixels(&self) -> f32 {
        let viewport_limit_pixels = if self.is_on_void() {
            (self.viewport_width_pixels() - 240.0).max(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS)
        } else {
            (self.viewport_width_pixels() - styles::SIDEBAR_WIDTH_PIXELS - 200.0)
                .max(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS)
        };
        styles::PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS.min(viewport_limit_pixels)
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

    #[must_use]
    pub fn desired_drawer_width_pixels(&self) -> f32 {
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
    pub fn is_sumi(&self) -> bool {
        self.theme == WorkbenchTheme::Sumi
    }

    #[must_use]
    pub fn is_obsidian(&self) -> bool {
        self.theme == WorkbenchTheme::Obsidian
    }

    #[must_use]
    pub fn is_kuro(&self) -> bool {
        self.theme == WorkbenchTheme::Kuro
    }

    #[must_use]
    pub fn is_washi(&self) -> bool {
        self.theme == WorkbenchTheme::Washi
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
        !self.is_on_void() && self.rail_side == RailSide::Right
    }

    #[must_use]
    pub fn show_right_rail_rim(&self) -> bool {
        !self.is_on_void() && self.rail_side == RailSide::Left
    }

    #[must_use]
    pub fn queue_pane_top_pixels(&self) -> f32 {
        if self.is_on_void() {
            let max_top = (self.viewport_height_pixels() - self.void_drawer_height_pixels() - 48.0).max(12.0);
            self.void_drawer_pos.position().map_or(12.0, |pos| pos.y.clamp(8.0, max_top))
        } else {
            0.0
        }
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

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn close_hover_bg(&self) -> Colour {
        // Deep crimson (#941b22 in sRGB, converted to linear RGB) so the white × keeps crisp contrast on hover.
        Colour::opaque(0.296, 0.011, 0.016)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn close_press_bg(&self) -> Colour {
        // Darker pressed crimson (#76141a in sRGB, converted to linear RGB).
        Colour::opaque(0.181, 0.007, 0.010)
    }

    #[must_use]
    pub fn effort_popover_left_pixels(&self) -> f32 {
        self.ui.laid(&DeskNode::EffortBtn.path()).map_or_else(
            || (self.viewport_width_pixels() - 240.0).max(10.0),
            |laid| {
                let max_left = (self.viewport_width_pixels() - 220.0).max(10.0);
                (laid.rect.min.x / laid.scale.max(0.001)).clamp(10.0, max_left)
            },
        )
    }

    #[must_use]
    pub fn effort_popover_top_pixels(&self) -> f32 {
        let mut fallback = 132.0_f32;
        if self.has_available_profiles() {
            let count = u16::try_from(self.stage_hub.available_profiles.len()).unwrap_or(u16::MAX);
            fallback += f32::from(count).mul_add(32.0, 34.0);
        }
        if self.has_available_models() {
            let count = u16::try_from(self.session_capabilities.available_models.len() + 1).unwrap_or(u16::MAX);
            fallback += f32::from(count).mul_add(32.0, 34.0);
        }
        let popover_height = self
            .ui
            .laid(&DeskNode::EffortPopover.path())
            .map(|laid| laid.rect.height() / laid.scale.max(0.001))
            .filter(|height| *height > 40.0)
            .unwrap_or(fallback);
        let max_top = (self.viewport_height_pixels() - popover_height - 10.0).max(42.0);
        self.ui.laid(&DeskNode::EffortBtn.path()).map_or_else(
            || (self.viewport_height_pixels() - popover_height - 46.0).clamp(42.0, max_top),
            |laid| ((laid.rect.min.y / laid.scale.max(0.001)) - popover_height - 6.0).clamp(42.0, max_top),
        )
    }

    pub fn handle_void_drawer_drag(&mut self, rest: &str) {
        if rest == "reset" {
            self.void_drawer_pos.reset();
            self.void_drawer_drag.clear();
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
                self.void_drawer_drag = VoidDrawerDrag::Dragging(Vec2::new(x - cur_x, y - cur_y));
            }
            "m" | "u" => {
                if let Some(off) = self.void_drawer_drag.offset() {
                    let max_x = (self.viewport_width_pixels() - self.queue_pane_width_pixels() - 12.0).max(12.0);
                    let max_y = (self.viewport_height_pixels() - self.void_drawer_height_pixels() - 48.0).max(8.0);
                    let pos = Vec2::new((x - off.x).clamp(12.0, max_x).round(), (y - off.y).clamp(8.0, max_y).round());
                    self.void_drawer_pos = VoidDrawerPos::Placed(pos);
                }
                if phase == "u" {
                    self.void_drawer_drag.clear();
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub fn show_queue_left_rim(&self) -> bool {
        self.is_on_void() || self.rail_side == RailSide::Right
    }

    #[must_use]
    pub fn show_queue_right_rim(&self) -> bool {
        !self.is_on_void() && self.rail_side == RailSide::Left
    }

    /// Logical left edge of the 368px Chat Rail: stays flush next to the Stage Well even when Queue Pane expands
    /// outward (`[Projects?] | [Stage] | [Chat 368] | [Queue 320]` on Right;
    /// `[Projects?] | [Queue 320] | [Chat 368] | [Stage]` on Left).
    #[must_use]
    pub fn rail_left_pixels(&self) -> f32 {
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

    #[must_use]
    pub fn rail_or_void_width_pixels(&self) -> f32 {
        if self.is_on_void() {
            (self.viewport_width_pixels() - self.projects_sidebar_width_pixels()).max(200.0)
        } else {
            self.sidebar_width_pixels()
        }
    }

    /// Logical left edge of the outward-expanding generalized Studio Drawer.
    #[must_use]
    pub fn queue_pane_left_pixels(&self) -> f32 {
        let viewport_width = self.viewport_width_pixels();
        if self.is_on_void() {
            let max_left = (viewport_width - self.queue_pane_width_pixels() - 14.0).max(14.0);
            return self.void_drawer_pos.position().map_or(max_left, |pos| pos.x.clamp(12.0, max_left));
        }
        let left_sidebar_w = self.projects_sidebar_width_pixels();
        match self.rail_side {
            RailSide::Right => self.rail_left_pixels() + self.sidebar_width_pixels(),
            RailSide::Left => left_sidebar_w,
        }
    }

    #[must_use]
    pub fn node_anchor_rect(&self, node: DeskNode) -> Option<(f32, f32, f32, f32)> {
        let laid = self.ui.laid(&node.path())?;
        let scale = laid.scale.max(0.001);
        Some((laid.rect.min.x / scale, laid.rect.max.x / scale, laid.rect.min.y / scale, laid.rect.max.y / scale))
    }

    #[must_use]
    pub fn prefs_popover_left_pixels(&self) -> f32 {
        let viewport_width = self.viewport_width_pixels();
        let max_left = (viewport_width - styles::PREFS_POPOVER_WIDTH_PIXELS - 12.0).max(8.0);
        if let Some((_, max_x, _, _)) = self.node_anchor_rect(DeskNode::PrefsBtn) {
            return (max_x - styles::PREFS_POPOVER_WIDTH_PIXELS).clamp(8.0, max_left);
        }
        max_left
    }

    #[must_use]
    pub fn prefs_popover_top_pixels(&self) -> f32 {
        if let Some((_, _, _, bottom_y)) = self.node_anchor_rect(DeskNode::PrefsBtn) {
            return (bottom_y + 6.0).max(8.0);
        }
        self.titlebar_height_pixels() + 4.0
    }

    #[must_use]
    pub fn titlebar_status_label(&self) -> String {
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
    pub fn mark_entry_kind(&self, is_dir: bool) -> SvgSource {
        if is_dir {
            marks::folder()
        } else {
            marks::file()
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
        self.prefs_menu_open = false;
        self.effort_menu_open = false;
    }

    pub fn handle_grip_event(&mut self, rest: &str) {
        if rest == "reset" {
            self.anchor = DockAnchor::BottomCenter;
            self.dock_drag.clear();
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
                self.dock_drag = DockDrag::Dragging { pos: pt, target: nearest };
            }
            "u" => {
                self.anchor = nearest;
                self.dock_drag.clear();
                if self.state.placement() == Placement::Centered {
                    self.state.dock_idle();
                }
            }
            _ => {}
        }
    }

    /// Dynamic character budget for project titles in the resizable left Projects Sidebar.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel budget converted to small char count"
    )]
    #[must_use]
    pub fn projects_sidebar_title_char_budget(&self) -> usize {
        ((self.projects_sidebar_width_pixels() - 94.0).max(42.0) / 6.0).floor() as usize
    }

    /// Dynamic character budget for agent labels in the resizable left Projects Sidebar.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel budget converted to small char count"
    )]
    #[must_use]
    pub fn projects_sidebar_agent_char_budget(&self) -> usize {
        ((self.projects_sidebar_width_pixels() - 65.0).max(42.0) / 7.0).floor() as usize
    }

    pub fn handle_projects_sidebar_resize_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if rest == "reset" {
            self.projects_sidebar_width = styles::PROJECTS_SIDEBAR_WIDTH_PIXELS;
            return self.sync_stage_rect(turn);
        }
        let Some((phase, xs)) = rest.split_once(':') else {
            return Ok(());
        };
        if phase != "m" {
            return Ok(());
        }
        let Ok(x) = xs.parse::<f32>() else {
            return Ok(());
        };
        let max_width_pixels = self.projects_sidebar_max_width_pixels();
        let centered_x = x + 3.0;
        let clamped_width_pixels =
            centered_x.clamp(styles::PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, max_width_pixels).round();
        if (self.projects_sidebar_width - clamped_width_pixels).abs() < 0.5 {
            return Ok(());
        }
        self.projects_sidebar_width = clamped_width_pixels;
        self.sync_stage_rect(turn)
    }

    pub fn handle_project_row_hover(&mut self, rest: &str) {
        let Some((phase, target)) = rest.split_once(':') else {
            return;
        };
        let Some((row_str, part_str)) = target.split_once(':') else {
            return;
        };
        let (Ok(row_id), Ok(part)) = (row_str.parse::<u64>(), part_str.parse::<u8>()) else {
            return;
        };
        match phase {
            "e" => {
                self.project_row_hover.active = Some((row_id, part));
            }
            "l" if self.project_row_hover.active == Some((row_id, part)) => {
                self.project_row_hover.active = None;
            }
            _ => {}
        }
    }

    pub fn handle_resize_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

    pub fn handle_drawer_resize_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
        if self.is_on_void() {
            if let Some(pos) = self.void_drawer_pos.position() {
                let old_right = pos.x + self.drawer_width;
                self.void_drawer_pos = VoidDrawerPos::Placed(Vec2::new((old_right - clamped_w).max(12.0), pos.y));
            }
        }
        self.drawer_width = clamped_w;
        self.drawer_expanded = self.drawer_width >= 480.0;
        self.sync_stage_rect(turn)
    }

    pub fn handle_window_chrome_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
            turn.to(path::<Windows>(())).ask(&SetMode { window, mode: next }, &DeskWindowMode)?;
        }
        self.sync_stage_rect(turn)
    }

    pub fn window_close(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window.id() {
            turn.to(path::<Windows>(())).ask(&CloseWindow { window }, &DeskWindowClose)?;
        }
        Ok(())
    }
}

//! Workbench theme palettes, chrome colors, dimensions, and Markdown prose styling.

use crate::canvas::DockAnchor;
use crate::state::Placement;
use crate::tool_group::ToolStatus;
use aethereal_data::Plain;
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_lattice::styles::{RADIUS_MODAL_PIXELS, RADIUS_POPOVER_PIXELS, gap, pad, prose as lattice_prose};
use aethereal_math::Vec2;
use aethereal_render::text::{Colour, Font};
use aethereal_ui::markdown::{Inks, Prose};
use aethereal_ui::prelude::*;

/// Default logical pixel width of the docked collapsible, resizable left Projects Sidebar (`Push Stage` mode).
pub const PROJECTS_SIDEBAR_WIDTH_PIXELS: f32 = 248.0;
/// Minimum logical pixel width of the resizable left Projects Sidebar.
pub const PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS: f32 = 160.0;
/// Maximum logical pixel width of the resizable left Projects Sidebar.
pub const PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS: f32 = 360.0;
/// Logical pixel width of the Chat Rail inside the Studio Dock (also its minimum resize width).
pub const SIDEBAR_WIDTH_PIXELS: f32 = 368.0;
/// Logical pixel width of the iconic floating Bloomery composer card and chat column on Void.
pub const VOID_CARD_WIDTH_PIXELS: f32 = 580.0;
/// Logical pixel height of the unified custom Studio window titlebar.
pub const TITLEBAR_HEIGHT_PIXELS: f32 = 36.0;

/// Default logical width of the centered Studio Settings modal slot.
pub const SETTINGS_MODAL_WIDTH_PIXELS: f32 = 720.0;

/// Default logical height of the centered Studio Settings modal slot.
pub const SETTINGS_MODAL_HEIGHT_PIXELS: f32 = 560.0;

/// Quiet hover wash tint over neutral surfaces in `theme`.
#[must_use]
pub fn hover_tint(theme: WorkbenchTheme) -> Colour {
    let ink = chrome(theme).ink_primary;
    if matches!(theme, WorkbenchTheme::Washi) {
        Colour { alpha: 0.06, ..ink }
    } else {
        Colour { alpha: 0.018, ..ink }
    }
}

/// Quiet press wash tint over neutral surfaces in `theme`.
#[must_use]
pub fn press_tint(theme: WorkbenchTheme) -> Colour {
    let ink = chrome(theme).ink_primary;
    if matches!(theme, WorkbenchTheme::Washi) {
        Colour { alpha: 0.11, ..ink }
    } else {
        Colour { alpha: 0.036, ..ink }
    }
}

/// Logical pixel thickness of the borderless window resize strips.
pub const WINDOW_RESIZE_EDGE_PIXELS: f32 = 6.0;
/// Logical pixel width of the borderless window corner resize hit zones.
pub const WINDOW_RESIZE_CORNER_PIXELS: f32 = 14.0;
/// Logical pixel height of the single-row simulation Stage Deck.
/// Logical pixel height of the contextual Stage Well Lens Strip (shown only when a Review or Demo lens is open).
pub const STAGE_LENS_STRIP_HEIGHT_PIXELS: f32 = 34.0;
/// Logical pixel width of the slim Play-mode floating pill collapse handle.
pub const EDGE_HANDLE_WIDTH_PIXELS: f32 = 24.0;
/// Logical pixel height of the slim Play-mode floating pill collapse handle.
pub const EDGE_HANDLE_HEIGHT_PIXELS: f32 = 58.0;
/// Flush logical pixel padding around the embedded game stage well (zero Void bleed).
pub const STAGE_WELL_PADDING: f32 = 0.0;

/// Warm hanko vermilion (`#c8432f`) for the seal frame.
pub const HANKO_VERMILION: Colour = Colour::opaque(0.578, 0.056, 0.028);
/// Sakura rose (`#d65a8f`) for the seal blossom.
pub const SAKURA_ROSE: Colour = Colour::opaque(0.672, 0.102, 0.274);
/// Plum iron (`#6e3f5a`) for the Washi light-mode blossom stamens and active Hanko accents.
pub const STAMP_PLUM: Colour = Colour::opaque(0.155, 0.049, 0.102);

/// Side length of the docked rail header Hanko blossom stamp in logical pixels.
pub const HERO_STAMP: f32 = 26.0;
/// Side length of the iconic centered Void Hanko blossom stamp in logical pixels.
pub const VOID_HERO_STAMP: f32 = 58.0;
/// Side length of the partner message Hanko stamp in logical pixels.
pub const MINI_STAMP: f32 = 24.0;
/// Side length of the thinking row Hanko stamp in logical pixels.
pub const THINKING_STAMP: f32 = 24.0;
/// Minimum width and height of the compact thinking indicator bubble in logical pixels.
pub const THINKING_BUBBLE: Vec2 = Vec2::new(128.0, 30.0);
/// Side length of fold and dropdown chevrons in logical pixels.
pub const CHEVRON_SIDE: f32 = 12.0;

/// Muted slate-rose for the thinking row pulsing dots.
pub const THINKING_DOT: Colour = Colour::opaque(0.54, 0.36, 0.44);

/// Indent of a tool group or muted note row so it aligns with reply bubbles beside their stamps.
pub const ASIDE_INDENT_PIXELS: f32 = MINI_STAMP + 8.0;

/// Opaque chrome palette choice for the Bloomery Studio workbench.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.workbench_theme")]
pub enum WorkbenchTheme {
    /// Crisp high-contrast charcoal-ink Sumi dark workbench chrome (default).
    #[default]
    Sumi,
    /// Neutral carbon-slate dark chrome with bright silver ink and crisp sky-blue accents.
    Obsidian,
    /// Warm roasted espresso-ash dark chrome with ivory ink and terracotta accents.
    Kuro,
    /// Authentic warm luminous Washi porcelain light workbench chrome.
    Washi,
}

impl WorkbenchTheme {
    /// Whether this theme uses a dark workbench palette (keeps the dark Sumi Void backdrop intact).
    #[must_use]
    pub const fn is_dark(self) -> bool {
        !matches!(self, Self::Washi)
    }

    /// Resolves the matching opaque `aethereal-lattice` [`Palette`] for shared widgets (`SegmentedControl`, `Disclosure`, `Lightbox`).
    #[must_use]
    pub fn lattice_palette(self) -> Palette {
        let lattice_theme = if self.is_dark() {
            Theme::Slate
        } else {
            Theme::Bloom
        };
        Palette::of(lattice_theme, Opacity::Solid)
    }
}

/// Resolved opaque surface, border, and ink tokens for a [`WorkbenchTheme`].
#[derive(Debug, Clone, Copy)]
pub struct ChromePalette {
    pub sidebar_bg: Colour,
    pub sidebar_rim: Colour,
    pub header_bg: Colour,
    pub header_rim: Colour,
    pub deck_rim: Colour,
    pub composer_bg: Colour,
    pub composer_rim: Colour,
    pub card_halo: Colour,
    pub card_bg: Colour,
    pub card_border: Colour,
    pub input_bg: Colour,
    pub input_border: Colour,
    pub ink_primary: Colour,
    pub ink_secondary: Colour,
    pub ink_muted: Colour,
    pub text_placeholder: Colour,
    pub disabled_ink: Colour,
    pub btn_bg: Colour,
    pub btn_border: Colour,
    pub btn_hover_border: Colour,
    pub disabled_border: Colour,
    pub accent_bg: Colour,
    pub accent_border: Colour,
    pub accent_ink: Colour,
    pub md_active_bg: Colour,
    pub md_active_border: Colour,
    pub md_active_ink: Colour,
    pub tool_active_bg: Colour,
    pub tool_active_border: Colour,
    pub tool_active_ink: Colour,
    pub paint_drawer_bg: Colour,
    pub send_ready_bg: Colour,
    pub send_ready_border: Colour,
    pub send_ready_ink: Colour,
    pub send_idle_bg: Colour,
    pub send_idle_border: Colour,
    pub send_idle_ink: Colour,
    pub stop_bg: Colour,
    pub stop_border: Colour,
    pub stop_ink: Colour,
    pub user_bubble_bg: Colour,
    pub user_bubble_border: Colour,
    pub partner_bubble_bg: Colour,
    pub partner_bubble_border: Colour,
    pub tool_group_bg: Colour,
    pub tool_group_border: Colour,
    pub code_bg: Colour,
    pub code_border: Colour,
    pub inline_code_ink: Colour,
    pub chip_bg: Colour,
    pub chip_border: Colour,
    pub thinking_bg: Colour,
    pub thinking_border: Colour,
    pub thinking_ink: Colour,
    pub tip_bg: Colour,
    pub tip_border: Colour,
    pub stamp_frame: Colour,
    pub stamp_blossom: Colour,
    pub stamp_heart: Colour,
    pub pill_bg: Colour,
    pub pill_border: Colour,
    pub swatch_ring: Colour,
    pub scroll_thumb: Colour,
    pub drawer_bg: Colour,
    pub popup_bg: Colour,
    pub popup_border: Colour,
    pub popup_hover: Colour,
    pub popup_selected: Colour,
    pub row_hover: Colour,
    pub row_selected: Colour,
    pub row_selected_hover: Colour,
    pub drawer_card_bg: Colour,
    pub drawer_card_border: Colour,
    pub dot_active: Colour,
    pub dot_working: Colour,
    pub dot_ready: Colour,
    pub dot_danger: Colour,
    pub status_reflex: Colour,
    pub status_needs_you: Colour,
    pub banner_bg: Colour,
    pub banner_border: Colour,
    pub banner_ink: Colour,
    pub alert_bg: Colour,
    pub alert_border: Colour,
    pub alert_ink: Colour,
    pub alert_btn_bg: Colour,
    pub alert_btn_border: Colour,
    pub grip_idle: Colour,
    pub grip_hover: Colour,
    pub lens_strip_bg: Colour,
    pub diff_add_bg: Colour,
    pub diff_add_ink: Colour,
    pub diff_del_bg: Colour,
    pub diff_del_ink: Colour,
    pub diff_hunk_bg: Colour,
    pub diff_hunk_ink: Colour,
    pub close_hover_bg: Colour,
    pub close_press_bg: Colour,
}

/// Converts 8-bit sRGB channel values (`0..=255`) into a linear-light opaque [`Colour`].
#[must_use]
pub fn rgb(red: u8, green: u8, blue: u8) -> Colour {
    fn channel(value: u8) -> f32 {
        let srgb = f32::from(value) / 255.0;
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    }
    Colour::opaque(channel(red), channel(green), channel(blue))
}

/// Warm paper shadow used by elevated popovers and modals on [`WorkbenchTheme::Washi`].
#[must_use]
pub fn desk_popup_shadow(theme: WorkbenchTheme) -> Shadow {
    if theme.is_dark() {
        return Shadow::POPUP;
    }
    Shadow { offset: Vec2::new(0.0, 4.0), blur: 16.0, spread: 0.0, colour: Colour { alpha: 0.20, ..rgb(58, 44, 32) } }
}

/// Shared elevated popover container style for Desk popovers, aligned with `aethereal-lattice` (`RADIUS_POPOVER_PIXELS`).
#[must_use]
pub fn desk_popover_surface(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        background: palette.popup_bg,
        border: Border { width: 1.0, colour: palette.popup_border },
        radius: RADIUS_POPOVER_PIXELS,
        shadow: Some(desk_popup_shadow(theme)),
        align_items: Alignment::Stretch,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Shared elevated modal card surface style for Desk dialogs, aligned with `aethereal-lattice` (`RADIUS_MODAL_PIXELS`).
#[must_use]
pub fn desk_modal_surface(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        background: palette.popup_bg,
        border: Border { width: 1.0, colour: palette.popup_border },
        radius: RADIUS_MODAL_PIXELS,
        shadow: Some(desk_popup_shadow(theme)),
        align_items: Alignment::Stretch,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Resolves the active opaque chrome palette tokens for `theme`.
#[must_use]
pub fn chrome(theme: WorkbenchTheme) -> ChromePalette {
    match theme {
        WorkbenchTheme::Sumi => sumi_chrome(),
        WorkbenchTheme::Obsidian => obsidian_chrome(),
        WorkbenchTheme::Kuro => kuro_chrome(),
        WorkbenchTheme::Washi => washi_chrome(),
    }
}

/// Cool neutral graphite Sumi palette with whisper-quiet `#23262e` hairlines, disciplined surface steps,
/// and a calibrated 3-tier ink ladder (`#eceef2` primary, `#a6adba` secondary, `#7e8698` muted).
fn sumi_chrome() -> ChromePalette {
    let rim = rgb(35, 38, 46);
    ChromePalette {
        sidebar_bg: rgb(17, 18, 22),
        sidebar_rim: rim,
        header_bg: rgb(19, 21, 26),
        header_rim: rim,
        deck_rim: rim,
        composer_bg: rgb(17, 19, 24),
        composer_rim: rim,
        card_halo: Colour { alpha: 0.28, ..rgb(38, 42, 54) },
        card_bg: rgb(24, 27, 34),
        card_border: rgb(40, 44, 54),
        input_bg: rgb(23, 25, 32),
        input_border: rgb(47, 52, 66),
        ink_primary: rgb(236, 238, 242),
        ink_secondary: rgb(166, 173, 186),
        ink_muted: rgb(126, 134, 152),
        text_placeholder: rgb(134, 142, 160),
        disabled_ink: Colour { alpha: 0.45, ..rgb(126, 134, 152) },
        btn_bg: rgb(26, 29, 36),
        btn_border: rgb(45, 49, 61),
        btn_hover_border: rgb(126, 134, 152),
        disabled_border: rgb(33, 36, 44),
        accent_bg: rgb(32, 39, 58),
        accent_border: rgb(120, 146, 232),
        accent_ink: rgb(240, 244, 255),
        md_active_bg: rgb(63, 87, 201),
        md_active_border: rgb(104, 128, 228),
        md_active_ink: rgb(255, 255, 255),
        tool_active_bg: rgb(63, 87, 201),
        tool_active_border: rgb(104, 128, 228),
        tool_active_ink: rgb(255, 255, 255),
        paint_drawer_bg: rgb(19, 21, 26),
        send_ready_bg: rgb(63, 87, 201),
        send_ready_border: rgb(104, 128, 228),
        send_ready_ink: rgb(255, 255, 255),
        send_idle_bg: rgb(28, 31, 40),
        send_idle_border: rgb(48, 53, 66),
        send_idle_ink: rgb(138, 146, 164),
        stop_bg: rgb(192, 62, 82),
        stop_border: rgb(223, 98, 118),
        stop_ink: rgb(255, 247, 248),
        user_bubble_bg: rgb(25, 28, 36),
        user_bubble_border: rgb(41, 46, 59),
        partner_bubble_bg: rgb(22, 24, 31),
        partner_bubble_border: rim,
        tool_group_bg: rgb(20, 22, 29),
        tool_group_border: rim,
        code_bg: rgb(15, 17, 22),
        code_border: rgb(36, 40, 50),
        inline_code_ink: rgb(164, 184, 248),
        chip_bg: rgb(25, 28, 36),
        chip_border: rgb(44, 48, 60),
        thinking_bg: rgb(23, 26, 34),
        thinking_border: rgb(42, 46, 58),
        thinking_ink: rgb(186, 194, 210),
        tip_bg: rgb(29, 32, 41),
        tip_border: rgb(58, 64, 82),
        stamp_frame: rgb(124, 72, 82),
        stamp_blossom: rgb(242, 156, 185),
        stamp_heart: rgb(202, 164, 188),
        pill_bg: rgb(22, 25, 32),
        pill_border: rgb(46, 50, 62),
        swatch_ring: rgb(236, 238, 242),
        scroll_thumb: rgb(68, 74, 92),
        drawer_bg: rgb(19, 21, 26),
        popup_bg: rgb(31, 33, 39),
        popup_border: rgb(66, 70, 81),
        popup_hover: rgb(40, 43, 50),
        popup_selected: rgb(46, 49, 58),
        row_hover: rgb(23, 25, 30),
        row_selected: rgb(33, 36, 44),
        row_selected_hover: rgb(38, 41, 50),
        drawer_card_bg: rgb(24, 27, 34),
        drawer_card_border: rgb(38, 42, 52),
        dot_active: rgb(139, 164, 245),
        dot_working: rgb(229, 181, 92),
        dot_ready: rgb(92, 201, 153),
        dot_danger: rgb(229, 107, 124),
        status_reflex: rgb(72, 198, 190),
        status_needs_you: rgb(238, 118, 164),
        banner_bg: rgb(42, 37, 25),
        banner_border: rgb(122, 98, 52),
        banner_ink: rgb(245, 224, 174),
        alert_bg: rgb(36, 20, 25),
        alert_border: rgb(90, 38, 52),
        alert_ink: rgb(245, 180, 190),
        alert_btn_bg: rgb(47, 25, 32),
        alert_btn_border: rgb(112, 50, 66),
        grip_idle: rgb(72, 78, 96),
        grip_hover: rgb(148, 158, 184),
        lens_strip_bg: rgb(16, 18, 22),
        diff_add_bg: rgb(20, 42, 34),
        diff_add_ink: rgb(148, 226, 184),
        diff_del_bg: rgb(48, 23, 30),
        diff_del_ink: rgb(244, 162, 176),
        diff_hunk_bg: rgb(24, 30, 46),
        diff_hunk_ink: rgb(164, 186, 244),
        close_hover_bg: rgb(148, 27, 34),
        close_press_bg: rgb(118, 20, 26),
    }
}

/// Pure neutral carbon-black Obsidian palette with crisp white typography, whisper-quiet `#1e2026` hairlines,
/// and clear sky-blue accents.
fn obsidian_chrome() -> ChromePalette {
    let rim = rgb(30, 32, 38);
    ChromePalette {
        sidebar_bg: rgb(13, 14, 17),
        sidebar_rim: rim,
        header_bg: rgb(16, 17, 21),
        header_rim: rim,
        deck_rim: rim,
        composer_bg: rgb(14, 15, 19),
        composer_rim: rim,
        card_halo: Colour { alpha: 0.28, ..rgb(34, 37, 45) },
        card_bg: rgb(21, 23, 28),
        card_border: rgb(36, 39, 47),
        input_bg: rgb(20, 22, 27),
        input_border: rgb(44, 48, 58),
        ink_primary: rgb(240, 242, 245),
        ink_secondary: rgb(164, 171, 184),
        ink_muted: rgb(124, 132, 146),
        text_placeholder: rgb(132, 140, 154),
        disabled_ink: Colour { alpha: 0.45, ..rgb(124, 132, 146) },
        btn_bg: rgb(23, 25, 30),
        btn_border: rgb(42, 45, 54),
        btn_hover_border: rgb(124, 132, 146),
        disabled_border: rgb(28, 30, 36),
        accent_bg: rgb(22, 42, 66),
        accent_border: rgb(96, 168, 255),
        accent_ink: rgb(244, 248, 255),
        md_active_bg: rgb(30, 102, 188),
        md_active_border: rgb(72, 142, 224),
        md_active_ink: rgb(255, 255, 255),
        tool_active_bg: rgb(30, 102, 188),
        tool_active_border: rgb(72, 142, 224),
        tool_active_ink: rgb(255, 255, 255),
        paint_drawer_bg: rgb(16, 17, 21),
        send_ready_bg: rgb(30, 102, 188),
        send_ready_border: rgb(72, 142, 224),
        send_ready_ink: rgb(255, 255, 255),
        send_idle_bg: rgb(25, 27, 33),
        send_idle_border: rgb(44, 47, 57),
        send_idle_ink: rgb(134, 142, 156),
        stop_bg: rgb(188, 60, 78),
        stop_border: rgb(220, 95, 112),
        stop_ink: rgb(255, 247, 248),
        user_bubble_bg: rgb(22, 24, 30),
        user_bubble_border: rgb(37, 40, 50),
        partner_bubble_bg: rgb(19, 21, 26),
        partner_bubble_border: rim,
        tool_group_bg: rgb(17, 19, 24),
        tool_group_border: rim,
        code_bg: rgb(11, 12, 15),
        code_border: rgb(32, 35, 43),
        inline_code_ink: rgb(126, 192, 255),
        chip_bg: rgb(22, 24, 30),
        chip_border: rgb(40, 43, 52),
        thinking_bg: rgb(21, 23, 29),
        thinking_border: rgb(38, 41, 50),
        thinking_ink: rgb(184, 191, 206),
        tip_bg: rgb(26, 28, 35),
        tip_border: rgb(52, 57, 70),
        stamp_frame: rgb(118, 68, 80),
        stamp_blossom: rgb(239, 160, 192),
        stamp_heart: rgb(156, 188, 224),
        pill_bg: rgb(18, 20, 25),
        pill_border: rgb(42, 45, 55),
        swatch_ring: rgb(240, 242, 245),
        scroll_thumb: rgb(62, 67, 80),
        drawer_bg: rgb(16, 17, 21),
        popup_bg: rgb(28, 29, 33),
        popup_border: rgb(61, 63, 69),
        popup_hover: rgb(37, 38, 43),
        popup_selected: rgb(43, 45, 50),
        row_hover: rgb(19, 20, 24),
        row_selected: rgb(30, 32, 37),
        row_selected_hover: rgb(35, 37, 43),
        drawer_card_bg: rgb(21, 23, 28),
        drawer_card_border: rgb(34, 37, 45),
        dot_active: rgb(96, 168, 255),
        dot_working: rgb(232, 185, 90),
        dot_ready: rgb(86, 199, 133),
        dot_danger: rgb(235, 108, 120),
        status_reflex: rgb(66, 204, 196),
        status_needs_you: rgb(242, 122, 170),
        banner_bg: rgb(38, 33, 22),
        banner_border: rgb(116, 94, 48),
        banner_ink: rgb(245, 224, 170),
        alert_bg: rgb(34, 18, 22),
        alert_border: rgb(87, 35, 46),
        alert_ink: rgb(244, 174, 184),
        alert_btn_bg: rgb(45, 23, 29),
        alert_btn_border: rgb(110, 46, 59),
        grip_idle: rgb(66, 71, 84),
        grip_hover: rgb(142, 152, 172),
        lens_strip_bg: rgb(12, 13, 16),
        diff_add_bg: rgb(16, 40, 28),
        diff_add_ink: rgb(138, 230, 168),
        diff_del_bg: rgb(46, 20, 25),
        diff_del_ink: rgb(246, 156, 164),
        diff_hunk_bg: rgb(18, 28, 44),
        diff_hunk_ink: rgb(144, 198, 252),
        close_hover_bg: rgb(148, 27, 34),
        close_press_bg: rgb(118, 20, 26),
    }
}

/// Warm smoked-charcoal Kuro palette pairing `#151311` surfaces and `#2b2622` hairlines with warm alabaster ink
/// and muted terracotta accents.
fn kuro_chrome() -> ChromePalette {
    let rim = rgb(43, 38, 34);
    ChromePalette {
        sidebar_bg: rgb(21, 19, 17),
        sidebar_rim: rim,
        header_bg: rgb(24, 22, 19),
        header_rim: rim,
        deck_rim: rim,
        composer_bg: rgb(22, 20, 17),
        composer_rim: rim,
        card_halo: Colour { alpha: 0.28, ..rgb(46, 40, 35) },
        card_bg: rgb(30, 26, 23),
        card_border: rgb(49, 43, 38),
        input_bg: rgb(29, 26, 22),
        input_border: rgb(59, 51, 45),
        ink_primary: rgb(239, 233, 224),
        ink_secondary: rgb(182, 170, 156),
        ink_muted: rgb(138, 128, 116),
        text_placeholder: rgb(146, 136, 124),
        disabled_ink: Colour { alpha: 0.45, ..rgb(138, 128, 116) },
        btn_bg: rgb(33, 29, 25),
        btn_border: rgb(56, 49, 43),
        btn_hover_border: rgb(138, 128, 116),
        disabled_border: rgb(40, 35, 31),
        accent_bg: rgb(58, 37, 29),
        accent_border: rgb(223, 140, 98),
        accent_ink: rgb(250, 244, 236),
        md_active_bg: rgb(164, 78, 48),
        md_active_border: rgb(204, 114, 80),
        md_active_ink: rgb(255, 252, 248),
        tool_active_bg: rgb(164, 78, 48),
        tool_active_border: rgb(204, 114, 80),
        tool_active_ink: rgb(255, 252, 248),
        paint_drawer_bg: rgb(24, 22, 19),
        send_ready_bg: rgb(164, 78, 48),
        send_ready_border: rgb(204, 114, 80),
        send_ready_ink: rgb(255, 252, 248),
        send_idle_bg: rgb(37, 32, 28),
        send_idle_border: rgb(59, 51, 45),
        send_idle_ink: rgb(150, 138, 126),
        stop_bg: rgb(180, 56, 68),
        stop_border: rgb(218, 101, 110),
        stop_ink: rgb(255, 247, 246),
        user_bubble_bg: rgb(32, 28, 24),
        user_bubble_border: rgb(51, 45, 39),
        partner_bubble_bg: rgb(27, 24, 21),
        partner_bubble_border: rim,
        tool_group_bg: rgb(25, 22, 19),
        tool_group_border: rim,
        code_bg: rgb(18, 16, 14),
        code_border: rgb(42, 37, 32),
        inline_code_ink: rgb(229, 157, 118),
        chip_bg: rgb(32, 28, 24),
        chip_border: rgb(53, 46, 40),
        thinking_bg: rgb(30, 26, 23),
        thinking_border: rgb(51, 45, 39),
        thinking_ink: rgb(202, 190, 176),
        tip_bg: rgb(36, 31, 27),
        tip_border: rgb(72, 63, 55),
        stamp_frame: rgb(132, 78, 66),
        stamp_blossom: rgb(240, 166, 180),
        stamp_heart: rgb(220, 160, 138),
        pill_bg: rgb(27, 24, 21),
        pill_border: rgb(56, 49, 43),
        swatch_ring: rgb(239, 233, 224),
        scroll_thumb: rgb(78, 69, 61),
        drawer_bg: rgb(24, 22, 19),
        popup_bg: rgb(37, 33, 29),
        popup_border: rgb(76, 69, 62),
        popup_hover: rgb(46, 41, 36),
        popup_selected: rgb(53, 47, 42),
        row_hover: rgb(27, 25, 22),
        row_selected: rgb(40, 35, 31),
        row_selected_hover: rgb(46, 41, 36),
        drawer_card_bg: rgb(30, 26, 23),
        drawer_card_border: rgb(47, 41, 36),
        dot_active: rgb(223, 140, 98),
        dot_working: rgb(230, 184, 100),
        dot_ready: rgb(114, 196, 148),
        dot_danger: rgb(229, 111, 118),
        status_reflex: rgb(82, 196, 184),
        status_needs_you: rgb(238, 124, 162),
        banner_bg: rgb(46, 38, 24),
        banner_border: rgb(130, 102, 52),
        banner_ink: rgb(248, 226, 178),
        alert_bg: rgb(41, 23, 22),
        alert_border: rgb(99, 46, 44),
        alert_ink: rgb(245, 184, 178),
        alert_btn_bg: rgb(54, 30, 28),
        alert_btn_border: rgb(122, 58, 55),
        grip_idle: rgb(82, 73, 65),
        grip_hover: rgb(166, 152, 136),
        lens_strip_bg: rgb(19, 17, 15),
        diff_add_bg: rgb(22, 42, 30),
        diff_add_ink: rgb(156, 226, 176),
        diff_del_bg: rgb(50, 24, 26),
        diff_del_ink: rgb(244, 164, 168),
        diff_hunk_bg: rgb(36, 30, 26),
        diff_hunk_ink: rgb(232, 176, 132),
        close_hover_bg: rgb(148, 27, 34),
        close_press_bg: rgb(118, 20, 26),
    }
}

/// Authentic warm luminous Washi Light palette faithful to original Bloomery paper, porcelain cards,
/// `#fbf7f2` input well, quiet `#c4bbb0` warm hairlines, deep sumi ink, and Hanko plum accents.
fn washi_chrome() -> ChromePalette {
    let control_border = rgb(196, 187, 176);
    let plum = STAMP_PLUM;
    let forged_iron = rgb(58, 52, 48);
    ChromePalette {
        sidebar_bg: rgb(248, 244, 238),
        sidebar_rim: rgb(218, 210, 200),
        header_bg: rgb(242, 236, 228),
        header_rim: rgb(218, 210, 200),
        deck_rim: rgb(216, 208, 198),
        composer_bg: rgb(244, 239, 231),
        composer_rim: rgb(218, 210, 200),
        card_halo: Colour { alpha: 0.20, ..rgb(94, 84, 76) },
        card_bg: rgb(252, 248, 243),
        card_border: rgb(206, 198, 188),
        input_bg: rgb(251, 247, 242),
        input_border: control_border,
        ink_primary: rgb(14, 12, 16),
        ink_secondary: rgb(46, 40, 36),
        ink_muted: rgb(78, 70, 64),
        text_placeholder: rgb(88, 80, 72),
        disabled_ink: rgb(134, 126, 117),
        btn_bg: rgb(252, 248, 243),
        btn_border: control_border,
        btn_hover_border: rgb(156, 146, 135),
        disabled_border: rgb(216, 209, 199),
        accent_bg: rgb(233, 224, 232),
        accent_border: rgb(110, 86, 108),
        accent_ink: rgb(78, 28, 58),
        md_active_bg: forged_iron,
        md_active_border: forged_iron,
        md_active_ink: rgb(252, 248, 243),
        tool_active_bg: plum,
        tool_active_border: plum,
        tool_active_ink: rgb(252, 248, 243),
        paint_drawer_bg: rgb(242, 236, 228),
        send_ready_bg: plum,
        send_ready_border: plum,
        send_ready_ink: rgb(252, 248, 243),
        send_idle_bg: rgb(234, 221, 225),
        send_idle_border: rgb(196, 170, 180),
        send_idle_ink: rgb(124, 96, 108),
        stop_bg: rgb(172, 44, 64),
        stop_border: rgb(136, 32, 48),
        stop_ink: rgb(255, 250, 251),
        user_bubble_bg: rgb(237, 230, 221),
        user_bubble_border: rgb(202, 192, 180),
        partner_bubble_bg: rgb(253, 250, 246),
        partner_bubble_border: rgb(212, 202, 190),
        tool_group_bg: rgb(243, 237, 229),
        tool_group_border: rgb(208, 198, 186),
        code_bg: rgb(242, 237, 230),
        code_border: control_border,
        inline_code_ink: rgb(30, 102, 65),
        chip_bg: rgb(238, 232, 223),
        chip_border: rgb(208, 199, 188),
        thinking_bg: rgb(244, 236, 234),
        thinking_border: rgb(206, 174, 178),
        thinking_ink: rgb(110, 63, 90),
        tip_bg: rgb(255, 253, 250),
        tip_border: rgb(166, 156, 146),
        stamp_frame: HANKO_VERMILION,
        stamp_blossom: SAKURA_ROSE,
        stamp_heart: plum,
        pill_bg: rgb(252, 248, 243),
        pill_border: control_border,
        swatch_ring: rgb(20, 16, 19),
        scroll_thumb: rgb(146, 136, 126),
        drawer_bg: rgb(248, 244, 238),
        popup_bg: rgb(255, 253, 250),
        popup_border: rgb(190, 181, 170),
        popup_hover: rgb(246, 241, 234),
        popup_selected: rgb(238, 231, 222),
        row_hover: rgb(242, 237, 230),
        row_selected: rgb(233, 226, 217),
        row_selected_hover: rgb(227, 219, 209),
        drawer_card_bg: rgb(252, 248, 243),
        drawer_card_border: rgb(212, 204, 194),
        dot_active: plum,
        dot_working: rgb(122, 83, 20),
        dot_ready: rgb(30, 102, 65),
        dot_danger: rgb(143, 36, 56),
        status_reflex: rgb(18, 114, 110),
        status_needs_you: rgb(168, 42, 92),
        banner_bg: rgb(250, 239, 214),
        banner_border: rgb(192, 142, 56),
        banner_ink: rgb(102, 66, 16),
        alert_bg: rgb(251, 236, 238),
        alert_border: rgb(217, 154, 164),
        alert_ink: rgb(135, 36, 52),
        alert_btn_bg: rgb(255, 248, 249),
        alert_btn_border: rgb(204, 138, 149),
        grip_idle: rgb(156, 146, 138),
        grip_hover: plum,
        lens_strip_bg: rgb(242, 236, 228),
        diff_add_bg: rgb(228, 243, 234),
        diff_add_ink: rgb(26, 94, 58),
        diff_del_bg: rgb(248, 232, 234),
        diff_del_ink: rgb(143, 36, 56),
        diff_hunk_bg: rgb(234, 230, 242),
        diff_hunk_ink: rgb(88, 62, 122),
        close_hover_bg: rgb(148, 27, 34),
        close_press_bg: rgb(118, 20, 26),
    }
}

/// Colour of one tool-call status indicator inside collapsible chat tool groups and worker step lists.
#[must_use]
pub fn tool_status_colour(status: ToolStatus, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match status {
        ToolStatus::Running => palette.dot_working,
        ToolStatus::Done => palette.dot_ready,
        ToolStatus::Failed | ToolStatus::Denied => palette.dot_danger,
    }
}

/// Computes horizontal `justify_content` and vertical `align_items` on the full-viewport `Row` for Void placement.
#[must_use]
pub const fn void_row_alignment(
    placement: Placement,
    anchor: DockAnchor,
    void_has_chat: bool,
) -> (Distribute, Alignment) {
    let docked = void_has_chat || matches!(placement, Placement::Docked);
    if !docked {
        return (Distribute::Center, Alignment::Center);
    }
    match anchor {
        DockAnchor::BottomCenter => (Distribute::Center, Alignment::End),
        DockAnchor::BottomLeft => (Distribute::Start, Alignment::End),
        DockAnchor::BottomRight => (Distribute::End, Alignment::End),
        DockAnchor::TopCenter => (Distribute::Center, Alignment::Start),
        DockAnchor::LeftCenter => (Distribute::Start, Alignment::Center),
        DockAnchor::RightCenter => (Distribute::End, Alignment::Center),
    }
}

/// High-contrast Markdown prose styling tailored to `theme`.
#[must_use]
pub fn bloom_prose(theme: WorkbenchTheme) -> Prose {
    let palette = chrome(theme);
    let base = lattice_prose(&theme.lattice_palette()).inks().clone();
    let body = Style {
        font: Font::Sans,
        font_size: 12.5,
        colour: palette.ink_primary,
        text_flow: Flow::Wraps,
        ..Style::default()
    };
    let heading = |size: f32| Style {
        font: Font::Sans,
        font_size: size,
        colour: palette.ink_primary,
        text_flow: Flow::Wraps,
        ..Style::default()
    };
    let code = Style {
        font: Font::Mono,
        font_size: 11.5,
        colour: palette.ink_primary,
        text_flow: Flow::Wraps,
        ..Style::default()
    };
    let link = match theme {
        WorkbenchTheme::Sumi => rgb(154, 178, 248),
        WorkbenchTheme::Obsidian => rgb(110, 182, 255),
        WorkbenchTheme::Kuro => rgb(236, 158, 114),
        WorkbenchTheme::Washi => rgb(46, 94, 158),
    };

    Prose::new(Inks {
        document: Style { gap: gap(0.0, 5.0), padding: pad(0.0, 0.0, 0.0, 0.0), ..Style::default() },
        paragraph: body.clone(),
        headings: [heading(16.0), heading(14.5), heading(13.0)],
        code_panel: Style {
            min_width: Length::Pixels(180.0),
            width: Length::Share(1.0),
            padding: pad(8.0, 8.0, 6.0, 6.0),
            background: palette.code_bg,
            border: Border { width: 1.0, colour: palette.code_border },
            radius: 7.0,
            ..Style::default()
        },
        code,
        quote: Style {
            padding: pad(8.0, 4.0, 2.0, 2.0),
            border: Border { width: 1.0, colour: palette.tool_group_border },
            radius: 4.0,
            ..Style::default()
        },
        rule: Style {
            width: Length::Share(1.0),
            height: Length::Pixels(1.0),
            background: palette.sidebar_rim,
            ..Style::default()
        },
        list: Style { gap: gap(0.0, 4.0), ..Style::default() },
        item: Style { gap: gap(6.0, 0.0), align_items: Alignment::Start, ..Style::default() },
        marker: Style { min_width: Length::Pixels(14.0), shrink: 0.0, ..body.clone() },
        table: Style {
            gap: gap(1.0, 1.0),
            background: palette.code_border,
            border: Border { width: 1.0, colour: palette.code_border },
            ..Style::default()
        },
        head_cell: Style {
            padding: pad(5.0, 5.0, 3.0, 3.0),
            background: palette.tool_group_bg,
            colour: palette.ink_primary,
            ..body.clone()
        },
        cell: Style {
            padding: pad(5.0, 5.0, 3.0, 3.0),
            background: palette.partner_bubble_bg,
            colour: palette.ink_primary,
            ..body
        },
        strong: palette.ink_primary,
        emphasis: palette.ink_secondary,
        inline_code: palette.inline_code_ink,
        link,
        ..base
    })
}

#[cfg(test)]
mod tests {
    use super::{WorkbenchTheme, chrome};
    use aethereal_ui::{contrast_ratio, perceptual_distance};

    const ALL_THEMES: [WorkbenchTheme; 4] =
        [WorkbenchTheme::Sumi, WorkbenchTheme::Obsidian, WorkbenchTheme::Kuro, WorkbenchTheme::Washi];

    #[test]
    fn all_workbench_themes_separate_popups_and_meet_wcag_ink_contrast() {
        for theme in ALL_THEMES {
            let p = chrome(theme);

            // Popups must stand visibly apart from every base chrome surface.
            for (name, base) in [
                ("sidebar_bg", p.sidebar_bg),
                ("header_bg", p.header_bg),
                ("drawer_bg", p.drawer_bg),
                ("card_bg", p.card_bg),
                ("drawer_card_bg", p.drawer_card_bg),
                ("input_bg", p.input_bg),
            ] {
                let fill_delta = perceptual_distance(p.popup_bg, base);
                let border_delta = perceptual_distance(p.popup_border, base);
                assert!(
                    fill_delta >= 0.03,
                    "{theme:?}: popup_bg too close to {name} (sRGB delta {fill_delta:.3} < 0.03)",
                );
                assert!(
                    border_delta >= 0.15,
                    "{theme:?}: popup_border too close to {name} (sRGB delta {border_delta:.3} < 0.15)",
                );
            }

            // Text ink contrast across all primary opaque surfaces including popups.
            for (name, bg) in [
                ("sidebar_bg", p.sidebar_bg),
                ("header_bg", p.header_bg),
                ("drawer_bg", p.drawer_bg),
                ("card_bg", p.card_bg),
                ("input_bg", p.input_bg),
                ("popup_bg", p.popup_bg),
            ] {
                assert!(
                    contrast_ratio(p.ink_primary, bg) >= 7.0,
                    "{theme:?}: ink_primary on {name} contrast {:.2} < 7.0",
                    contrast_ratio(p.ink_primary, bg),
                );
                assert!(
                    contrast_ratio(p.ink_secondary, bg) >= 4.5,
                    "{theme:?}: ink_secondary on {name} contrast {:.2} < 4.5",
                    contrast_ratio(p.ink_secondary, bg),
                );
                assert!(
                    contrast_ratio(p.ink_muted, bg) >= 3.0,
                    "{theme:?}: ink_muted on {name} contrast {:.2} < 3.0",
                    contrast_ratio(p.ink_muted, bg),
                );
            }

            // Placeholder text contrast on input and base surfaces.
            let placeholder_input = contrast_ratio(p.text_placeholder, p.input_bg);
            assert!(
                placeholder_input >= 4.5,
                "{theme:?}: text_placeholder on input_bg contrast {placeholder_input:.2} < 4.5",
            );

            // Semantic primary accent buttons, banners, and diff ink pairs must all meet WCAG AA (>= 4.5:1).
            for (label, fg, bg, min_ratio) in [
                ("send_ready", p.send_ready_ink, p.send_ready_bg, 4.5),
                ("md_active", p.md_active_ink, p.md_active_bg, 4.5),
                ("tool_active", p.tool_active_ink, p.tool_active_bg, 4.5),
                ("stop", p.stop_ink, p.stop_bg, 4.5),
                ("accent", p.accent_ink, p.accent_bg, 4.5),
                ("banner", p.banner_ink, p.banner_bg, 4.5),
                ("alert", p.alert_ink, p.alert_bg, 4.5),
                ("alert_btn", p.alert_ink, p.alert_btn_bg, 4.5),
                ("diff_add", p.diff_add_ink, p.diff_add_bg, 4.5),
                ("diff_del", p.diff_del_ink, p.diff_del_bg, 4.5),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(ratio >= min_ratio, "{theme:?}: {label} contrast {ratio:.2} < {min_ratio}");
            }
        }
    }

    #[test]
    fn washi_placeholders_badges_archived_footer_and_disabled_buttons_meet_contrast_rules() {
        use crate::styles::{
            SabiTone, outline_action_btn, outline_action_btn_text, projects_archived_label, tone_pill, tone_pill_text,
        };
        use aethereal_ui::composite_over;

        let washi = chrome(WorkbenchTheme::Washi);

        // Placeholders on Washi Light must exceed 4.8:1 on input wells and 4.5:1 on paper chrome.
        assert!(
            contrast_ratio(washi.text_placeholder, washi.input_bg) >= 4.8,
            "Washi text_placeholder on input_bg contrast {:.2} < 4.8",
            contrast_ratio(washi.text_placeholder, washi.input_bg),
        );

        // Semantic badges (Worker/Clean, ExpertGate/Warn, OwnerGate/Danger) must meet WCAG AA (>= 4.5:1)
        // against their composited pastel pill surfaces on both Dark and Light themes.
        for theme in ALL_THEMES {
            let base = chrome(theme).sidebar_bg;
            for tone in [SabiTone::Muted, SabiTone::Clean, SabiTone::Warn, SabiTone::Danger] {
                let surface = composite_over(tone_pill(theme, tone).background, base);
                let ink = tone_pill_text(theme, tone).colour;
                let ratio = contrast_ratio(ink, surface);
                assert!(ratio >= 4.5, "{theme:?} tone_pill({tone:?}) contrast {ratio:.2} < 4.5");
            }
        }

        // Muted `+ Archived (0)` footer label on Washi Light stays legible (>= 4.5:1) while quieter than enabled.
        let archived_disabled = projects_archived_label(WorkbenchTheme::Washi, false).colour;
        let archived_enabled = projects_archived_label(WorkbenchTheme::Washi, true).colour;
        let disabled_ratio = contrast_ratio(archived_disabled, washi.sidebar_bg);
        let enabled_ratio = contrast_ratio(archived_enabled, washi.sidebar_bg);
        assert!(disabled_ratio >= 4.5, "Washi disabled Archived label contrast {disabled_ratio:.2} < 4.5");
        assert!(disabled_ratio < enabled_ratio, "Washi disabled Archived label must be quieter than enabled");

        // Disabled Washi action buttons must be clearly quieter than enabled buttons in both border and ink.
        let en_text = outline_action_btn_text(WorkbenchTheme::Washi, true).colour;
        let dis_text = outline_action_btn_text(WorkbenchTheme::Washi, false).colour;
        assert!(
            contrast_ratio(dis_text, washi.header_bg) >= 3.0,
            "Washi disabled button ink on header_bg contrast {:.2} < 3.0 UI floor",
            contrast_ratio(dis_text, washi.header_bg),
        );
        assert!(
            contrast_ratio(dis_text, washi.drawer_card_bg) < contrast_ratio(en_text, washi.drawer_card_bg) * 0.5,
            "Washi disabled button ink should be markedly quieter than enabled ink",
        );
        let en_border = outline_action_btn(WorkbenchTheme::Washi, true).border.colour;
        let dis_border = outline_action_btn(WorkbenchTheme::Washi, false).border.colour;
        assert!(
            perceptual_distance(dis_border, washi.drawer_card_bg)
                < perceptual_distance(en_border, washi.drawer_card_bg),
            "Washi disabled button border should be softer than enabled border",
        );
    }

    #[test]
    fn all_desk_popovers_and_modals_share_lattice_radii_and_popup_shadow() {
        use super::desk_popup_shadow;
        use crate::styles::{
            agent_dropdown_panel, agent_history_popover_panel, agent_switcher_panel, delete_project_modal_card,
            effort_popover_panel, effort_submenu_panel, file_branch_panel, tree_create_popover,
        };
        use aethereal_lattice::styles::{RADIUS_MODAL_PIXELS, RADIUS_POPOVER_PIXELS};
        use aethereal_ui::Shadow;

        for theme in ALL_THEMES {
            let p = chrome(theme);
            let expected_shadow = desk_popup_shadow(theme);
            if theme.is_dark() {
                assert_eq!(expected_shadow, Shadow::POPUP, "{theme:?}: dark themes must keep Shadow::POPUP");
            } else {
                assert_ne!(expected_shadow, Shadow::POPUP, "Washi must use warm paper shadow");
                assert!((expected_shadow.blur - 16.0).abs() < f32::EPSILON);
                assert!((expected_shadow.offset.y - 4.0).abs() < f32::EPSILON);
                assert!((expected_shadow.colour.alpha - 0.20).abs() < 0.001);
            }
            for (name, style) in [
                ("effort_popover_panel", effort_popover_panel(theme)),
                ("effort_submenu_panel", effort_submenu_panel(theme)),
                ("agent_dropdown_panel", agent_dropdown_panel(theme)),
                ("agent_switcher_panel", agent_switcher_panel(theme)),
                ("agent_history_popover_panel", agent_history_popover_panel(theme)),
                ("file_branch_panel", file_branch_panel(theme)),
                ("tree_create_popover", tree_create_popover(theme)),
            ] {
                assert_eq!(style.background, p.popup_bg, "{theme:?} {name}: must use popup_bg");
                assert_eq!(style.radius, RADIUS_POPOVER_PIXELS, "{theme:?} {name}: must use RADIUS_POPOVER_PIXELS");
                assert_eq!(style.shadow, Some(expected_shadow), "{theme:?} {name}: must carry theme popup shadow");
            }
            let (name, modal) = ("delete_project_modal_card", delete_project_modal_card(theme));
            assert_eq!(modal.background, p.popup_bg, "{theme:?} {name}: must use popup_bg");
            assert_eq!(modal.radius, RADIUS_MODAL_PIXELS, "{theme:?} {name}: must use RADIUS_MODAL_PIXELS");
            assert_eq!(modal.shadow, Some(expected_shadow), "{theme:?} {name}: must carry theme popup shadow");
        }
    }

    #[test]
    fn tree_and_popup_selection_steps_separate_strictly_in_every_theme() {
        for theme in ALL_THEMES {
            let p = chrome(theme);

            let row_hover_dist = perceptual_distance(p.row_hover, p.sidebar_bg);
            let row_selected_dist = perceptual_distance(p.row_selected, p.sidebar_bg);
            let row_selected_hover_dist = perceptual_distance(p.row_selected_hover, p.sidebar_bg);
            assert!(
                row_selected_dist > row_hover_dist,
                "{theme:?}: row_selected ({row_selected_dist:.4}) must sit strictly further from sidebar_bg than row_hover ({row_hover_dist:.4})",
            );
            assert!(
                row_selected_hover_dist > row_selected_dist,
                "{theme:?}: row_selected_hover ({row_selected_hover_dist:.4}) must sit strictly further from sidebar_bg than row_selected ({row_selected_dist:.4})",
            );
            assert!(
                perceptual_distance(p.row_selected_hover, p.row_hover) > 0.01,
                "{theme:?}: row_selected_hover must stay visually distinct from row_hover",
            );

            let popup_hover_dist = perceptual_distance(p.popup_hover, p.popup_bg);
            let popup_selected_dist = perceptual_distance(p.popup_selected, p.popup_bg);
            assert!(
                popup_selected_dist > popup_hover_dist,
                "{theme:?}: popup_selected ({popup_selected_dist:.4}) must sit strictly further from popup_bg than popup_hover ({popup_hover_dist:.4})",
            );
        }
    }
}

//! Workbench theme palettes, chrome colors, dimensions, and Markdown prose styling.

use crate::canvas::DockAnchor;
use crate::state::Placement;
use crate::tool_group::ToolStatus;
use aethereal_bloomery_stage::WorkerPhase;
use aethereal_data::Plain;
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_lattice::styles::{RADIUS_MODAL_PIXELS, RADIUS_POPOVER_PIXELS, gap, pad, prose as lattice_prose};
use aethereal_math::Vec2;
use aethereal_render::text::{Colour, Font};
use aethereal_ui::markdown::{Inks, Prose};
use aethereal_ui::prelude::*;

/// Default logical pixel width of the docked collapsible, resizable left Projects Sidebar (`Push Stage` mode).
pub const PROJECTS_SIDEBAR_WIDTH_PIXELS: f32 = 196.0;
/// Minimum logical pixel width of the resizable left Projects Sidebar.
pub const PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS: f32 = 160.0;
/// Maximum logical pixel width of the resizable left Projects Sidebar.
pub const PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS: f32 = 360.0;
/// Logical pixel width of the Chat Rail inside the Studio Dock (also its minimum resize width).
pub const SIDEBAR_WIDTH_PIXELS: f32 = 368.0;
/// Logical pixel width of the compact outward-expanding right-side Studio Drawer.
pub const QUEUE_PANE_WIDTH_PIXELS: f32 = 320.0;
/// Logical pixel width of the expanded Studio Drawer when reviewing patches or inspecting files.
pub const QUEUE_PANE_EXPANDED_WIDTH_PIXELS: f32 = 560.0;
pub const EXPANDED_DOCK_WIDTH_PIXELS: f32 = SIDEBAR_WIDTH_PIXELS + QUEUE_PANE_WIDTH_PIXELS;
/// Logical pixel width of the iconic floating Bloomery composer card and chat column on Void.
pub const VOID_CARD_WIDTH_PIXELS: f32 = 580.0;
/// Logical pixel width of the compact anchored Workspace Preferences popover panel.
pub const PREFS_POPOVER_WIDTH_PIXELS: f32 = 248.0;
/// Logical pixel height of the unified custom Studio window titlebar.
pub const TITLEBAR_HEIGHT_PIXELS: f32 = 36.0;
/// Logical pixel thickness of the borderless window resize strips.
pub const WINDOW_RESIZE_EDGE_PIXELS: f32 = 6.0;
/// Logical pixel width of the borderless window corner resize hit zones.
pub const WINDOW_RESIZE_CORNER_PIXELS: f32 = 14.0;
/// Logical pixel height of the single-row simulation Stage Deck.
/// Logical pixel height of the contextual Stage Well Lens Strip (shown only when a Review or Demo lens is open).
pub const STAGE_LENS_STRIP_HEIGHT_PIXELS: f32 = 32.0;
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

    /// Cycles between dark and light themes.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Sumi | Self::Obsidian | Self::Kuro => Self::Washi,
            Self::Washi => Self::Sumi,
        }
    }

    /// Short display label for the theme.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sumi => "Sumi",
            Self::Obsidian => "Obsidian",
            Self::Kuro => "Kuro",
            Self::Washi => "Washi",
        }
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
    pub btn_bg: Colour,
    pub btn_border: Colour,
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
    pub drawer_card_bg: Colour,
    pub drawer_card_border: Colour,
    pub xray_bg: Colour,
    pub xray_border: Colour,
    pub dot_active: Colour,
    pub dot_working: Colour,
    pub dot_ready: Colour,
    pub dot_danger: Colour,
    pub banner_bg: Colour,
    pub banner_border: Colour,
    pub banner_ink: Colour,
    pub grip_idle: Colour,
    pub grip_hover: Colour,
    pub lens_strip_bg: Colour,
    pub diff_add_bg: Colour,
    pub diff_add_ink: Colour,
    pub diff_del_bg: Colour,
    pub diff_del_ink: Colour,
    pub diff_hunk_bg: Colour,
    pub diff_hunk_ink: Colour,
    pub blank_hint_bg: Colour,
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

/// Shared elevated popover container style for Desk popovers, aligned with `aethereal-lattice` (`RADIUS_POPOVER_PIXELS` + `Shadow::POPUP`).
#[must_use]
pub fn desk_popover_surface(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        background: palette.popup_bg,
        border: Border { width: 1.0, colour: palette.popup_border },
        radius: RADIUS_POPOVER_PIXELS,
        shadow: Some(Shadow::POPUP),
        align_items: Alignment::Stretch,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Shared elevated modal card surface style for Desk dialogs, aligned with `aethereal-lattice` (`RADIUS_MODAL_PIXELS` + `Shadow::POPUP`).
#[must_use]
pub fn desk_modal_surface(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        background: palette.popup_bg,
        border: Border { width: 1.0, colour: palette.popup_border },
        radius: RADIUS_MODAL_PIXELS,
        shadow: Some(Shadow::POPUP),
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

/// Crisp high-contrast Sumi charcoal-ink palette tuned for sharp readability on dark displays:
/// `#12151d` rail, `#171b26` header/deck/drawer, `#1f2433` cards & input well, `#48526e` crisp borders,
/// `#f5f7fc` primary ink, `#c6d0e3` secondary ink, and `#9ca9c4` muted ink.
fn sumi_chrome() -> ChromePalette {
    let rim = rgb(72, 82, 110);
    ChromePalette {
        sidebar_bg: rgb(18, 21, 29),
        sidebar_rim: rim,
        header_bg: rgb(22, 26, 36),
        header_rim: rim,
        deck_rim: rim,
        composer_bg: rgb(21, 25, 35),
        composer_rim: rim,
        card_halo: Colour { alpha: 0.48, ..rgb(78, 90, 122) },
        card_bg: rgb(27, 32, 44),
        card_border: rgb(82, 94, 126),
        input_bg: rgb(31, 37, 52),
        input_border: rgb(92, 105, 138),
        ink_primary: rgb(245, 247, 252),
        ink_secondary: rgb(198, 208, 227),
        ink_muted: rgb(156, 169, 196),
        btn_bg: rgb(31, 37, 52),
        btn_border: rgb(80, 92, 122),
        accent_bg: rgb(46, 60, 96),
        accent_border: rgb(124, 150, 235),
        accent_ink: rgb(248, 250, 255),
        md_active_bg: rgb(116, 142, 226),
        md_active_border: rgb(154, 176, 245),
        md_active_ink: rgb(252, 253, 255),
        tool_active_bg: rgb(116, 142, 226),
        tool_active_border: rgb(154, 176, 245),
        tool_active_ink: rgb(252, 253, 255),
        paint_drawer_bg: rgb(22, 26, 38),
        send_ready_bg: rgb(116, 142, 226),
        send_ready_border: rgb(154, 176, 245),
        send_ready_ink: rgb(252, 253, 255),
        send_idle_bg: rgb(38, 44, 62),
        send_idle_border: rgb(78, 89, 118),
        send_idle_ink: rgb(166, 178, 204),
        stop_bg: rgb(162, 52, 70),
        stop_border: rgb(214, 92, 112),
        stop_ink: rgb(255, 245, 247),
        user_bubble_bg: rgb(38, 46, 66),
        user_bubble_border: rgb(82, 95, 128),
        partner_bubble_bg: rgb(29, 34, 48),
        partner_bubble_border: rim,
        tool_group_bg: rgb(24, 28, 40),
        tool_group_border: rim,
        code_bg: rgb(14, 17, 24),
        code_border: rim,
        inline_code_ink: rgb(156, 179, 246),
        chip_bg: rgb(33, 39, 55),
        chip_border: rgb(82, 94, 126),
        thinking_bg: rgb(28, 33, 47),
        thinking_border: rgb(84, 96, 128),
        thinking_ink: rgb(216, 224, 240),
        tip_bg: rgb(36, 42, 58),
        tip_border: rgb(112, 126, 164),
        stamp_frame: rgb(232, 118, 102),
        stamp_blossom: rgb(246, 152, 186),
        stamp_heart: rgb(214, 174, 200),
        pill_bg: rgb(24, 28, 40),
        pill_border: rgb(88, 100, 132),
        swatch_ring: rgb(245, 247, 252),
        scroll_thumb: rgb(114, 128, 160),
        drawer_bg: rgb(22, 26, 37),
        popup_bg: rgb(39, 46, 64),
        popup_border: rgb(104, 118, 154),
        drawer_card_bg: rgb(30, 35, 49),
        drawer_card_border: rim,
        xray_bg: rgb(18, 21, 29),
        xray_border: rim,
        dot_active: rgb(146, 170, 244),
        dot_working: rgb(240, 190, 96),
        dot_ready: rgb(104, 214, 164),
        dot_danger: rgb(238, 112, 130),
        banner_bg: rgb(52, 46, 30),
        banner_border: rgb(184, 148, 76),
        banner_ink: rgb(248, 228, 178),
        grip_idle: rgb(116, 128, 158),
        grip_hover: rgb(188, 202, 232),
        lens_strip_bg: rgb(15, 18, 25),
        diff_add_bg: rgb(22, 48, 38),
        diff_add_ink: rgb(158, 234, 192),
        diff_del_bg: rgb(58, 27, 35),
        diff_del_ink: rgb(246, 160, 174),
        diff_hunk_bg: rgb(28, 36, 56),
        diff_hunk_ink: rgb(172, 194, 248),
        blank_hint_bg: Colour { alpha: 0.88, ..rgb(18, 21, 29) },
        close_hover_bg: rgb(148, 27, 34),
        close_press_bg: rgb(118, 20, 26),
    }
}

/// Cool neutral carbon-slate Obsidian palette with crisp white typography and clear cyan-blue accents.
fn obsidian_chrome() -> ChromePalette {
    let rim = rgb(66, 74, 88);
    ChromePalette {
        sidebar_bg: rgb(13, 15, 18),
        sidebar_rim: rim,
        header_bg: rgb(18, 21, 26),
        header_rim: rim,
        deck_rim: rim,
        composer_bg: rgb(17, 20, 25),
        composer_rim: rim,
        card_halo: Colour { alpha: 0.48, ..rgb(72, 82, 98) },
        card_bg: rgb(23, 27, 34),
        card_border: rgb(76, 86, 102),
        input_bg: rgb(28, 32, 40),
        input_border: rgb(88, 99, 118),
        ink_primary: rgb(248, 250, 252),
        ink_secondary: rgb(202, 210, 222),
        ink_muted: rgb(154, 165, 182),
        btn_bg: rgb(28, 33, 41),
        btn_border: rgb(74, 84, 100),
        accent_bg: rgb(28, 54, 84),
        accent_border: rgb(88, 166, 255),
        accent_ink: rgb(248, 251, 255),
        md_active_bg: rgb(62, 138, 228),
        md_active_border: rgb(108, 178, 255),
        md_active_ink: rgb(252, 254, 255),
        tool_active_bg: rgb(62, 138, 228),
        tool_active_border: rgb(108, 178, 255),
        tool_active_ink: rgb(252, 254, 255),
        paint_drawer_bg: rgb(18, 21, 27),
        send_ready_bg: rgb(62, 138, 228),
        send_ready_border: rgb(108, 178, 255),
        send_ready_ink: rgb(252, 254, 255),
        send_idle_bg: rgb(33, 38, 47),
        send_idle_border: rgb(70, 79, 94),
        send_idle_ink: rgb(164, 174, 190),
        stop_bg: rgb(168, 48, 62),
        stop_border: rgb(224, 88, 104),
        stop_ink: rgb(255, 246, 247),
        user_bubble_bg: rgb(30, 38, 50),
        user_bubble_border: rgb(72, 86, 108),
        partner_bubble_bg: rgb(24, 28, 35),
        partner_bubble_border: rim,
        tool_group_bg: rgb(20, 24, 30),
        tool_group_border: rim,
        code_bg: rgb(10, 12, 15),
        code_border: rim,
        inline_code_ink: rgb(121, 192, 255),
        chip_bg: rgb(28, 33, 42),
        chip_border: rgb(74, 84, 100),
        thinking_bg: rgb(23, 27, 34),
        thinking_border: rgb(76, 86, 102),
        thinking_ink: rgb(214, 222, 234),
        tip_bg: rgb(33, 38, 48),
        tip_border: rgb(100, 114, 136),
        stamp_frame: rgb(230, 122, 118),
        stamp_blossom: rgb(242, 162, 198),
        stamp_heart: rgb(168, 198, 232),
        pill_bg: rgb(20, 24, 30),
        pill_border: rgb(80, 90, 108),
        swatch_ring: rgb(248, 250, 252),
        scroll_thumb: rgb(108, 118, 136),
        drawer_bg: rgb(18, 21, 26),
        popup_bg: rgb(36, 42, 53),
        popup_border: rgb(92, 104, 124),
        drawer_card_bg: rgb(25, 29, 36),
        drawer_card_border: rim,
        xray_bg: rgb(13, 15, 18),
        xray_border: rim,
        dot_active: rgb(88, 166, 255),
        dot_working: rgb(242, 192, 86),
        dot_ready: rgb(86, 211, 134),
        dot_danger: rgb(248, 110, 118),
        banner_bg: rgb(48, 42, 26),
        banner_border: rgb(184, 148, 66),
        banner_ink: rgb(248, 228, 174),
        grip_idle: rgb(108, 118, 136),
        grip_hover: rgb(180, 194, 214),
        lens_strip_bg: rgb(11, 13, 16),
        diff_add_bg: rgb(18, 46, 32),
        diff_add_ink: rgb(146, 238, 176),
        diff_del_bg: rgb(56, 24, 29),
        diff_del_ink: rgb(250, 158, 164),
        diff_hunk_bg: rgb(22, 34, 52),
        diff_hunk_ink: rgb(152, 204, 255),
        blank_hint_bg: Colour { alpha: 0.88, ..rgb(13, 15, 18) },
        close_hover_bg: rgb(148, 27, 34),
        close_press_bg: rgb(118, 20, 26),
    }
}

/// Warm roasted-ink Kuro palette pairing deep charcoal-espresso surfaces with warm ivory text and terracotta accents.
fn kuro_chrome() -> ChromePalette {
    let rim = rgb(86, 77, 69);
    ChromePalette {
        sidebar_bg: rgb(22, 19, 17),
        sidebar_rim: rim,
        header_bg: rgb(28, 24, 21),
        header_rim: rim,
        deck_rim: rim,
        composer_bg: rgb(27, 23, 20),
        composer_rim: rim,
        card_halo: Colour { alpha: 0.48, ..rgb(94, 83, 73) },
        card_bg: rgb(35, 30, 26),
        card_border: rgb(98, 88, 78),
        input_bg: rgb(41, 35, 30),
        input_border: rgb(110, 98, 86),
        ink_primary: rgb(247, 241, 232),
        ink_secondary: rgb(210, 200, 186),
        ink_muted: rgb(168, 156, 142),
        btn_bg: rgb(40, 34, 29),
        btn_border: rgb(94, 84, 74),
        accent_bg: rgb(74, 46, 38),
        accent_border: rgb(224, 132, 94),
        accent_ink: rgb(252, 245, 238),
        md_active_bg: rgb(198, 102, 72),
        md_active_border: rgb(232, 140, 108),
        md_active_ink: rgb(255, 248, 242),
        tool_active_bg: rgb(198, 102, 72),
        tool_active_border: rgb(232, 140, 108),
        tool_active_ink: rgb(255, 248, 242),
        paint_drawer_bg: rgb(29, 25, 22),
        send_ready_bg: rgb(198, 102, 72),
        send_ready_border: rgb(232, 140, 108),
        send_ready_ink: rgb(255, 248, 242),
        send_idle_bg: rgb(47, 40, 35),
        send_idle_border: rgb(90, 80, 70),
        send_idle_ink: rgb(178, 166, 152),
        stop_bg: rgb(164, 52, 62),
        stop_border: rgb(218, 92, 104),
        stop_ink: rgb(255, 246, 246),
        user_bubble_bg: rgb(49, 41, 35),
        user_bubble_border: rgb(98, 86, 74),
        partner_bubble_bg: rgb(37, 32, 28),
        partner_bubble_border: rim,
        tool_group_bg: rgb(31, 27, 23),
        tool_group_border: rim,
        code_bg: rgb(18, 15, 13),
        code_border: rim,
        inline_code_ink: rgb(236, 162, 120),
        chip_bg: rgb(42, 36, 31),
        chip_border: rgb(96, 86, 76),
        thinking_bg: rgb(36, 31, 27),
        thinking_border: rgb(98, 86, 76),
        thinking_ink: rgb(224, 212, 198),
        tip_bg: rgb(48, 41, 36),
        tip_border: rgb(128, 115, 102),
        stamp_frame: rgb(236, 134, 102),
        stamp_blossom: rgb(248, 168, 182),
        stamp_heart: rgb(232, 168, 146),
        pill_bg: rgb(31, 27, 23),
        pill_border: rgb(100, 88, 76),
        swatch_ring: rgb(247, 241, 232),
        scroll_thumb: rgb(126, 114, 102),
        drawer_bg: rgb(28, 24, 21),
        popup_bg: rgb(52, 45, 39),
        popup_border: rgb(120, 108, 96),
        drawer_card_bg: rgb(38, 33, 28),
        drawer_card_border: rim,
        xray_bg: rgb(22, 19, 17),
        xray_border: rim,
        dot_active: rgb(228, 140, 104),
        dot_working: rgb(242, 196, 102),
        dot_ready: rgb(122, 208, 156),
        dot_danger: rgb(236, 114, 120),
        banner_bg: rgb(56, 46, 28),
        banner_border: rgb(190, 150, 74),
        banner_ink: rgb(250, 230, 182),
        grip_idle: rgb(128, 116, 104),
        grip_hover: rgb(206, 192, 174),
        lens_strip_bg: rgb(18, 15, 13),
        diff_add_bg: rgb(26, 48, 34),
        diff_add_ink: rgb(164, 232, 182),
        diff_del_bg: rgb(60, 28, 30),
        diff_del_ink: rgb(246, 162, 166),
        diff_hunk_bg: rgb(42, 35, 30),
        diff_hunk_ink: rgb(236, 180, 136),
        blank_hint_bg: Colour { alpha: 0.88, ..rgb(22, 19, 17) },
        close_hover_bg: rgb(148, 27, 34),
        close_press_bg: rgb(118, 20, 26),
    }
}

/// Authentic warm luminous Washi Light palette faithful to original Bloomery paper, porcelain cards,
/// `#fbf7f2` input well, `#948b83` warm-iron hairlines, `#141013` deep sumi ink, and Hanko plum accents.
fn washi_chrome() -> ChromePalette {
    let input_edge = rgb(148, 139, 131);
    let plum = STAMP_PLUM;
    let forged_iron = rgb(58, 52, 48);
    ChromePalette {
        sidebar_bg: rgb(247, 243, 237),
        sidebar_rim: rgb(206, 196, 184),
        header_bg: rgb(242, 236, 228),
        header_rim: rgb(206, 196, 184),
        deck_rim: rgb(204, 194, 182),
        composer_bg: rgb(244, 239, 231),
        composer_rim: rgb(206, 196, 184),
        card_halo: Colour { alpha: 0.20, ..rgb(94, 84, 76) },
        card_bg: rgb(252, 248, 243),
        card_border: rgb(192, 182, 170),
        input_bg: rgb(251, 247, 242),
        input_border: input_edge,
        ink_primary: rgb(14, 12, 16),
        ink_secondary: rgb(46, 40, 36),
        ink_muted: rgb(78, 70, 64),
        btn_bg: rgb(252, 248, 243),
        btn_border: input_edge,
        accent_bg: rgb(228, 218, 226),
        accent_border: plum,
        accent_ink: rgb(88, 30, 64),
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
        code_border: input_edge,
        inline_code_ink: rgb(37, 113, 88),
        chip_bg: rgb(238, 232, 223),
        chip_border: rgb(196, 186, 174),
        thinking_bg: rgb(244, 236, 234),
        thinking_border: rgb(201, 163, 168),
        thinking_ink: rgb(110, 63, 90),
        tip_bg: rgb(255, 253, 250),
        tip_border: rgb(156, 146, 136),
        stamp_frame: HANKO_VERMILION,
        stamp_blossom: SAKURA_ROSE,
        stamp_heart: plum,
        pill_bg: rgb(252, 248, 243),
        pill_border: input_edge,
        swatch_ring: rgb(20, 16, 19),
        scroll_thumb: rgb(136, 126, 116),
        drawer_bg: rgb(242, 236, 228),
        popup_bg: rgb(255, 253, 250),
        popup_border: rgb(166, 155, 144),
        drawer_card_bg: rgb(252, 248, 243),
        drawer_card_border: rgb(206, 196, 184),
        xray_bg: rgb(237, 231, 222),
        xray_border: rgb(202, 192, 180),
        dot_active: plum,
        dot_working: rgb(190, 130, 38),
        dot_ready: rgb(52, 138, 102),
        dot_danger: rgb(186, 58, 72),
        banner_bg: rgb(250, 239, 214),
        banner_border: rgb(192, 142, 56),
        banner_ink: rgb(102, 66, 16),
        grip_idle: rgb(156, 146, 138),
        grip_hover: plum,
        lens_strip_bg: rgb(237, 231, 222),
        diff_add_bg: rgb(228, 243, 234),
        diff_add_ink: rgb(28, 104, 68),
        diff_del_bg: rgb(248, 232, 234),
        diff_del_ink: rgb(156, 46, 62),
        diff_hunk_bg: rgb(234, 230, 242),
        diff_hunk_ink: rgb(88, 62, 122),
        blank_hint_bg: Colour { alpha: 0.88, ..rgb(247, 243, 237) },
        close_hover_bg: rgb(148, 27, 34),
        close_press_bg: rgb(118, 20, 26),
    }
}

/// Colour of the 6px status dot for one background worker phase.
#[must_use]
pub fn worker_phase_dot_colour(phase: WorkerPhase, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match phase {
        WorkerPhase::Editing | WorkerPhase::Compiling | WorkerPhase::Verifying => palette.dot_working,
        WorkerPhase::Done => palette.dot_ready,
        WorkerPhase::Failed => palette.dot_danger,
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

            // Semantic button, banner, and diff ink pairs.
            for (label, fg, bg, min_ratio) in [
                ("send_ready", p.send_ready_ink, p.send_ready_bg, 3.0),
                ("stop", p.stop_ink, p.stop_bg, 3.0),
                ("accent", p.accent_ink, p.accent_bg, 3.0),
                ("banner", p.banner_ink, p.banner_bg, 4.5),
                ("diff_add", p.diff_add_ink, p.diff_add_bg, 4.5),
                ("diff_del", p.diff_del_ink, p.diff_del_bg, 4.5),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(ratio >= min_ratio, "{theme:?}: {label} contrast {ratio:.2} < {min_ratio}");
            }
        }
    }

    #[test]
    fn all_desk_popovers_and_modals_share_lattice_radii_and_popup_shadow() {
        use crate::styles::{
            agent_dropdown_panel, agent_history_popover_panel, bloom_modal_card, effort_popover_panel,
            effort_submenu_panel, file_branch_panel, prefs_popover_panel,
        };
        use aethereal_lattice::styles::{RADIUS_MODAL_PIXELS, RADIUS_POPOVER_PIXELS};
        use aethereal_ui::Shadow;

        for theme in ALL_THEMES {
            let p = chrome(theme);
            for (name, style) in [
                ("prefs_popover_panel", prefs_popover_panel(theme)),
                ("effort_popover_panel", effort_popover_panel(theme)),
                ("effort_submenu_panel", effort_submenu_panel(theme)),
                ("agent_dropdown_panel", agent_dropdown_panel(theme)),
                ("agent_history_popover_panel", agent_history_popover_panel(theme)),
                ("file_branch_panel", file_branch_panel(theme)),
            ] {
                assert_eq!(style.background, p.popup_bg, "{theme:?} {name}: must use popup_bg");
                assert_eq!(style.radius, RADIUS_POPOVER_PIXELS, "{theme:?} {name}: must use RADIUS_POPOVER_PIXELS");
                assert_eq!(style.shadow, Some(Shadow::POPUP), "{theme:?} {name}: must carry Shadow::POPUP");
            }
            let modal = bloom_modal_card(theme);
            assert_eq!(modal.background, p.popup_bg, "{theme:?} bloom_modal_card: must use popup_bg");
            assert_eq!(modal.radius, RADIUS_MODAL_PIXELS, "{theme:?} bloom_modal_card: must use RADIUS_MODAL_PIXELS");
            assert_eq!(modal.shadow, Some(Shadow::POPUP), "{theme:?} bloom_modal_card: must carry Shadow::POPUP");
        }
    }
}

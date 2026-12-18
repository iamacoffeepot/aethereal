//! Studio v5 layout styles for [`Desk`](super::Desk), featuring Sumi Dark & Washi Light themed surfaces, a decluttered
//! 42px Rail Header with `[Q]` on the far right, a single-row 36px Stage Deck, a flush embedded Sidebar composer with
//! vertically aligned inline `MD` and Model/Effort chip, a pure draggable Void card with a top-right Studio capsule,
//! a slim 20×56px edge-latched `<` handle, left-aligned Stage Dropdown items, and full-width Stage Well Code Review
//! & Ephemeral Demo Lens surfaces.

use super::canvas::INKS;
use super::{DiffLineKind, DockAnchor, Placement, ToolStatus};
use aethereal_bloomery_stage::WorkerPhase;
use aethereal_data::Plain;
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_lattice::styles::{gap, pad, prose as lattice_prose};
use aethereal_math::Vec2;
use aethereal_render::text::{Align, Colour, Font};
use aethereal_ui::markdown::{Inks, Prose};
use aethereal_ui::prelude::*;

/// Logical pixel width of the Chat Rail inside the Studio Dock (also its minimum resize width).
pub const SIDEBAR_WIDTH_PIXELS: f32 = 368.0;
/// Logical pixel width of the compact outward-expanding right-side Studio Drawer.
pub const QUEUE_PANE_WIDTH_PIXELS: f32 = 320.0;
/// Logical pixel width of the expanded Studio Drawer when reviewing patches or inspecting files.
pub const QUEUE_PANE_EXPANDED_WIDTH_PIXELS: f32 = 560.0;
#[cfg(test)]
pub const EXPANDED_DOCK_WIDTH_PIXELS: f32 = SIDEBAR_WIDTH_PIXELS + QUEUE_PANE_WIDTH_PIXELS;
/// Logical pixel width of the iconic floating Bloomery composer card and chat column on Void.
pub const VOID_CARD_WIDTH_PIXELS: f32 = 580.0;
/// Logical pixel width of the compact anchored Stage Selector dropdown panel.
pub const STAGE_DROPDOWN_WIDTH_PIXELS: f32 = 252.0;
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
const ASIDE_INDENT_PIXELS: f32 = MINI_STAMP + 8.0;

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
    pub stamp_heart: Colour,
    pub pill_bg: Colour,
    pub pill_border: Colour,
    pub swatch_ring: Colour,
    pub scroll_thumb: Colour,
    pub drawer_bg: Colour,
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
    pub sabi_banner_bg: Colour,
    pub diff_add_bg: Colour,
    pub diff_add_ink: Colour,
    pub diff_del_bg: Colour,
    pub diff_del_ink: Colour,
    pub diff_hunk_bg: Colour,
    pub diff_hunk_ink: Colour,
    pub blank_hint_bg: Colour,
}

/// Converts 8-bit sRGB channel values (`0..=255`) into a linear-light opaque [`Colour`].
#[must_use]
fn rgb(red: u8, green: u8, blue: u8) -> Colour {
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
        tip_bg: rgb(14, 17, 24),
        tip_border: rgb(92, 106, 140),
        stamp_heart: rgb(214, 174, 200),
        pill_bg: rgb(24, 28, 40),
        pill_border: rgb(88, 100, 132),
        swatch_ring: rgb(245, 247, 252),
        scroll_thumb: rgb(114, 128, 160),
        drawer_bg: rgb(22, 26, 37),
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
        sabi_banner_bg: rgb(24, 28, 40),
        diff_add_bg: rgb(22, 48, 38),
        diff_add_ink: rgb(158, 234, 192),
        diff_del_bg: rgb(58, 27, 35),
        diff_del_ink: rgb(246, 160, 174),
        diff_hunk_bg: rgb(28, 36, 56),
        diff_hunk_ink: rgb(172, 194, 248),
        blank_hint_bg: Colour { alpha: 0.88, ..rgb(18, 21, 29) },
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
        tip_bg: rgb(10, 12, 16),
        tip_border: rgb(84, 96, 114),
        stamp_heart: rgb(168, 198, 232),
        pill_bg: rgb(20, 24, 30),
        pill_border: rgb(80, 90, 108),
        swatch_ring: rgb(248, 250, 252),
        scroll_thumb: rgb(108, 118, 136),
        drawer_bg: rgb(18, 21, 26),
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
        sabi_banner_bg: rgb(20, 24, 30),
        diff_add_bg: rgb(18, 46, 32),
        diff_add_ink: rgb(146, 238, 176),
        diff_del_bg: rgb(56, 24, 29),
        diff_del_ink: rgb(250, 158, 164),
        diff_hunk_bg: rgb(22, 34, 52),
        diff_hunk_ink: rgb(152, 204, 255),
        blank_hint_bg: Colour { alpha: 0.88, ..rgb(13, 15, 18) },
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
        tip_bg: rgb(18, 15, 13),
        tip_border: rgb(106, 94, 82),
        stamp_heart: rgb(232, 168, 146),
        pill_bg: rgb(31, 27, 23),
        pill_border: rgb(100, 88, 76),
        swatch_ring: rgb(247, 241, 232),
        scroll_thumb: rgb(126, 114, 102),
        drawer_bg: rgb(28, 24, 21),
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
        sabi_banner_bg: rgb(31, 27, 23),
        diff_add_bg: rgb(26, 48, 34),
        diff_add_ink: rgb(164, 232, 182),
        diff_del_bg: rgb(60, 28, 30),
        diff_del_ink: rgb(246, 162, 166),
        diff_hunk_bg: rgb(42, 35, 30),
        diff_hunk_ink: rgb(236, 180, 136),
        blank_hint_bg: Colour { alpha: 0.88, ..rgb(22, 19, 17) },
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
        ink_primary: rgb(20, 16, 19),
        ink_secondary: rgb(89, 81, 75),
        ink_muted: rgb(128, 118, 110),
        btn_bg: rgb(252, 248, 243),
        btn_border: input_edge,
        accent_bg: rgb(232, 224, 230),
        accent_border: plum,
        accent_ink: plum,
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
        tip_bg: rgb(253, 250, 246),
        tip_border: input_edge,
        stamp_heart: plum,
        pill_bg: rgb(252, 248, 243),
        pill_border: input_edge,
        swatch_ring: rgb(20, 16, 19),
        scroll_thumb: rgb(136, 126, 116),
        drawer_bg: rgb(242, 236, 228),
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
        sabi_banner_bg: rgb(241, 235, 226),
        diff_add_bg: rgb(228, 243, 234),
        diff_add_ink: rgb(28, 104, 68),
        diff_del_bg: rgb(248, 232, 234),
        diff_del_ink: rgb(156, 46, 62),
        diff_hunk_bg: rgb(234, 230, 242),
        diff_hunk_ink: rgb(88, 62, 122),
        blank_hint_bg: Colour { alpha: 0.88, ..rgb(247, 243, 237) },
    }
}

/// Colour of the 6px status dot for one background worker phase.
#[must_use]
fn worker_phase_dot_colour(phase: WorkerPhase, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match phase {
        WorkerPhase::Editing | WorkerPhase::Compiling | WorkerPhase::Verifying => palette.dot_working,
        WorkerPhase::Done => palette.dot_ready,
        WorkerPhase::Failed => palette.dot_danger,
    }
}

/// Colour of one tool-call status indicator inside collapsible chat tool groups and worker step lists.
#[must_use]
fn tool_status_colour(status: ToolStatus, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match status {
        ToolStatus::Running => palette.dot_working,
        ToolStatus::Done => palette.dot_ready,
        ToolStatus::Failed | ToolStatus::Denied => palette.dot_danger,
    }
}

/// Computes horizontal `justify_content` and vertical `align_items` on the full-viewport `Row` for Void placement.
#[must_use]
const fn void_row_alignment(placement: Placement, anchor: DockAnchor, void_has_chat: bool) -> (Distribute, Alignment) {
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

aethereal_ui::style! {
    /// Full-viewport transparent container.
    pub whole {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
    }

    /// Hidden 1x1 preload image keeping the cached soft anti-aliased brush disc resident.
    pub brush_preload {
        width: Length::Pixels(1.0),
        height: Length::Pixels(1.0),
    }

    /// Transparent Stage Well region for blank stages so the live themed GPU Sumi/Washi Void shines directly through.
    pub blank_stage_canvas(left_pixels: f32, top_pixels: f32, width_pixels: f32, height_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(height_pixels),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        padding: pad(16.0, 16.0, 16.0, 16.0),
        justify_content: Distribute::End,
        align_items: Alignment::Start,
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        background: Colour::CLEAR,
    }

    /// Subtle quiet corner hint pill rendered inside an empty blank stage over the live themed GPU Void.
    pub blank_stage_hint_pill(theme: WorkbenchTheme) {
        radius: 7.0,
        padding: pad(10.0, 10.0, 5.0, 5.0),
        background: chrome(theme).blank_hint_bg,
        border: Border { width: 1.0, colour: chrome(theme).sidebar_rim },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Quiet corner hint label inside a blank stage.
    pub blank_stage_hint_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Full-viewport stack hosting the Studio Dock, optional Expanded Queue Pane, Void Floating Desk, and Popovers.
    pub workspace_frame {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        min_height: Length::Pixels(0.0),
        columns: vec![Track::Share(1.0)],
        rows: vec![Track::Share(1.0)],
    }

    /// Flexible workspace region directly below the 36px Studio Titlebar.
    pub workspace_body {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        columns: vec![Track::Share(1.0)],
        rows: vec![Track::Share(1.0)],
    }

    /// Outer 36px unified Studio window titlebar shell with 1px bottom hairline.
    pub studio_titlebar_shell(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(TITLEBAR_HEIGHT_PIXELS),
        background: chrome(theme).header_bg,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Inner row of the 36px Studio Titlebar holding left stage controls, center drag/status zone, and right window chrome.
    pub studio_titlebar_row {
        width: Length::Share(1.0),
        height: Length::Pixels(TITLEBAR_HEIGHT_PIXELS - 1.0),
        padding: pad(10.0, 6.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Left cluster inside the Studio Titlebar (`✿ Bloomery` + Stage Picker + New Stage).
    pub titlebar_left_cluster {
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Expandable center drag zone inside the Studio Titlebar (drag to move, double-click to maximize/restore).
    pub titlebar_drag_slot {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(24.0),
        height: Length::Share(1.0),
    }

    /// Quiet centered status capsule inside the titlebar drag zone (pointer-transparent so the whole center drags).
    pub titlebar_status_pill(_theme: WorkbenchTheme, recording: bool, _waiting: bool) {
        height: Length::Pixels(22.0),
        radius: 6.0,
        padding: pad(9.0, 9.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        background: if recording {
            Colour { alpha: 0.14, ..HANKO_VERMILION }
        } else {
            Colour::CLEAR
        },
        border: Border {
            width: if recording { 1.0 } else { 0.0 },
            colour: if recording {
                HANKO_VERMILION
            } else {
                Colour::CLEAR
            },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        align_self: SelfAlign::Own(Alignment::Center),
        justify_self: SelfAlign::Own(Alignment::Center),
        shrink: 0.0,
    }

    /// Monospace status text inside `titlebar_status_pill`.
    pub titlebar_status_text(theme: WorkbenchTheme, recording: bool, focused: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if recording {
            HANKO_VERMILION
        } else if focused {
            chrome(theme).ink_secondary
        } else {
            chrome(theme).ink_muted
        },
        text_flow: Flow::Unbroken,
    }

    /// Subtle 1px vertical hairline separating Studio tools from OS window buttons in the titlebar.
    pub titlebar_sep(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Pixels(16.0),
        margin: Edges { left: Length::Pixels(3.0), right: Length::Pixels(3.0), top: Length::Pixels(0.0), bottom: Length::Pixels(0.0) },
        background: chrome(theme).sidebar_rim,
        shrink: 0.0,
    }

    /// Window controls cluster (`Minimize`, `Maximize/Restore`, `Close`) at the far right of the Studio Titlebar.
    pub titlebar_win_cluster {
        gap: gap(2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Clean borderless window control glyph (`—`, `□`, `×`) with zero resting box outline.
    pub win_ctrl_btn(_close: bool) {
        width: Length::Pixels(28.0),
        height: Length::Pixels(24.0),
        radius: 6.0,
        background: Colour::CLEAR,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Horizontal top/bottom borderless resize strip row (`6px` tall across full window width).
    pub win_perimeter_cap_row {
        width: Length::Share(1.0),
        height: Length::Pixels(WINDOW_RESIZE_EDGE_PIXELS),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Middle flexible borderless resize row hosting West/East strips with a pointer-transparent interior spacer.
    pub win_perimeter_mid_row {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }

    /// Corner hit strip inside `win_perimeter_cap_row` (`14×6px`).
    pub win_corner_cap {
        width: Length::Pixels(WINDOW_RESIZE_CORNER_PIXELS),
        height: Length::Share(1.0),
        shrink: 0.0,
    }

    /// Horizontal North/South resize strip filling between corners.
    pub win_edge_horiz {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Share(1.0),
    }

    /// Vertical West/East resize strip (`6px` wide across middle row height).
    pub win_edge_vert {
        width: Length::Pixels(WINDOW_RESIZE_EDGE_PIXELS),
        height: Length::Share(1.0),
        shrink: 0.0,
    }

    /// Crisp 1px vertical separator rim along the edge of the Studio Dock or Queue Pane.
    pub vertical_rim(colour: Colour) {
        width: Length::Pixels(1.0),
        height: Length::Share(1.0),
        background: colour,
        shrink: 0.0,
    }

    /// Crisp 1px horizontal divider between functional zones.
    pub horizontal_rim(colour: Colour) {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
        background: colour,
        shrink: 0.0,
    }

    /// Interactive 6px edge resize strip along the stage-facing rim of the docked Studio Rail.
    pub rail_resize_handle {
        width: Length::Pixels(6.0),
        height: Length::Share(1.0),
        shrink: 0.0,
    }

    /// Primary shell: full-height resizable docked Studio Rail on project stages, or full-viewport floating Void canvas
    /// supporting centered opening and 6-anchor drag snapping via [`GripHandle`](super::canvas::GripHandle).
    pub rail_or_void_shell(
        theme: WorkbenchTheme,
        left_pixels: f32,
        width_pixels: f32,
        is_void: bool,
        placement: Placement,
        anchor: DockAnchor,
        void_has_chat: bool,
    ) {
        width: if is_void { Length::Share(1.0) } else { Length::Pixels(width_pixels) },
        height: Length::Share(1.0),
        margin: Edges {
            left: if is_void { Length::Pixels(0.0) } else { Length::Pixels(left_pixels) },
            right: Length::Pixels(0.0),
            top: Length::Pixels(0.0),
            bottom: Length::Pixels(0.0),
        },
        background: if is_void { Colour::CLEAR } else { chrome(theme).sidebar_bg },
        justify_content: if is_void {
            void_row_alignment(placement, anchor, void_has_chat).0
        } else {
            Distribute::Start
        },
        align_items: if is_void {
            void_row_alignment(placement, anchor, void_has_chat).1
        } else {
            Alignment::Stretch
        },
        padding: if !is_void {
            pad(0.0, 0.0, 0.0, 0.0)
        } else if void_has_chat || matches!(placement, Placement::Docked) {
            pad(24.0, 24.0, 56.0, 18.0)
        } else {
            pad(24.0, 24.0, 24.0, 84.0)
        },
    }

    /// Inner body of the Chat Rail (fills 100% on docked stages, or centered 580px column on Void).
    pub rail_or_void_body(is_void: bool) {
        width: if is_void { Length::Pixels(VOID_CARD_WIDTH_PIXELS) } else { Length::Share(1.0) },
        max_width: Length::Share(1.0),
        height: if is_void { Length::Auto } else { Length::Share(1.0) },
        grow: if is_void { 0.0_f32 } else { 1.0_f32 },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        gap: if is_void { gap(0.0, 10.0) } else { gap(0.0, 0.0) },
        align_items: if is_void { Alignment::Center } else { Alignment::Stretch },
    }



    /// Horizontally expandable 320px Worker & Patch Queue Pane expanding outward beside the Chat Rail.
    pub queue_pane_shell(
        theme: WorkbenchTheme,
        left_pixels: f32,
        top_pixels: f32,
        width_pixels: f32,
        void_height_pixels: f32,
        is_void: bool,
    ) {
        width: Length::Pixels(width_pixels),
        height: if is_void { Length::Pixels(void_height_pixels) } else { Length::Share(1.0) },
        max_height: if is_void { Length::Pixels(640.0) } else { Length::Share(1.0) },
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: if is_void { Length::Pixels(top_pixels) } else { Length::Pixels(0.0) },
            bottom: if is_void { Length::Pixels(16.0) } else { Length::Pixels(0.0) },
        },
        align_self: if is_void { SelfAlign::Own(Alignment::Start) } else { SelfAlign::Auto },
        justify_self: SelfAlign::Own(Alignment::Start),
        radius: if is_void { 12.0_f32 } else { 0.0_f32 },
        background: chrome(theme).drawer_bg,
        border: if is_void {
            Border { width: 1.0, colour: chrome(theme).sidebar_rim }
        } else {
            Border { width: 0.0, colour: Colour::CLEAR }
        },
        align_items: Alignment::Stretch,
    }

    /// Inner column inside the expanded Queue Pane.
    pub queue_pane_body {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }



    pub stage_deck_summary_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Iconic centered Void Hanko blossom floating above the composer card when idle on Void.
    pub void_hero_blossom {
        width: Length::Pixels(VOID_HERO_STAMP),
        height: Length::Pixels(VOID_HERO_STAMP),
        margin: Edges {
            left: Length::Pixels(0.0),
            right: Length::Pixels(0.0),
            top: Length::Pixels(0.0),
            bottom: Length::Pixels(6.0),
        },
        shrink: 0.0,
    }

    /// Compact swirling Hanko blossom inside the docked rail header.
    pub hero_blossom {
        width: Length::Pixels(HERO_STAMP),
        height: Length::Pixels(HERO_STAMP),
        shrink: 0.0,
    }

    /// Stage Selector dropdown trigger button (`Pong [ChevronDown]`).
    pub stage_picker_btn(theme: WorkbenchTheme, open: bool) {
        height: Length::Pixels(26.0),
        radius: 7.0,
        padding: pad(8.0, 7.0, 0.0, 0.0),
        background: if open { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if open { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Row inside `stage_picker_btn`: title + `ChevronDown` SVG + optional 6px cross-stage activity dot.
    pub stage_picker_row {
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Active stage title inside `stage_picker_btn`.
    pub stage_picker_text(theme: WorkbenchTheme, open: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if open { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Subtle 6px circular semantic status dot.
    pub status_dot(colour: Colour) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: colour,
        shrink: 0.0,
    }

    /// Subtle 5px circular indicator dot inside the slim 20px edge pull-tab.
    pub edge_dot(colour: Colour) {
        width: Length::Pixels(5.0),
        height: Length::Pixels(5.0),
        radius: 2.5,
        background: colour,
        shrink: 0.0,
    }

    /// Right-aligned compact rail chrome controls (`Prefs`, `Collapse`, `[Q]` on far right).
    pub rail_chrome_cluster {
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Compact header pill button (`Q` / `Q · N`).
    pub header_chip_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Square icon-only header button for Preferences and Collapse Rail.
    pub header_icon_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(24.0),
        height: Length::Pixels(24.0),
        radius: 6.0,
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `header_chip_btn`.
    pub header_chip_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Tight auto-sized Stage Selector dropdown menu (`height: Auto`, `align_self: Start`) hugging its rows.
    pub stage_dropdown_panel(theme: WorkbenchTheme, left_pixels: f32, top_pixels: f32) {
        width: Length::Pixels(STAGE_DROPDOWN_WIDTH_PIXELS),
        height: Length::Auto,
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        padding: pad(7.0, 7.0, 7.0, 7.0),
        gap: gap(0.0, 4.0),
        radius: 10.0,
        background: chrome(theme).drawer_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Tight auto-sized Workspace Preferences popover holding Theme (`Sumi Dark`/`Washi Light`) and Dock Side.
    pub prefs_popover_panel(theme: WorkbenchTheme, left_pixels: f32, top_pixels: f32) {
        width: Length::Pixels(PREFS_POPOVER_WIDTH_PIXELS),
        height: Length::Auto,
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        padding: pad(9.0, 9.0, 9.0, 9.0),
        gap: gap(0.0, 6.0),
        radius: 10.0,
        background: chrome(theme).drawer_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Two-column segmented option row inside `prefs_popover_panel`.
    pub prefs_option_row {
        width: Length::Share(1.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Segmented choice button inside `prefs_popover_panel`.
    pub prefs_option_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(26.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        radius: 6.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).sidebar_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
    }

    /// Label inside `prefs_option_btn`.
    pub prefs_option_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Section caption inside dropdown and preferences popovers.
    pub dropdown_caption(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        padding: pad(4.0, 4.0, 0.0, 1.0),
        text_flow: Flow::Unbroken,
    }

    /// Vertical list of stages or queued rows.
    pub dropdown_list {
        width: Length::Share(1.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
    }

    /// One row in the Stage Selector dropdown.
    pub dropdown_item_row {
        width: Length::Share(1.0),
        align_items: Alignment::Center,
    }

    /// Strictly left-aligned stage row button inside the Stage Selector dropdown.
    pub dropdown_stage_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(28.0),
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(7.0, 8.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).sidebar_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }

    /// Strictly left-aligned inner row: fixed 14px leading slot + title + spacer + optional right-side meta.
    pub dropdown_stage_inner {
        width: Length::Share(1.0),
        grow: 1.0,
        gap: gap(6.0, 0.0),
        justify_content: Distribute::Start,
        align_items: Alignment::Center,
    }

    /// Fixed-width 14px leading slot ensuring every Stage Dropdown label aligns on one exact vertical X axis.
    pub dropdown_leading_slot {
        width: Length::Pixels(14.0),
        height: Length::Pixels(14.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Stage title inside the Stage Selector dropdown.
    pub dropdown_stage_title(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Subtle right-side tag (`Home`, `Blank`, or activity count) inside a dropdown stage row.
    pub dropdown_stage_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Clean action row button (`+ New Stage`, `+ Demo Lens`) aligned to the exact same vertical axis as stage names.
    pub dropdown_action_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(28.0),
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(7.0, 8.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }

    /// Subtle banner displayed at the top of the rail while a queued patch is being previewed.
    pub preview_banner(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(10.0, 8.0, 6.0, 6.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).banner_bg,
        align_items: Alignment::Center,
        justify_content: Distribute::SpaceBetween,
        shrink: 0.0,
    }

    /// Text inside `preview_banner`.
    pub preview_banner_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).banner_ink,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }

    /// Stop-preview button inside `preview_banner`.
    pub preview_stop_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(22.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).banner_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `preview_stop_btn`.
    pub preview_stop_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).banner_ink,
        text_flow: Flow::Unbroken,
    }

    /// Contextual 32px Stage Well Lens Strip shown ONLY when a project has an open Code Review or Ephemeral Demo Lens.
    pub stage_lens_strip(theme: WorkbenchTheme, left_pixels: f32, width_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(0.0),
            bottom: Length::Pixels(0.0),
        },
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        background: chrome(theme).lens_strip_bg,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Horizontal row inside `stage_lens_strip` holding flush Zed/VS Code-style tabs.
    pub stage_lens_strip_row {
        width: Length::Share(1.0),
        grow: 1.0,
        padding: pad(0.0, 8.0, 0.0, 0.0),
        gap: gap(0.0, 0.0),
        align_items: Alignment::Stretch,
    }

    /// Horizontal container for ephemeral demo lens tabs inside the Lens Strip.
    pub lens_tabs_row {
        gap: gap(0.0, 0.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Full-height flush tab cell inside `stage_lens_strip` with a 2px top accent bar on the active tab.
    pub lens_tab_shell(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        radius: 0.0,
        background: if active { chrome(theme).sidebar_bg } else { Colour::CLEAR },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Crisp 2px top accent bar across the active stage lens tab.
    pub lens_tab_top_bar(theme: WorkbenchTheme, active: bool) {
        width: Length::Share(1.0),
        height: Length::Pixels(2.0),
        background: if active { chrome(theme).accent_border } else { Colour::CLEAR },
        shrink: 0.0,
    }

    /// Inner horizontal row inside a flush lens tab cell holding its label button and optional close icon.
    pub lens_tab_body {
        grow: 1.0,
        padding: pad(10.0, 8.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Subtle 1px full-height vertical hairline divider separating flush stage lens tabs.
    pub lens_tab_divider(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Share(1.0),
        background: chrome(theme).header_rim,
        shrink: 0.0,
    }

    /// Flat borderless `+` icon button beside flush tabs to open or create an ephemeral stage lens.
    pub lens_add_btn {
        width: Length::Pixels(26.0),
        height: Length::Pixels(26.0),
        margin: Edges { left: Length::Pixels(4.0), right: Length::Pixels(0.0), top: Length::Pixels(2.0), bottom: Length::Pixels(2.0) },
        radius: 5.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Clickable tab label button inside `lens_tab_body`.
    pub lens_tab_btn {
        height: Length::Pixels(26.0),
        padding: pad(2.0, 2.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Tab label inside `stage_lens_strip`.
    pub lens_tab_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
    }

    /// Flat subtle close (`×`) button on Review or Ephemeral Demo Lens tabs.
    pub lens_tab_close_btn {
        width: Length::Pixels(18.0),
        height: Length::Pixels(18.0),
        radius: 4.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Segmented `Diff | Live Preview` toggle container inside the Lens Strip and Review header.
    pub lens_mode_cluster(theme: WorkbenchTheme) {
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(2.0, 2.0, 0.0, 0.0),
        gap: gap(2.0, 0.0),
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// One segment (`Diff` or `Live Preview`) inside `lens_mode_cluster`.
    pub lens_mode_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(20.0),
        radius: 4.5,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { Colour::CLEAR },
        border: Border {
            width: if active { 1.0 } else { 0.0 },
            colour: if active { chrome(theme).accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `lens_mode_btn`.
    pub lens_mode_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Full-width Stage Well surface hosting either the Code Review Diff Viewer or an Ephemeral Project Demo Lens.
    pub stage_well_overlay(theme: WorkbenchTheme, left_pixels: f32, width_pixels: f32, height_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(height_pixels),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS),
            bottom: Length::Pixels(0.0),
        },
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Header bar inside the Full-Width Stage Well Code Review surface.
    pub review_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 11.0, 11.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Patch title inside `review_header`.
    pub review_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Restrained graphite Sabi Cost & Sabi Attention summary strip inside the Code Review surface.
    pub review_sabi_banner(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 9.0, 9.0),
        gap: gap(20.0, 0.0),
        background: chrome(theme).sabi_banner_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// One metric column (`SABI COST` or `SABI ATTENTION`) inside `review_sabi_banner`.
    pub review_sabi_col {
        gap: gap(0.0, 2.0),
        align_items: Alignment::Start,
        shrink: 1.0,
    }

    /// Micro-caption inside `review_sabi_banner`.
    pub review_sabi_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Metric value inside `review_sabi_banner`.
    pub review_sabi_value(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }

    /// Body wrapper holding the unified Rust Diff card inside the Stage Well Code Review surface.
    pub review_body_wrap {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 12.0, 12.0),
        align_items: Alignment::Stretch,
    }

    /// Framed diff panel containing file metadata header and scrollable unified Rust diff lines.
    pub review_diff_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        radius: 9.0,
        background: chrome(theme).code_bg,
        border: Border { width: 1.0, colour: chrome(theme).code_border },
        align_items: Alignment::Stretch,
    }

    /// File path and branch header bar atop `review_diff_card`.
    pub review_diff_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 7.0, 7.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).drawer_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Scrollable vertical list of monospace unified diff lines.
    pub review_diff_scroll(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels((width_pixels - 34.0).max(200.0)),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(0.0, 0.0, 6.0, 8.0),
        gap: gap(0.0, 1.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }

    /// One unified diff line row with restrained muted semantic tinting.
    pub review_diff_line(theme: WorkbenchTheme, kind: DiffLineKind) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 2.0, 2.0),
        gap: gap(10.0, 0.0),
        background: match kind {
            DiffLineKind::Added => chrome(theme).diff_add_bg,
            DiffLineKind::Removed => chrome(theme).diff_del_bg,
            DiffLineKind::Hunk => chrome(theme).diff_hunk_bg,
            DiffLineKind::Context => Colour::CLEAR,
        },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Line number gutter inside `review_diff_line`.
    pub review_diff_gutter(theme: WorkbenchTheme) {
        width: Length::Pixels(28.0),
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Monospace diff line source text.
    pub review_diff_text(theme: WorkbenchTheme, kind: DiffLineKind) {
        font: Font::Mono,
        font_size: 11.5,
        colour: match kind {
            DiffLineKind::Added => chrome(theme).diff_add_ink,
            DiffLineKind::Removed => chrome(theme).diff_del_ink,
            DiffLineKind::Hunk => chrome(theme).diff_hunk_ink,
            DiffLineKind::Context => chrome(theme).ink_primary,
        },
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }

    /// Footer action bar inside the Code Review surface (`Ask Main to Merge` / `Discard`).
    pub review_footer(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 10.0, 10.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Centered interactive Ephemeral Project Demo Lens card inside the Stage Well.
    pub demo_lens_wrap {
        width: Length::Share(1.0),
        grow: 1.0,
        padding: pad(24.0, 24.0, 24.0, 24.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
    }

    /// Interactive Ephemeral Project Demo Lens panel (attached to the active stage without creating a separate project).
    pub demo_lens_card(theme: WorkbenchTheme) {
        width: Length::Pixels(500.0),
        max_width: Length::Share(1.0),
        radius: 12.0,
        padding: pad(18.0, 18.0, 16.0, 16.0),
        gap: gap(0.0, 12.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        align_items: Alignment::Stretch,
    }

    /// Interactive parameter row inside an Ephemeral Demo Lens.
    pub demo_param_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 8.0,
        padding: pad(12.0, 10.0, 9.0, 9.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).xray_bg,
        border: Border { width: 1.0, colour: chrome(theme).xray_border },
        align_items: Alignment::Center,
    }

    /// Live visual meter track inside an Ephemeral Demo Lens.
    pub demo_meter_track(theme: WorkbenchTheme) {
        width: Length::Pixels(120.0),
        height: Length::Pixels(7.0),
        radius: 3.5,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Start,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Filled progress bar inside `demo_meter_track`.
    pub demo_meter_fill(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(5.0),
        radius: 2.5,
        background: chrome(theme).accent_border,
        shrink: 0.0,
    }

    /// Header row at the top of the expanded 320px Worker & Patch Queue side pane.
    pub queue_pane_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(TITLEBAR_HEIGHT_PIXELS),
        padding: pad(12.0, 10.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Title inside the Queue Pane header.
    pub queue_pane_title(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Virtualized full-height vertical scroll container inside the 320px Queue Pane.
    pub queue_pane_scroll(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels((width_pixels - 2.0).max(120.0)),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 10.0, 12.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }

    /// Section heading row (`WORKING · N`, `PATCH QUEUE · N`) inside the Queue Pane.
    pub queue_section_row {
        width: Length::Share(1.0),
        padding: pad(2.0, 2.0, 2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Section heading text inside the Queue Pane.
    pub queue_section_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Stack of worker or patch cards inside a Queue Pane section.
    pub queue_list {
        width: Length::Share(1.0),
        gap: gap(0.0, 8.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Empty-state hint text inside a Queue Pane section.
    pub queue_empty_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        padding: pad(4.0, 4.0, 2.0, 4.0),
        text_flow: Flow::Wraps,
    }

    /// Elevated card representing one worker job or queued patch inside the Queue Pane.
    pub queue_card(theme: WorkbenchTheme, highlighted: bool) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(9.0, 9.0, 8.0, 8.0),
        gap: gap(0.0, 6.0),
        background: chrome(theme).drawer_card_bg,
        border: Border {
            width: 1.0,
            colour: if highlighted { chrome(theme).accent_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Non-interactive header row of a queue card.
    pub queue_card_top_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Quiet chevron toggle button on the right of a patch card header.
    pub queue_expand_btn(theme: WorkbenchTheme, expanded: bool) {
        width: Length::Pixels(20.0),
        height: Length::Pixels(20.0),
        radius: 5.0,
        background: if expanded { chrome(theme).accent_bg } else { chrome(theme).sidebar_bg },
        border: Border {
            width: 1.0,
            colour: if expanded { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Action buttons row inside a worker or patch card.
    pub queue_card_actions_row {
        width: Length::Share(1.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Compact `[stage]` tag inside a queue card.
    pub stage_tag(theme: WorkbenchTheme) {
        height: Length::Pixels(18.0),
        radius: 4.0,
        padding: pad(5.0, 5.0, 0.0, 0.0),
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `stage_tag`.
    pub stage_tag_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Worker intent or patch title inside a queue card.
    pub queue_card_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }

    /// Monospace status label (`Clean`, `Overlaps`) beside its 6px dot inside a patch card.
    pub queue_status_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Compact 6px worker phase dot.
    pub worker_phase_dot(phase: WorkerPhase, theme: WorkbenchTheme) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: worker_phase_dot_colour(phase, theme),
        shrink: 0.0,
    }

    /// Compact 6px merge compatibility dot (`Clean` vs `Overlaps`).
    pub merge_status_dot(clean: bool, theme: WorkbenchTheme) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: if clean { chrome(theme).dot_ready } else { chrome(theme).dot_working },
        shrink: 0.0,
    }

    /// Elapsed runtime label inside a worker card.
    pub worker_elapsed_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Live stream preview tail line inside a worker card.
    pub worker_stream_box(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(7.0, 7.0, 4.0, 4.0),
        background: chrome(theme).xray_bg,
        border: Border { width: 1.0, colour: chrome(theme).xray_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Live agent/compiler output preview line inside `worker_stream_box`.
    pub worker_stream_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Expandable diff summary box inside a patch card.
    pub xray_box(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 6.0, 6.0),
        gap: gap(0.0, 4.0),
        background: chrome(theme).xray_bg,
        border: Border { width: 1.0, colour: chrome(theme).xray_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Read-only headline inside an expanded patch diff card.
    pub xray_headline(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Summary body text inside an expanded patch diff card.
    pub xray_body(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }

    /// Monospace branch/file metadata inside an expanded patch diff card.
    pub xray_mono(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Wraps,
    }

    /// Primary or neutral action button inside the Queue Pane and Review/Demo surfaces.
    pub queue_action_btn(theme: WorkbenchTheme, primary: bool) {
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if primary { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if primary { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `queue_action_btn`.
    pub queue_action_text(theme: WorkbenchTheme, primary: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if primary { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Restrained destructive button inside the Queue Pane and Review surface (`Cancel`, `Discard`).
    pub queue_danger_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `queue_danger_btn`.
    pub queue_danger_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).dot_danger,
        text_flow: Flow::Unbroken,
    }

    /// Zone 3 flexible middle container holding virtualized scroll thread, thinking row, and queued items,
    /// bottom-anchored so bubbles start at the bottom and fill upward.
    pub chat_zone(is_void: bool) {
        width: Length::Share(1.0),
        grow: if is_void { 0.0_f32 } else { 1.0_f32 },
        shrink: 1.0,
        basis: if is_void { Length::Auto } else { Length::Pixels(0.0) },
        min_height: Length::Pixels(0.0),
        justify_content: Distribute::End,
        align_items: Alignment::Stretch,
    }

    /// Bottom-anchored wrapper for the concise empty-state onboarding card inside the docked rail.
    pub empty_state_wrap {
        width: Length::Share(1.0),
        grow: 1.0,
        padding: pad(14.0, 14.0, 18.0, 18.0),
        justify_content: Distribute::End,
        align_items: Alignment::Stretch,
    }

    /// Concise onboarding card displayed in the docked rail before the first turn.
    pub empty_state_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 10.0,
        padding: pad(12.0, 12.0, 11.0, 11.0),
        gap: gap(0.0, 5.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
    }

    /// Title inside the empty-state onboarding card.
    pub empty_state_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }

    /// Body copy inside the empty-state onboarding card.
    pub empty_state_body(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Monospace shortcut footer inside the empty-state onboarding card.
    pub empty_state_hint(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_muted,
        padding: pad(0.0, 0.0, 3.0, 0.0),
        text_flow: Flow::Wraps,
    }

    /// Virtualized vertical scroll column sized to its bubbles (anchored at the bottom of `chat_zone`
    /// so messages fill upward from the composer) and bounded by `chat_zone` on docked stages or
    /// `void_max_height_pixels` above the floating card on Void.
    pub chat_scroll(theme: WorkbenchTheme, is_void: bool, sidebar_width_pixels: f32, void_max_height_pixels: f32) {
        width: if is_void {
            Length::Pixels(VOID_CARD_WIDTH_PIXELS)
        } else {
            Length::Pixels((sidebar_width_pixels - 2.0).max(240.0))
        },
        grow: 0.0,
        shrink: 1.0,
        basis: Length::Auto,
        min_height: Length::Pixels(0.0),
        max_height: if is_void { Length::Pixels(void_max_height_pixels) } else { Length::Share(1.0) },
        gap: gap(0.0, 8.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }

    /// One turn row: right-aligned for User, left-aligned with top-anchored partner emblem for Partner.
    pub chat_row(is_user: bool) {
        width: Length::Share(1.0),
        gap: gap(8.0, 0.0),
        justify_content: if is_user { Distribute::End } else { Distribute::Start },
        align_items: Alignment::Start,
    }

    /// Top-aligned Hanko stamp slot beside a Partner reply bubble.
    pub stamp_slot {
        width: Length::Pixels(MINI_STAMP),
        padding: pad(0.0, 0.0, 2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Partner reply swirling mini Hanko stamp stack.
    pub mini_blossom {
        width: Length::Pixels(MINI_STAMP),
        height: Length::Pixels(MINI_STAMP),
    }

    /// One prose bubble inside the chat scroll column.
    pub msg_bubble(theme: WorkbenchTheme, is_user: bool, card_width_pixels: f32) {
        radius: 11.0,
        padding: pad(10.0, 10.0, 8.0, 6.0),
        gap: gap(0.0, 4.0),
        max_width: Length::Pixels(if is_user {
            (card_width_pixels - 44.0).max(200.0)
        } else {
            (card_width_pixels - 54.0).max(200.0)
        }),
        background: if is_user { chrome(theme).user_bubble_bg } else { chrome(theme).partner_bubble_bg },
        border: Border {
            width: 1.0,
            colour: if is_user { chrome(theme).user_bubble_border } else { chrome(theme).partner_bubble_border },
        },
        align_items: Alignment::Stretch,
    }

    /// Wrapper around rendered Markdown blocks inside a chat bubble.
    pub md_bubble_body {
        align_items: Alignment::Stretch,
    }

    /// Indented slot for collapsible tool groups and muted notes so they align beneath Partner bubbles.
    pub aside_slot(card_width_pixels: f32) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(ASIDE_INDENT_PIXELS, 0.0, 0.0, 0.0),
        max_width: Length::Pixels((card_width_pixels - 18.0).max(220.0)),
        align_items: Alignment::Stretch,
    }

    /// Collapsible card holding one group of agent tool calls.
    pub tool_group(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: 8.0,
        background: chrome(theme).tool_group_bg,
        border: Border { width: 1.0, colour: chrome(theme).tool_group_border },
        align_items: Alignment::Stretch,
    }

    /// Clickable header button folding or unfolding a tool call group.
    pub tool_header {
        width: Length::Share(1.0),
        radius: 8.0,
        padding: pad(8.0, 10.0, 5.0, 5.0),
    }

    /// Inner row of a tool group header (chevron + summary title).
    pub tool_header_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Chevron icon leading a tool group header or dropdown trigger.
    pub tool_chevron(colour: Colour) {
        width: Length::Pixels(CHEVRON_SIDE),
        height: Length::Pixels(CHEVRON_SIDE),
        colour: colour,
        shrink: 0.0,
    }

    /// Title text of a collapsible tool group.
    pub tool_header_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Expanded list of tool calls inside a tool group.
    pub tool_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 1.0, 6.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
    }

    /// Full-width tooltip slot wrapping a tool call row so its 3 columns span the card.
    pub tool_row_slot {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        justify_items: Alignment::Stretch,
    }

    /// Single-line 3-column tool call row (`[dot] [label] [status]`) inside an expanded tool group.
    pub tool_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(7.0, 0.0),
        align_items: Alignment::Center,
    }

    /// 6px status indicator dot for a tool call.
    pub tool_dot(status: ToolStatus, theme: WorkbenchTheme) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: tool_status_colour(status, theme),
        shrink: 0.0,
    }

    /// Single-line human-readable label of a tool call (middle column of `tool_row`).
    pub tool_name(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        text_flow: Flow::MiddleEllipsis,
    }

    /// Fixed right-aligned status word at the end of a tool call row (trailing column of `tool_row`).
    pub tool_word(status: ToolStatus, theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: tool_status_colour(status, theme),
        min_width: Length::Pixels(48.0),
        text_align: Align::Right,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Muted note text appended by the desk itself.
    pub note_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        padding: pad(2.0, 4.0, 1.0, 1.0),
        text_flow: Flow::Wraps,
    }

    /// Footer row beneath bubble prose holding attachment summary and relative timestamp.
    pub bubble_meta {
        gap: gap(6.0, 0.0),
        justify_content: Distribute::End,
        align_items: Alignment::Center,
    }

    /// Compact attachment badge inside a sent user message bubble.
    pub attach_badge(theme: WorkbenchTheme) {
        radius: 5.0,
        padding: pad(5.0, 5.0, 1.0, 1.0),
        background: chrome(theme).chip_bg,
        border: Border { width: 1.0, colour: chrome(theme).chip_border },
    }

    /// Label inside `attach_badge`.
    pub attach_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Relative timestamp label inside a chat bubble.
    pub time_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Compact thinking row displayed while waiting for the first reply token.
    pub thinking_row {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 4.0, 6.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Mini swirling blossom beside the thinking indicator.
    pub thinking_blossom {
        width: Length::Pixels(THINKING_STAMP),
        height: Length::Pixels(THINKING_STAMP),
        shrink: 0.0,
    }

    /// Compact thinking pill containing pulsing dots and "Thinking…".
    pub thinking_bubble(theme: WorkbenchTheme) {
        min_width: Length::Pixels(THINKING_BUBBLE.x),
        min_height: Length::Pixels(THINKING_BUBBLE.y),
        radius: 10.0,
        padding: pad(10.0, 12.0, 5.0, 5.0),
        gap: gap(7.0, 0.0),
        background: chrome(theme).thinking_bg,
        border: Border { width: 1.0, colour: chrome(theme).thinking_border },
        align_items: Alignment::Center,
    }

    /// Horizontal row of three pulsing dots inside `thinking_bubble`.
    pub thinking_dots {
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
    }

    /// One pulsing dot inside `thinking_dots`.
    pub thinking_dot(colour: Colour) {
        width: Length::Pixels(5.0),
        height: Length::Pixels(5.0),
        radius: 2.5,
        background: colour,
    }

    /// "Thinking…" label inside `thinking_bubble`.
    pub thinking_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).thinking_ink,
        text_flow: Flow::Unbroken,
    }

    /// Numbered outbound queued messages list anchored at the foot of the chat thread directly below chat bubbles.
    pub queued_messages_thread(theme: WorkbenchTheme, is_void: bool) {
        width: Length::Share(1.0),
        padding: if is_void { pad(4.0, 4.0, 2.0, 4.0) } else { pad(10.0, 10.0, 6.0, 6.0) },
        gap: gap(0.0, 4.0),
        background: if is_void { Colour::CLEAR } else { chrome(theme).sidebar_bg },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Subtle header caption above numbered queued outbound messages.
    pub queued_messages_caption(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// One numbered outbound queued message row (`1. <text>  [->] [x]`).
    pub queued_message_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 7.0,
        padding: pad(8.0, 5.0, 4.0, 4.0),
        gap: gap(5.0, 0.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
    }

    /// Ordinal index label (`1.`, `2.`) inside `queued_message_row`.
    pub queued_message_index(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Wrapped message body inside `queued_message_row`.
    pub queued_message_body(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }

    /// Interrupt/Send (`->`) button on a queued outbound message row.
    pub queued_send_btn(theme: WorkbenchTheme) {
        width: Length::Pixels(21.0),
        height: Length::Pixels(20.0),
        radius: 5.0,
        background: chrome(theme).accent_bg,
        border: Border { width: 1.0, colour: chrome(theme).accent_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Dismiss (`x`) button removing one queued outbound message.
    pub queued_message_remove_btn(theme: WorkbenchTheme) {
        width: Length::Pixels(20.0),
        height: Length::Pixels(20.0),
        radius: 5.0,
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Dismiss glyph inside remove buttons and lens close tabs.
    pub remove_x_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Flush bottom composer dock on Project Stages (single 1px top hairline, zero outer double-box)
    /// and transparent wrapper on Void around the concentric floating card.
    pub composer_dock(theme: WorkbenchTheme, is_void: bool) {
        width: Length::Share(1.0),
        background: if is_void { Colour::CLEAR } else { chrome(theme).composer_bg },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Inner padded wrapper inside `composer_dock`.
    pub composer_dock_inner(is_void: bool) {
        width: Length::Share(1.0),
        padding: if is_void { pad(0.0, 0.0, 0.0, 0.0) } else { pad(10.0, 10.0, 9.0, 10.0) },
        gap: gap(0.0, 7.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Concentric rim/halo around the floating Bloomery composer card on Void; completely flush (zero box) in Sidebar.
    pub card_halo(theme: WorkbenchTheme, is_void: bool) {
        width: Length::Share(1.0),
        radius: if is_void { 20.0_f32 } else { 0.0_f32 },
        padding: if is_void { pad(3.0, 3.0, 3.0, 3.0) } else { pad(0.0, 0.0, 0.0, 0.0) },
        background: if is_void { chrome(theme).card_halo } else { Colour::CLEAR },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Floating 2-tier Bloomery card on Void (with drag rim) vs flush embedded composer column inside Sidebar.
    pub composer_card(theme: WorkbenchTheme, is_void: bool) {
        width: Length::Share(1.0),
        radius: if is_void { 17.0_f32 } else { 0.0_f32 },
        padding: if is_void { pad(12.0, 12.0, 4.0, 9.0) } else { pad(0.0, 0.0, 0.0, 0.0) },
        gap: gap(0.0, 7.0),
        background: if is_void { chrome(theme).card_bg } else { Colour::CLEAR },
        border: if is_void {
            Border { width: 1.0, colour: chrome(theme).card_border }
        } else {
            Border { width: 0.0, colour: Colour::CLEAR }
        },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Top rim row inside the floating Void card holding the restored 3-dot [`GripHandle`](super::canvas::GripHandle).
    pub card_rim {
        width: Length::Share(1.0),
        height: Length::Pixels(14.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Tactile 3-dot drag handle filling `card_rim` on Void.
    pub grip_slot {
        grow: 1.0,
        height: Length::Pixels(14.0),
    }

    /// Icon-only Play / Pause transport button inside Stage Deck.
    pub transport_icon_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(25.0),
        height: Length::Pixels(23.0),
        radius: 5.0,
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Compact mono stepper button (`+1`, `+5`, `+30`) inside Stage Deck.
    pub transport_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `transport_btn`.
    pub transport_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Compact live tick readout (`T:42`) inside the single-row Stage Deck.
    pub tick_readout_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        padding: pad(3.0, 2.0, 0.0, 0.0),
        text_flow: Flow::Unbroken,
    }

    /// Interactive Start / Stop `Rec` button inside Stage Deck.
    pub rec_btn(theme: WorkbenchTheme, recording: bool) {
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if recording { chrome(theme).stop_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if recording { chrome(theme).stop_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Inner row of `rec_btn`: 6px crimson dot + `Rec` / `Stop Rec (Nf)` label.
    pub rec_btn_row {
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Label inside `rec_btn`.
    pub rec_btn_text(theme: WorkbenchTheme, recording: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if recording { chrome(theme).stop_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Wrapped row of per-item dismissible markup & recording chips (`:pin_7: [x]`, `Pen 1 [x]`, `Rec 4f [x]`).
    pub markup_chips_row {
        width: Length::Share(1.0),
        gap: gap(5.0, 5.0),
        wrap: true,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Individual dismissible markup/pin/recording chip bounded cleanly inside the rail width.
    pub markup_chip(theme: WorkbenchTheme) {
        height: Length::Pixels(22.0),
        max_width: Length::Pixels(168.0),
        radius: 6.0,
        padding: pad(6.0, 4.0, 0.0, 0.0),
        gap: gap(4.0, 0.0),
        background: chrome(theme).chip_bg,
        border: Border { width: 1.0, colour: chrome(theme).chip_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Compact monospace label inside a dismissible markup chip.
    /// Compact 11x11 glyph inside a composer attachment/X-ray chip.
    pub chip_glyph_slot(theme: WorkbenchTheme) {
        width: Length::Pixels(11.0),
        height: Length::Pixels(11.0),
        colour: chrome(theme).ink_muted,
    }

    pub markup_chip_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Inline remove (`x`) button inside one dismissible markup chip.
    pub markup_chip_remove_btn(theme: WorkbenchTheme) {
        width: Length::Pixels(15.0),
        height: Length::Pixels(15.0),
        radius: 3.0,
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Composer action row: icon-only Paint (+ inline drawer), Pin, X-Ray, Undo, Clear, Model/Effort chip, and Send/Stop.
    pub composer_bar {
        width: Length::Share(1.0),
        padding: pad(0.0, 2.0, 0.0, 0.0),
        align_items: Alignment::Center,
        gap: gap(4.0, 0.0),
        shrink: 0.0,
    }

    /// Subtle inline Model / Effort chip (`Gemini · Med`) cycling Low / Med / High reasoning effort.
    pub effort_chip_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(5.0, 5.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `effort_chip_btn`.
    pub effort_chip_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Inline pop-out paint drawer holding Pen/Arrow/Box icon buttons, separator, and 4 circular ink swatches.
    pub paint_drawer(theme: WorkbenchTheme) {
        radius: 9.0,
        padding: pad(3.0, 5.0, 3.0, 3.0),
        gap: gap(3.0, 0.0),
        background: chrome(theme).paint_drawer_bg,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Square icon-only toolbar button (`Pen`, `Arrow`, `Box`, `Pin`, `X-Ray`, `Undo`, `Clear`).
    pub tool_style(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(25.0),
        height: Length::Pixels(25.0),
        radius: 7.0,
        background: if active { chrome(theme).tool_active_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).tool_active_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Compact square icon button inside the inline `paint_drawer` so the full drawer fits cleanly inside 368px.
    pub drawer_tool_style(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(23.0),
        height: Length::Pixels(23.0),
        radius: 6.0,
        background: if active { chrome(theme).tool_active_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).tool_active_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Slim 1px vertical separator inside the inline paint drawer.
    pub drawer_sep(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Pixels(13.0),
        background: chrome(theme).sidebar_rim,
        shrink: 0.0,
    }

    /// Circular ink colour swatch button inside the inline paint drawer.
    pub swatch_btn(theme: WorkbenchTheme, ink: u8, active: bool) {
        width: Length::Pixels(14.0),
        height: Length::Pixels(14.0),
        radius: 7.0,
        background: INKS[usize::from(ink).min(INKS.len() - 1)],
        border: Border {
            width: if active { 2.0 } else { 1.0 },
            colour: if active { chrome(theme).swatch_ring } else { chrome(theme).btn_border },
        },
        shrink: 0.0,
    }

    /// Sleek embedded `MD` edit/render pill cleanly vertically aligned inside `input_well`.
    pub md_style(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(28.0),
        height: Length::Pixels(22.0),
        radius: 5.5,
        align_self: SelfAlign::Own(Alignment::Center),
        background: if active { chrome(theme).md_active_bg } else { chrome(theme).card_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).md_active_border } else { chrome(theme).input_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside the embedded `MD` pill.
    pub md_label(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).md_active_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Flexible spacer pushing trailing controls to the opposite edge.
    pub spacer {
        grow: 1.0,
    }

    /// Unified high-contrast input well: typed input text is left/top aligned and inline `MD` sits vertically aligned.
    pub input_well(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(36.0),
        radius: 10.0,
        padding: pad(10.0, 7.0, 6.0, 6.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).input_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Growing column wrapping the prompt `TextInput` or rendered Markdown preview inside `input_well`.
    pub well_body {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(22.0),
        justify_content: Distribute::Start,
        align_items: Alignment::Stretch,
    }

    /// Stack holding the left/top aligned prompt `TextInput` and its placeholder text.
    pub field {
        width: Length::Share(1.0),
        align_items: Alignment::Stretch,
    }

    /// Bare borderless prompt `TextInput` sitting flush inside `well_body`.
    pub prompt_input(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(22.0),
        max_height: Length::Pixels(120.0),
        padding: pad(0.0, 0.0, 3.0, 3.0),
        align_self: SelfAlign::Own(Alignment::Start),
        font: Font::Sans,
        font_size: 13.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }

    /// Left/top aligned placeholder text matching `prompt_input`'s inner text origin.
    pub placeholder(theme: WorkbenchTheme) {
        padding: pad(0.0, 0.0, 3.0, 3.0),
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        font: Font::Sans,
        font_size: 13.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Wraps,
    }

    /// Scrollable rendered Markdown preview box bounded to match `prompt_input`'s 6-line cap.
    pub md_preview_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(22.0),
        max_height: Length::Pixels(140.0),
        colour: chrome(theme).scroll_thumb,
    }

    /// Clickable rendered Markdown preview surface inside `md_preview_scroll`.
    pub md_preview {
        width: Length::Share(1.0),
        min_height: Length::Pixels(22.0),
        align_items: Alignment::Stretch,
    }

    /// Full-width wrapper around rendered Markdown blocks inside the composer.
    pub md_body {
        width: Length::Share(1.0),
        padding: pad(0.0, 0.0, 2.0, 2.0),
        align_items: Alignment::Stretch,
    }

    /// Circular 30x30px Send / Queue / Stop button vertically centered on the trailing edge of `composer_bar`.
    pub submit_style(theme: WorkbenchTheme, ready: bool, stop_mode: bool) {
        width: Length::Pixels(30.0),
        height: Length::Pixels(30.0),
        radius: 15.0,
        align_self: SelfAlign::Own(Alignment::Center),
        background: if stop_mode {
            chrome(theme).stop_bg
        } else if ready {
            chrome(theme).send_ready_bg
        } else {
            chrome(theme).send_idle_bg
        },
        border: Border {
            width: 1.0,
            colour: if stop_mode {
                chrome(theme).stop_border
            } else if ready {
                chrome(theme).send_ready_border
            } else {
                chrome(theme).send_idle_border
            },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Crisp 10x10px rounded-2px vector stop square rendered centered inside `submit_btn` when stopping a turn.
    pub stop_square_icon(theme: WorkbenchTheme) {
        width: Length::Pixels(10.0),
        height: Length::Pixels(10.0),
        radius: 2.0,
        background: chrome(theme).stop_ink,
        shrink: 0.0,
    }

    /// Icon glyph slot inside toolbar and submit buttons.
    pub glyph_slot(colour: Colour) {
        width: Length::Pixels(14.0),
        height: Length::Pixels(14.0),
        colour: colour,
        shrink: 0.0,
    }

    /// Compact 12px icon glyph slot for transport, prefs, collapse, and queued-send buttons.
    pub compact_glyph_slot(colour: Colour) {
        width: Length::Pixels(12.0),
        height: Length::Pixels(12.0),
        colour: colour,
        shrink: 0.0,
    }

    /// One SVG silhouette layer of a Hanko blossom stamp.
    pub stamp_layer(side_pixels: f32, colour: Colour) {
        width: Length::Pixels(side_pixels),
        height: Length::Pixels(side_pixels),
        colour: colour,
    }

    /// Full-viewport edge anchor for the sleek floating 24×58px Play-mode collapse handle.
    pub edge_handle_dock(left_side: bool) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        padding: pad(6.0, 6.0, 0.0, 0.0),
        justify_content: Distribute::Center,
        align_items: if left_side { Alignment::Start } else { Alignment::End },
    }

    /// Floating 24×58px rounded vertical pill handle (uniform hover highlight, no overlapping outer cap).
    pub edge_handle_btn(theme: WorkbenchTheme) {
        width: Length::Pixels(EDGE_HANDLE_WIDTH_PIXELS),
        height: Length::Pixels(EDGE_HANDLE_HEIGHT_PIXELS),
        radius: 10.0,
        background: chrome(theme).pill_bg,
        border: Border { width: 1.0, colour: chrome(theme).pill_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Centered vertical column holding the `<` / `>` chevron SVG and optional 5px ready-patch dot.
    pub edge_handle_content {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        gap: gap(0.0, 5.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
    }

    /// Segmented tab strip (`Queue | Review | Files`) inside the generalized right-side Studio Drawer header.
    pub drawer_tab_strip(theme: WorkbenchTheme) {
        height: Length::Pixels(24.0),
        radius: 7.0,
        padding: pad(2.0, 2.0, 0.0, 0.0),
        gap: gap(2.0, 0.0),
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// One tab button inside `drawer_tab_strip`.
    pub drawer_tab_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(20.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { Colour::CLEAR },
        border: Border {
            width: if active { 1.0 } else { 0.0 },
            colour: if active { chrome(theme).accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `drawer_tab_btn`.
    pub drawer_tab_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Sabi Cost & Sabi Attention telemetry card inside the inline Drawer Patch Review view.
    pub sabi_telemetry_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(10.0, 10.0, 9.0, 9.0),
        gap: gap(0.0, 8.0),
        background: chrome(theme).sabi_banner_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Two-column row holding Sabi Cost and Sabi Attention gauge summaries side by side.
    pub sabi_telemetry_row {
        width: Length::Share(1.0),
        gap: gap(10.0, 0.0),
        align_items: Alignment::Stretch,
    }

    /// Individual metric gauge panel inside `sabi_telemetry_card`.
    pub sabi_metric_box(theme: WorkbenchTheme) {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        radius: 7.0,
        padding: pad(8.0, 8.0, 7.0, 7.0),
        gap: gap(0.0, 5.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
    }

    /// Track bar for Sabi Cost / Attention visual meters.
    pub sabi_meter_track(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Start,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Filled portion of a Sabi telemetry meter bar.
    pub sabi_meter_fill(colour: Colour, share: f32) {
        width: Length::Share(share.clamp(0.06, 1.0)),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: colour,
        shrink: 0.0,
    }

    /// Segmented attention bar row showing added / removed / context proportions at a glance.
    pub sabi_dist_row {
        width: Length::Share(1.0),
        height: Length::Pixels(6.0),
        gap: gap(2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Breadcrumb bar inside the generalized Drawer File Viewer.
    pub file_breadcrumb_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        gap: gap(10.0, 0.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Path text inside `file_breadcrumb_row`.
    pub file_breadcrumb_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }

    /// Clickable directory or file entry row inside the Drawer File Viewer.
    pub file_entry_btn(theme: WorkbenchTheme, is_dir: bool) {
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        background: if is_dir { chrome(theme).drawer_card_bg } else { chrome(theme).sidebar_bg },
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// Inner row of a File Viewer entry.
    pub file_entry_row {
        width: Length::Share(1.0),
        gap: gap(7.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Monospace kind badge (`DIR` / `RS` / `TOML`) inside a File Viewer row.
    pub file_kind_badge(theme: WorkbenchTheme, is_dir: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if is_dir { chrome(theme).accent_border } else { chrome(theme).ink_muted },
        width: Length::Pixels(28.0),
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Entry name inside a File Viewer row.
    pub file_entry_name(theme: WorkbenchTheme, is_dir: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if is_dir { chrome(theme).ink_primary } else { chrome(theme).ink_secondary },
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Unbroken,
    }

    /// Framed monospace code preview card inside the Drawer File Viewer.
    pub file_code_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 8.0,
        padding: pad(0.0, 0.0, 6.0, 8.0),
        gap: gap(0.0, 1.0),
        background: chrome(theme).code_bg,
        border: Border { width: 1.0, colour: chrome(theme).code_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// One line row inside `file_code_card`.
    pub file_code_line {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 1.0, 1.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Start,
        shrink: 0.0,
    }

    /// Monospace line-number gutter inside `file_code_line`.
    pub file_code_gutter(theme: WorkbenchTheme) {
        width: Length::Pixels(30.0),
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Monospace source line text inside `file_code_line`.
    pub file_code_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }

    /// Opaque high-contrast hover tooltip box.
    pub tip_box(theme: WorkbenchTheme) {
        radius: 6.0,
        padding: pad(8.0, 8.0, 4.0, 4.0),
        background: chrome(theme).tip_bg,
        border: Border { width: 1.0, colour: chrome(theme).tip_border },
        shrink: 0.0,
    }

    /// Hover tooltip text.
    pub tip_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Wider tooltip box for tool call and markup chip hover previews.
    pub tool_tip(theme: WorkbenchTheme) {
        radius: 6.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: gap(0.0, 3.0),
        background: chrome(theme).tip_bg,
        border: Border { width: 1.0, colour: chrome(theme).tip_border },
        max_width: Length::Pixels(340.0),
    }

    /// Secondary detail text inside a tool call or markup chip hover preview tooltip.
    pub tip_detail(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Concise single-line top review card in the PR-style Review drawer.
    pub review_top_bar(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(0.0, 7.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Markdown executive summary card in the Review drawer.
    pub review_md_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(0.0, 6.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Structured Sabi Cost / Sabi Attention section card inside Review drawer.
    pub sabi_section_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(10.0, 10.0, 9.0, 9.0),
        gap: gap(0.0, 7.0),
        background: chrome(theme).sabi_banner_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Compact per-function cost row inside the Sabi Cost card.
    pub sabi_fn_row(theme: WorkbenchTheme, regressed: bool) {
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: gap(6.0, 0.0),
        background: if regressed { chrome(theme).banner_bg } else { chrome(theme).drawer_card_bg },
        border: Border {
            width: 1.0,
            colour: if regressed { chrome(theme).banner_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Salience-ranked reviewer attention frame card inside the Sabi Attention card.
    pub sabi_frame_card(theme: WorkbenchTheme, is_defect: bool) {
        width: Length::Share(1.0),
        radius: 7.0,
        padding: pad(9.0, 9.0, 7.0, 7.0),
        gap: gap(0.0, 4.0),
        background: chrome(theme).drawer_card_bg,
        border: Border {
            width: 1.0,
            colour: if is_defect { chrome(theme).dot_danger } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Salience / role pill badge (`DEFECT 86` or `HOTSPOT 64`) on an attention frame.
    pub sabi_badge(colour: Colour) {
        height: Length::Pixels(18.0),
        radius: 5.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: Colour { alpha: 0.18, ..colour },
        border: Border { width: 1.0, colour: Colour { alpha: 0.55, ..colour } },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside a Sabi role/salience pill badge.
    pub sabi_badge_text(colour: Colour) {
        font: Font::Mono,
        font_size: 11.5,
        colour: colour,
        text_flow: Flow::Unbroken,
    }

    /// Clickable collapsible per-file header button inside the GitHub-PR diff viewer.
    pub review_file_header_btn(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 6.0, 6.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).header_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// File path heading inside a collapsible diff file header.
    pub review_file_header_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Subtle badge count text next to the Studio Drawer icon when workers/patches are active.
    pub queue_badge_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Clickable `Bloomery` brand button in the titlebar that navigates back to the Home / Void screen.
    pub titlebar_brand_btn {
        width: Length::Pixels(28.0),
        height: Length::Pixels(26.0),
        radius: 6.0,
        padding: pad(0.0, 0.0, 0.0, 0.0),
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Slim top utility strip inside the composer card holding Stage Transport on the left and Markup tools on the right.
    pub composer_utility_bar {
        width: Length::Share(1.0),
        padding: pad(0.0, 2.0, 0.0, 0.0),
        align_items: Alignment::Center,
        gap: gap(6.0, 0.0),
        shrink: 0.0,
    }

    /// Left cluster inside `composer_bar` holding the model reasoning effort toggle.
    pub composer_config_cluster {
        align_items: Alignment::Center,
        gap: gap(6.0, 0.0),
        shrink: 0.0,
    }

    /// Tight horizontal row for Play/Rec/+1/+5/+30 inside `composer_utility_bar`.
    pub composer_transport_row {
        align_items: Alignment::Center,
        gap: gap(4.0, 0.0),
        shrink: 0.0,
    }

    /// Horizontal row for Paint/Pin/X-Ray/Undo/Clear markup triggers on the left side of `composer_utility_bar`.
    pub composer_markup_row {
        align_items: Alignment::Center,
        gap: gap(4.0, 0.0),
        shrink: 0.0,
    }

    /// Compact dot-only step-recording button placed next to Play/Pause in the composer toolbar.
    pub composer_rec_dot_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(25.0),
        height: Length::Pixels(25.0),
        radius: 6.0,
        background: if active {
            Colour { alpha: 0.22, ..HANKO_VERMILION }
        } else {
            chrome(theme).btn_bg
        },
        border: Border {
            width: 1.0,
            colour: if active { HANKO_VERMILION } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Compact `+1` / `+5` / `+30` step button inside the composer toolbar.
    pub composer_step_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(25.0),
        radius: 6.0,
        padding: pad(3.0, 3.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Upward selector popover anchored above the composer Effort chip (`Low / Med / High`).
    pub effort_popover_panel(theme: WorkbenchTheme, left_pixels: f32, top_pixels: f32) {
        width: Length::Pixels(210.0),
        height: Length::Auto,
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        padding: pad(8.0, 8.0, 8.0, 8.0),
        gap: gap(0.0, 4.0),
        radius: 10.0,
        background: chrome(theme).drawer_bg,
        border: Border { width: 1.0, colour: chrome(theme).sidebar_rim },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Full-width vertical choice button inside `effort_popover_panel` (no `basis: 0` collapse in Column).
    pub effort_option_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        shrink: 0.0,
        radius: 6.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).sidebar_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }

    /// Bounded scrollable list inside `+` Project and `+` Lens dropdowns.
    pub dropdown_scroll_list {
        width: Length::Share(1.0),
        max_height: Length::Pixels(220.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
    }

    /// Fixed-width `Up` / `Back` navigation button in the Files tab so leaf and directory headers match size.
    pub file_nav_btn(theme: WorkbenchTheme) {
        min_width: Length::Pixels(48.0),
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Icon-only refresh/reload button in the Files tab header.
    pub file_reload_btn(theme: WorkbenchTheme) {
        width: Length::Pixels(24.0),
        height: Length::Pixels(24.0),
        radius: 6.0,
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Rendered Markdown container card inside the Files tab when viewing a `.md` file in Rendered mode.
    pub file_markdown_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        radius: 8.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Drag-grip handle inside the floating Void-mode Studio Drawer header.
    pub void_drawer_grip {
        width: Length::Pixels(28.0),
        height: Length::Pixels(22.0),
        shrink: 0.0,
    }

}

/// High-contrast Markdown prose styling tailored to `theme`.
#[must_use]
pub fn bloom_prose(theme: WorkbenchTheme) -> Prose {
    let palette = chrome(theme);
    let lattice_theme = if theme.is_dark() {
        Theme::Slate
    } else {
        Theme::Bloom
    };
    let base = lattice_prose(&Palette::of(lattice_theme, Opacity::Solid)).inks().clone();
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

//! Sabi Cost & Attention tones, Queue override alerts, and Workspace Preferences steering cadence styles.

use super::theme::{WorkbenchTheme, chrome};
use aethereal_lattice::styles::pad;
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

/// Visual semantic tone for Sabi Cost & Attention badges and verdict actions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SabiTone {
    #[default]
    Muted,
    Clean,
    Warn,
    Danger,
}

aethereal_ui::style! {
    /// Compact warm amber override badge surfaced directly on a Queue drawer patch card.
    pub patch_override_pill(theme: WorkbenchTheme) {
        height: Length::Pixels(18.0),
        radius: 4.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: Colour { alpha: 0.18, ..chrome(theme).dot_working },
        border: Border { width: 1.0, colour: Colour { alpha: 0.58, ..chrome(theme).dot_working } },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Text inside `patch_override_pill`.
    pub patch_override_pill_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 10.5,
        colour: chrome(theme).dot_working,
        text_flow: Flow::Unbroken,
    }
    /// Subtle monospace Sabi verification summary line on a Queue drawer patch card.
    pub patch_sabi_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Wraps,
        shrink: 1.0,
    }
}

fn tone_fill_colour(theme: WorkbenchTheme, tone: SabiTone) -> Colour {
    let palette = chrome(theme);
    match tone {
        SabiTone::Muted => palette.chip_bg,
        SabiTone::Clean => Colour { alpha: 0.14, ..palette.dot_ready },
        SabiTone::Warn => Colour { alpha: 0.14, ..palette.dot_working },
        SabiTone::Danger => Colour { alpha: 0.14, ..palette.dot_danger },
    }
}

fn tone_ink_colour(theme: WorkbenchTheme, tone: SabiTone) -> Colour {
    let palette = chrome(theme);
    if theme.is_dark() {
        match tone {
            SabiTone::Muted => palette.ink_secondary,
            SabiTone::Clean => palette.diff_add_ink,
            SabiTone::Warn => palette.banner_ink,
            SabiTone::Danger => palette.diff_del_ink,
        }
    } else {
        match tone {
            SabiTone::Muted => palette.ink_secondary,
            SabiTone::Clean => palette.dot_ready,
            SabiTone::Warn => palette.dot_working,
            SabiTone::Danger => palette.dot_danger,
        }
    }
}

aethereal_ui::style! {
    /// Inline action button with a quiet neutral hairline outline; softly recessed when disabled.
    pub outline_action_btn(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        height: px(24),
        padding: xy(8, 0),
        radius: 5.0,
        background: Colour::CLEAR,
        border: border(1, if enabled { palette.btn_border } else { palette.disabled_border }),
        hover_border: border(1, if enabled { palette.btn_hover_border } else { palette.disabled_border }),
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// Label inside [`outline_action_btn`], clearly quieter when disabled.
    pub outline_action_btn_text(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if enabled { palette.ink_primary } else { palette.disabled_ink },
        text_flow: Flow::Unbroken,
    }

    /// Compact kind or status pill calibrated for WCAG AA contrast across light and dark themes.
    pub tone_pill(theme: WorkbenchTheme, tone: SabiTone) {
        height: px(18),
        padding: xy(6, 0),
        radius: 4.0,
        background: tone_fill_colour(theme, tone),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Monospace label inside [`tone_pill`].
    pub tone_pill_text(theme: WorkbenchTheme, tone: SabiTone) {
        font: Font::Mono,
        font_size: 10.0,
        colour: tone_ink_colour(theme, tone),
        text_flow: Flow::Unbroken,
    }

    /// Quiet card container used inside right-panel panes.
    pub drawer_section_card(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(10, 8),
        gap: xy(0, 6),
        radius: 6.0,
        background: palette.drawer_card_bg,
        border: border(1, palette.drawer_card_border),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Content-sized segmented control track for inline headers (`Rendered | Plain`) so it never pushes siblings off-screen.
    pub file_stage_segment_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        padding: xy(2, 2),
        gap: xy(2, 0),
        radius: 6.0,
        background: palette.sidebar_bg,
        border: border(1, palette.deck_rim),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Compact option button inside [`segment_bar`].
    pub segment_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: px(24),
        padding: xy(7, 0),
        radius: 4.5,
        background: if active { palette.drawer_card_bg } else { Colour::CLEAR },
        border: border(1, if active { palette.card_border } else { Colour::CLEAR }),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`segment_btn`].
    pub segment_btn_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { palette.ink_primary } else { palette.ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Wrapping row for pills, actions, and metadata chips.
    pub wrap_row {
        width: fill,
        min_width: px(0),
        gap: xy(6, 4),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Wrapping body text inside drawer cards.
    pub drawer_body_text(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        font: Font::Sans,
        font_size: 12.0,
        colour: palette.ink_primary,
        text_flow: Flow::Wraps,
    }

    /// Muted wrapping secondary text inside drawer cards.
    pub drawer_muted_text(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        font: Font::Sans,
        font_size: 11.5,
        colour: palette.ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Horizontal row for one changed-file entry in `FilesPane`'s `Changed` diff list.
    pub file_diff_entry_row {
        width: fill,
        min_width: px(0),
        gap: xy(6, 0),
        align_items: Alignment::Center,
    }
}

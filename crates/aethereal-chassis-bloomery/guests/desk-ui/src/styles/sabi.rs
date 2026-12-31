//! Sabi Cost & Attention Review verification strip, expandable ledger/audit cards, Queue override alerts, and
//! Workspace Preferences steering cadence styles.

use super::theme::{WorkbenchTheme, chrome};
use aethereal_lattice::styles::{gap, pad};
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

fn sabi_tone_colour(theme: WorkbenchTheme, tone: SabiTone) -> Colour {
    let palette = chrome(theme);
    match tone {
        SabiTone::Muted => palette.ink_muted,
        SabiTone::Clean => palette.dot_ready,
        SabiTone::Warn => palette.dot_working,
        SabiTone::Danger => palette.dot_danger,
    }
}

aethereal_ui::style! {
    /// Quiet borderless toggle button (`Cost` / `Attention`) inside the Full-Stage Review Sabi bar.
    pub review_sabi_toggle_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(24.0),
        radius: 5.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: if active { chrome(theme).drawer_card_bg } else { Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Text inside `review_sabi_toggle_btn`.
    pub review_sabi_toggle_text(theme: WorkbenchTheme, active: bool, tone: SabiTone) {
        font: Font::Mono,
        font_size: 11.5,
        colour: match tone {
            SabiTone::Muted if active => chrome(theme).ink_primary,
            SabiTone::Muted => chrome(theme).ink_secondary,
            other => sabi_tone_colour(theme, other),
        },
        text_flow: Flow::Unbroken,
    }
    /// Warm amber override alert badge surfaced in Review whenever an agent discharged a Sabi Attention finding.
    pub review_sabi_override_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(22.0),
        radius: 5.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: Colour { alpha: 0.20, ..chrome(theme).dot_working },
        border: Border { width: 1.0, colour: Colour { alpha: 0.72, ..chrome(theme).dot_working } },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Text inside `review_sabi_override_btn`.
    pub review_sabi_override_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).dot_working,
        text_flow: Flow::Unbroken,
    }
    /// Compact semantic pill used for proof tiers, frame roles, resolutions, and trajectory phase.
    pub review_sabi_pill(theme: WorkbenchTheme, tone: SabiTone) {
        height: Length::Pixels(18.0),
        radius: 4.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: Colour { alpha: 0.14, ..sabi_tone_colour(theme, tone) },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `review_sabi_pill`.
    pub review_sabi_pill_text(theme: WorkbenchTheme, tone: SabiTone) {
        font: Font::Sans,
        font_size: 10.5,
        colour: sabi_tone_colour(theme, tone),
        text_flow: Flow::Unbroken,
    }
    /// Quiet right-aligned steering cadence caption inside `review_sabi_bar`.
    pub review_sabi_cadence_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Expandable Cost Ledger or Attention Audit card inside `review_diff_scroll`.
    pub review_sabi_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 8.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Header strip of `review_sabi_card`.
    pub review_sabi_card_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 8.0, 8.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Vertical list container inside `review_sabi_card`.
    pub review_sabi_list {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 8.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Individual Cost function entry or Attention frame audit row.
    pub review_sabi_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(0.0, 5.0),
        radius: 6.0,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).deck_rim },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Horizontal top metadata row inside `review_sabi_row`.
    pub review_sabi_row_top {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 4.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }
    /// Monospace function path or source location inside `review_sabi_row`.
    pub review_sabi_fn_name(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::MiddleEllipsis,
    }
    /// Monospace asymptotic bounds summary (`time · space · allocs`) inside a Cost row.
    pub review_sabi_bounds(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::BreakWord,
    }
    /// Muted monospace certificate hash or score caption inside `review_sabi_row`.
    pub review_sabi_cert(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Highlighted callout box showing the agent override reason on a discharged Attention frame.
    pub review_sabi_override_callout(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 5.0, 5.0),
        radius: 5.0,
        background: Colour { alpha: 0.14, ..chrome(theme).dot_working },
        border: Border { width: 1.0, colour: Colour { alpha: 0.45, ..chrome(theme).dot_working } },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Left-aligned row of quiet human feedback buttons (`Helpful` / `Noise` / `Taste`) inside an Attention row.
    pub review_verdict_row {
        width: Length::Share(1.0),
        padding: pad(0.0, 0.0, 2.0, 0.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Quiet borderless feedback button that fills gently on hover or selection.
    pub review_verdict_btn(theme: WorkbenchTheme, active: bool, tone: SabiTone) {
        height: Length::Pixels(22.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if active { Colour { alpha: 0.16, ..sabi_tone_colour(theme, tone) } } else { Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `review_verdict_btn`.
    pub review_verdict_text(theme: WorkbenchTheme, active: bool, tone: SabiTone) {
        font: Font::Sans,
        font_size: 11.0,
        colour: if active { sabi_tone_colour(theme, tone) } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
    }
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

    /// Compact wrapping segmented control track.
    pub segment_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(2, 2),
        gap: xy(2, 2),
        radius: 6.0,
        background: palette.sidebar_bg,
        border: border(1, palette.deck_rim),
        align_items: Alignment::Center,
        wrap: true,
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

//! Native Bloomery workbench styles across all four [`WorkbenchTheme`] palettes (`Sumi`, `Obsidian`, `Kuro`, and
//! `Washi`) for [`crate::PatchStage`] and [`crate::InboxStage`].
//!
//! Reuses [`WorkbenchTheme`] and [`chrome`] directly from `aethereal-bloomery-desk-ui` so both deployed stages match
//! Bloomery Desk's restrained hairline aesthetic without duplicating color palettes.

use aethereal_bloomery_desk_ui::DiffLineKind;
use aethereal_bloomery_desk_ui::styles::{SabiTone, WorkbenchTheme, chrome};
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

/// Maps semantic tone onto Bloomery Desk's restrained status ink colors.
pub fn tone_colour(theme: WorkbenchTheme, tone: SabiTone) -> Colour {
    let palette = chrome(theme);
    match tone {
        SabiTone::Muted => palette.ink_secondary,
        SabiTone::Clean => palette.dot_ready,
        SabiTone::Warn => palette.dot_working,
        SabiTone::Danger => palette.dot_danger,
    }
}

/// Subtle neutral hover fill matching Desk's dark/light chrome.
pub fn button_hover_bg(theme: WorkbenchTheme, disabled: bool) -> Colour {
    if disabled {
        return Colour::CLEAR;
    }
    if theme.is_dark() {
        Colour { alpha: 0.08, ..chrome(theme).ink_primary }
    } else {
        Colour { alpha: 0.06, ..chrome(theme).ink_primary }
    }
}

/// Subtle neutral press fill matching Desk's dark/light chrome.
pub fn button_press_bg(theme: WorkbenchTheme, disabled: bool) -> Colour {
    if disabled {
        return Colour::CLEAR;
    }
    if theme.is_dark() {
        Colour { alpha: 0.14, ..chrome(theme).ink_primary }
    } else {
        Colour { alpha: 0.10, ..chrome(theme).ink_primary }
    }
}

aethereal_ui::style! {
    /// Full-bleed stage surface matching Desk's stage well background.
    pub stage_root(theme: WorkbenchTheme) {
        width: fill,
        height: fill,
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Stretch,
    }

    /// 1px neutral hairline horizontal separator between header, evidence bar, and scrollable body.
    pub hairline_rule(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
        background: chrome(theme).header_rim,
        shrink: 0.0,
    }

    /// Compact single-row filter and action toolbar for [`crate::InboxStage`] without a duplicate stacked header.
    pub inbox_toolbar(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 10.0, 10.0),
        gap: gap(10.0, 8.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Stage header bar holding title/metadata on the left and fixed-position hairline actions on the right.
    pub stage_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 12.0, 12.0),
        gap: gap(12.0, 8.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Left-hand vertical stack inside `stage_header`.
    pub header_stack {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(260.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
    }

    /// Top horizontal row inside `header_stack` (status dot + title + state pill).
    pub header_title_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 4.0),
        align_items: Alignment::Center,
        wrap: true,
    }

    /// Metadata row beneath the stage title (`Agent #N · source -> target · +18 -4`).
    pub header_meta_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(10.0, 4.0),
        align_items: Alignment::Center,
        wrap: true,
    }

    /// Small 7px semantic status dot.
    pub status_dot(theme: WorkbenchTheme, tone: SabiTone) {
        width: Length::Pixels(7.0),
        height: Length::Pixels(7.0),
        radius: 3.5,
        background: tone_colour(theme, tone),
        shrink: 0.0,
    }

    /// Primary stage title label.
    pub header_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(theme).ink_primary,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }

    /// Quiet monospace metadata text (`Agent #4`, `branch -> engine/main`, diff stats).
    pub meta_mono(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Wraps,
    }

    /// Fixed action button cluster in the header (`Apply to main`, `Dismiss`, `Chat`, or filters + `Code`).
    pub action_cluster {
        gap: gap(8.0, 6.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Quiet 1px neutral hairline button that dims cleanly when disabled without shifting layout.
    pub hairline_btn(theme: WorkbenchTheme, disabled: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(28.0),
        radius: 6.0,
        padding: pad(11.0, 11.0, 0.0, 0.0),
        background: if disabled { Colour::CLEAR } else { palette.btn_bg },
        border: Border {
            width: 1.0,
            colour: if disabled { palette.disabled_border } else { palette.btn_border },
        },
        hover_border: Border {
            width: 1.0,
            colour: if disabled { palette.disabled_border } else { palette.btn_hover_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `hairline_btn`.
    pub hairline_btn_text(theme: WorkbenchTheme, disabled: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 12.0,
        colour: if disabled { palette.disabled_ink } else { palette.ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Filter or toggle button with quiet 1px hairline border and restrained active emphasis.
    pub filter_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(26.0),
        radius: 6.0,
        padding: pad(10.0, 10.0, 0.0, 0.0),
        background: if active { palette.drawer_card_bg } else { palette.btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { palette.btn_hover_border } else { palette.btn_border },
        },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `filter_btn`.
    pub filter_btn_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { palette.ink_primary } else { palette.ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Compact semantic pill used for resolution status, Sabi badges, and inbox entry kinds.
    pub tone_pill(theme: WorkbenchTheme, tone: SabiTone) {
        height: Length::Pixels(20.0),
        radius: 4.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: Colour { alpha: 0.14, ..tone_colour(theme, tone) },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Text inside `tone_pill`.
    pub tone_pill_text(theme: WorkbenchTheme, tone: SabiTone) {
        font: Font::Sans,
        font_size: 11.0,
        colour: tone_colour(theme, tone),
        text_flow: Flow::Unbroken,
    }

    /// Neutral hairline badge used for sender identifiers (`Agent #N`, `Human`).
    pub neutral_badge(theme: WorkbenchTheme) {
        height: Length::Pixels(20.0),
        radius: 4.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: chrome(theme).pill_bg,
        border: Border { width: 1.0, colour: chrome(theme).pill_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Text inside `neutral_badge`.
    pub neutral_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Evidence summary bar directly beneath the patch header when Sabi Cost or Attention data is present.
    pub evidence_bar(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 8.0, 8.0),
        gap: gap(8.0, 6.0),
        background: chrome(theme).drawer_bg,
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Main scrollable body column for both `PatchStage` and `InboxStage`.
    pub stage_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 14.0, 18.0),
        gap: gap(0.0, 12.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }

    /// Framed surface card used for diff files, Sabi evidence details, review cards, and inbox entries.
    pub surface_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: 8.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Top strip inside a `surface_card`.
    pub card_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 8.0, 8.0),
        gap: gap(8.0, 6.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Inner padded body inside a `surface_card`.
    pub card_body {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 8.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Framed diff file container using code surface tones.
    pub diff_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: 8.0,
        background: chrome(theme).code_bg,
        border: Border { width: 1.0, colour: chrome(theme).code_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// File path bar atop `diff_card`.
    pub diff_file_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 7.0, 7.0),
        gap: gap(8.0, 4.0),
        background: chrome(theme).drawer_bg,
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Monospace file path heading inside `diff_file_header`.
    pub diff_file_path(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }

    /// Vertical list of contiguous colored diff chunks inside `diff_card`.
    pub diff_chunk_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(0.0, 0.0, 4.0, 6.0),
        gap: gap(0.0, 1.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Contiguous diff chunk row holding a gutter range caption and a `RopeText` block.
    pub diff_chunk_row(theme: WorkbenchTheme, kind: DiffLineKind) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 3.0, 3.0),
        gap: gap(10.0, 0.0),
        background: match kind {
            DiffLineKind::Added => chrome(theme).diff_add_bg,
            DiffLineKind::Removed => chrome(theme).diff_del_bg,
            DiffLineKind::Hunk => chrome(theme).diff_hunk_bg,
            DiffLineKind::Context => Colour::CLEAR,
        },
        align_items: Alignment::Start,
        shrink: 0.0,
    }

    /// Monospace line-range gutter inside `diff_chunk_row`.
    pub diff_chunk_gutter(theme: WorkbenchTheme) {
        width: Length::Pixels(54.0),
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Monospace `RopeText` diff source block inside `diff_chunk_row`.
    pub diff_chunk_text(theme: WorkbenchTheme, kind: DiffLineKind) {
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

    /// Wrapping body prose inside cards and empty states.
    pub body_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Wraps,
    }

    /// Primary headline inside a review card or inbox entry card.
    pub card_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 13.0,
        colour: chrome(theme).ink_primary,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Wraps,
    }

    /// Horizontal wrapping strip of quantitative `ReviewMetric` pills or attachment badges.
    pub chip_strip {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 6.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Framed pill for one `ReviewMetric` (`name · before -> after · Pass/Warn/Regressed`).
    pub metric_pill(theme: WorkbenchTheme) {
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: gap(6.0, 4.0),
        radius: 6.0,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).deck_rim },
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Framed sub-row inside Sabi evidence or review critique lists.
    pub detail_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 7.0, 7.0),
        gap: gap(0.0, 4.0),
        radius: 6.0,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).deck_rim },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Top horizontal metadata row inside `detail_row` or an inbox entry card.
    pub row_top {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 6.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Flexible spacer pushing action clusters to the right edge without overflowing.
    pub flex_spacer {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }

    /// Quiet empty-state container when no patch or inbox entries are present.
    pub empty_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(20.0, 20.0, 22.0, 22.0),
        gap: gap(0.0, 6.0),
        radius: 8.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Start,
        shrink: 0.0,
    }
}

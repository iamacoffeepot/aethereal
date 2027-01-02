//! Layout and surface styles for [`HistoryPanel`](crate::HistoryPanel), routing all colours through
//! [`aethereal_bloomery_desk_ui::styles::chrome`] and [`aethereal_bloomery_desk_ui::styles::diff_ink`].

use aethereal_bloomery_desk_ui::review::DiffLineKind;
use aethereal_bloomery_desk_ui::styles::{WorkbenchTheme, chrome, diff_ink};
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

/// Background tint for one rendered diff line.
#[must_use]
pub fn diff_row_bg(theme: WorkbenchTheme, kind: DiffLineKind) -> Colour {
    let palette = chrome(theme);
    match kind {
        DiffLineKind::Added => palette.diff_add_bg,
        DiffLineKind::Removed => palette.diff_del_bg,
        DiffLineKind::Hunk => palette.tool_group_bg,
        DiffLineKind::Context => Colour::CLEAR,
    }
}

aethereal_ui::style! {
    /// Full-bleed root container filling the `child { ... }` slot allocated by `Desk`.
    pub panel_root(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        background: chrome(theme).sidebar_bg,
    }

    /// Top stage header strip with History title, mode switcher (`Commits` | `Agents`), and build summary.
    pub panel_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 10.0, 10.0),
        gap: gap(10.0, 0.0),
        align_items: Alignment::Center,
        background: chrome(theme).header_bg,
        shrink: 0.0,
    }

    /// Horizontal toolbar inside the History stage (branch selector pills or agent filter pills + search).
    pub history_toolbar_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 8.0, 8.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        background: chrome(theme).header_bg,
        shrink: 0.0,
    }

    /// Single-pixel horizontal hairline divider.
    pub hairline_h(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
        background: chrome(theme).sidebar_rim,
        shrink: 0.0,
    }

    /// Single-pixel vertical hairline divider between timeline rail and diff inspector.
    pub hairline_v(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Share(1.0),
        background: chrome(theme).sidebar_rim,
        shrink: 0.0,
    }

    /// Flexible spacer pushing trailing controls right.
    pub flex_spacer {
        grow: 1.0,
        shrink: 1.0,
    }

    /// Title and subtitle stack inside the header.
    pub title_stack {
        gap: gap(2.0, 0.0),
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }

    /// Primary header title.
    pub header_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Muted subtitle / secondary metadata text.
    pub muted_meta(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
    }

    /// Monospace compact metadata / hash text.
    pub mono_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Quiet filter or mode pill button (`Commits`, `Agents`, `All`, `Recent`, `Archived`, branch names).
    pub history_filter_pill(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(24.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        background: if active { chrome(theme).card_bg } else { Colour::CLEAR },
        hover_background: chrome(theme).btn_bg,
        press_background: chrome(theme).card_bg,
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).card_border } else { Colour::CLEAR },
        },
        radius: 5.0,
        shrink: 0.0,
    }

    /// Label inside `history_filter_pill`.
    pub filter_pill_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
    }

    /// Inline text action button with a quiet 1px neutral hairline outline.
    pub hairline_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(24.0),
        padding: pad(9.0, 9.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        radius: 5.0,
        background: Colour::CLEAR,
        hover_background: chrome(theme).btn_bg,
        press_background: chrome(theme).card_bg,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        shrink: 0.0,
    }

    /// Label inside `hairline_btn`.
    pub hairline_btn_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Stack wrapper around `history_search_input` allowing an overlaid placeholder when empty.
    pub history_search_wrap {
        width: Length::Pixels(240.0),
        height: Length::Pixels(28.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Search input box inside the Agents History toolbar.
    pub history_search_input(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        padding: pad(8.0, 8.0, 3.0, 3.0),
        background: chrome(theme).card_bg,
        colour: chrome(theme).ink_primary,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        font_size: 12.0,
        radius: 6.0,
    }

    /// Muted placeholder text inside `history_search_wrap`.
    pub history_search_placeholder(theme: WorkbenchTheme) {
        font_size: 12.0,
        padding: pad(9.0, 8.0, 0.0, 0.0),
        colour: chrome(theme).text_placeholder,
        text_flow: Flow::Unbroken,
    }

    /// Main split body row for Commit Timeline + Commit Diff Inspector.
    pub commits_split {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }

    /// Left Commit Timeline column.
    pub commit_rail(theme: WorkbenchTheme) {
        width: Length::Pixels(290.0),
        height: Length::Share(1.0),
        background: chrome(theme).sidebar_bg,
        shrink: 0.0,
    }

    /// Scrollable vertical list container.
    pub panel_scroll {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(6.0, 0.0),
    }

    /// Vertical list wrapper for repeated items.
    pub item_list {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
    }

    /// Clickable borderless list row for one commit in the timeline rail.
    pub commit_row(theme: WorkbenchTheme, selected: bool) {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(3.0, 0.0),
        radius: 6.0,
        background: if selected { chrome(theme).card_bg } else { Colour::CLEAR },
        hover_background: chrome(theme).btn_bg,
        press_background: chrome(theme).card_bg,
    }

    /// Horizontal row inside cards and list items.
    pub row_line {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Primary row title text.
    pub row_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Right-hand Commit Inspector and Diff column.
    pub diff_pane {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Share(1.0),
    }

    /// Commit header summary card inside the diff pane.
    pub commit_summary_bar(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 10.0, 10.0),
        gap: gap(4.0, 0.0),
        background: chrome(theme).header_bg,
        shrink: 0.0,
    }

    /// Changed files strip inside the diff pane.
    pub changed_files_strip(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 6.0, 6.0),
        gap: gap(4.0, 0.0),
        background: chrome(theme).sidebar_bg,
        shrink: 0.0,
    }

    /// Clickable row for one changed file in a commit.
    pub file_change_row(theme: WorkbenchTheme, selected: bool) {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 4.0, 4.0),
        gap: gap(8.0, 0.0),
        radius: 5.0,
        align_items: Alignment::Center,
        background: if selected { chrome(theme).card_bg } else { Colour::CLEAR },
        hover_background: chrome(theme).btn_bg,
        press_background: chrome(theme).card_bg,
    }

    /// Single-letter change badge (`A`, `M`, `D`).
    pub file_badge_text(colour: Colour) {
        font: Font::Mono,
        font_size: 11.0,
        colour: colour,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Monospace file path text inside `file_change_row`.
    pub file_path_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Scrollable diff body container.
    pub diff_scroll {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 8.0, 12.0),
    }

    /// Vertical list of diff lines.
    pub diff_list {
        width: Length::Share(1.0),
        gap: gap(1.0, 0.0),
    }

    /// Single rendered line inside the commit diff view.
    pub diff_line_row(theme: WorkbenchTheme, kind: DiffLineKind) {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 1.0, 1.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        background: diff_row_bg(theme, kind),
        radius: 2.0,
    }

    /// Monospace line-number gutter inside `diff_line_row`.
    pub diff_gutter_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Monospace code text inside `diff_line_row`.
    pub diff_body_text(theme: WorkbenchTheme, kind: DiffLineKind) {
        font: Font::Mono,
        font_size: 11.5,
        colour: diff_ink(theme, kind),
    }

    /// Row card for one agent inside the Agents History sub-view.
    pub history_agent_row_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(4.0, 0.0),
        background: chrome(theme).card_bg,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        radius: 8.0,
    }

    /// Small coloured status dot.
    pub status_dot(colour: Colour) {
        width: Length::Pixels(7.0),
        height: Length::Pixels(7.0),
        radius: 4.0,
        background: colour,
        shrink: 0.0,
    }

    /// Compact pill showing `Recent` or `Archived`.
    pub bucket_chip(theme: WorkbenchTheme) {
        padding: pad(6.0, 6.0, 1.0, 1.0),
        radius: 4.0,
        background: chrome(theme).tool_group_bg,
        shrink: 0.0,
    }

    /// Agent summary body text inside `history_agent_row_card`.
    pub agent_body_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
    }

    /// Horizontal row of branch selector pills.
    pub branch_pills_row {
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }
}

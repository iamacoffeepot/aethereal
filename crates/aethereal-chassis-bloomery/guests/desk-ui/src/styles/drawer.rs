//! Slide-out drawer, worker and patch queue cards, X-ray readout, Sabi review cards, and file browser.

use super::chat::pill_indicator_colour;
use super::settings::{hover_tint, press_tint};
use super::stage::diff_background;
use super::theme::{STAGE_LENS_STRIP_HEIGHT_PIXELS, WorkbenchTheme, chrome, desk_popover_surface};
use crate::review::DiffLineKind;
use crate::tool_group::PillTone;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

/// Logical height of `file_stage_header` inside `FileStage` so `Desk::stage_well_rect_ui` insets `Screens`'s
/// `Board` viewport directly beneath the header bar when an actor file viewer is active.
pub const FILE_STAGE_HEADER_HEIGHT_PIXELS: f32 = 42.0;

aethereal_ui::style! {
    /// Virtualized full-height vertical scroll container inside the 320px Queue Pane.
    pub queue_pane_scroll(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels((width_pixels - 6.0).max(120.0)),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 10.0, 12.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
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
    /// Non-interactive header row of a queue card.
    pub queue_card_top_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Soft non-interactive borderless `[stage]` tag inside a queue card.
    pub stage_tag(theme: WorkbenchTheme) {
        height: Length::Pixels(18.0),
        radius: 4.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: chrome(theme).chip_bg,
        border: Border { width: 0.0, colour: Colour::CLEAR },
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
    /// Compact 6px dot of whether a patch merges, in its card's tone.
    pub merge_status_dot(tone: PillTone, theme: WorkbenchTheme) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: pill_indicator_colour(tone, theme),
        shrink: 0.0,
    }
    /// Read-only headline inside an expanded patch diff card.
    pub xray_headline(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }
    /// Monospace branch/file metadata inside an expanded patch diff card.
    pub xray_mono(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Wraps,
    }
    /// Borderless tab strip (`Chat | Swarm | Queue | Files | Export`) harmonized with the center lens strip.
    pub drawer_tab_strip(_theme: WorkbenchTheme) {
        height: Length::Pixels(26.0),
        padding: pad(0.0, 0.0, 0.0, 0.0),
        gap: gap(3.0, 0.0),
        background: Colour::CLEAR,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// One tab button inside `drawer_tab_strip` with explicit resting/hover/press fills to avoid overlay tint flicker.
    pub drawer_tab_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        let active_bg = if theme.is_dark() { palette.accent_bg } else { palette.drawer_card_bg };
        let active_border = if theme.is_dark() {
            Border { width: 0.0, colour: Colour::CLEAR }
        } else {
            Border { width: 1.0, colour: palette.card_border }
        };
        height: Length::Pixels(23.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: if active { active_bg } else { Colour::CLEAR },
        hover_background: if active {
            active_bg
        } else {
            Colour { alpha: 0.07, ..palette.ink_primary }
        },
        press_background: if active {
            active_bg
        } else {
            Colour { alpha: 0.12, ..palette.ink_primary }
        },
        border: if active { active_border } else { Border { width: 0.0, colour: Colour::CLEAR } },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `drawer_tab_btn`.
    pub drawer_tab_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 11.5,
        colour: if active {
            palette.ink_primary
        } else if theme.is_dark() {
            palette.ink_muted
        } else {
            palette.ink_secondary
        },
        text_flow: Flow::Unbroken,
    }
    /// Full-height vertical column inside the Files drawer tab keeping the navigation header pinned above scrolling code.
    pub files_drawer_pane(width_pixels: f32) {
        width: Length::Pixels((width_pixels - 6.0).max(120.0)),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }
    /// Sticky top bar holding breadcrumb navigation and file status above the scrollable Files body.
    pub files_sticky_header {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 10.0, 6.0),
        gap: gap(0.0, 6.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Scrollable file listing or source viewer below `files_sticky_header`.
    pub files_body_scroll(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels((width_pixels - 6.0).max(120.0)),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 6.0, 12.0),
        gap: gap(0.0, 8.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }
    /// Branch selector button inside the Files drawer header (`Popup` anchor).
    pub file_branch_btn(theme: WorkbenchTheme, open: bool) {
        height: Length::Pixels(24.0),
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: if open { chrome(theme).accent_bg } else { chrome(theme).drawer_card_bg },
        border: Border {
            width: 1.0,
            colour: if open { chrome(theme).accent_border } else { chrome(theme).drawer_card_border },
        },
        columns: vec![Track::Share(1.0)],
        align_items: Alignment::Center,
        justify_items: Alignment::Stretch,
    }
    /// Inner row of `file_branch_btn`.
    pub file_branch_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Branch name text inside `file_branch_btn`.
    pub file_branch_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Popup menu panel listing available workspace branches.
    pub file_branch_panel(theme: WorkbenchTheme): desk_popover_surface(theme) {
        width: Length::Pixels(236.0),
        padding: pad(4.0, 4.0, 4.0, 4.0),
        gap: gap(0.0, 1.0),
    }
    /// Compact live search box inside the Files drawer sticky header.
    pub file_search_box(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(26.0),
        radius: 6.0,
        padding: pad(7.0, 6.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        background: chrome(theme).input_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Stack wrapping the file search `TextInput` and its placeholder.
    pub file_search_field_wrap {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(22.0),
        align_items: Alignment::Stretch,
    }
    /// Borderless single-line `TextInput` inside `file_search_box`.
    pub file_search_input(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(22.0),
        padding: pad(0.0, 0.0, 3.0, 2.0),
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        background: Colour::CLEAR,
    }
    /// Placeholder label layered inside `file_search_field_wrap` when empty.
    pub file_search_placeholder(theme: WorkbenchTheme) {
        padding: pad(0.0, 0.0, 3.0, 2.0),
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).text_placeholder,
        text_flow: Flow::Ellipsis,
    }
    /// Quiet 1px neutral hairline-outlined `.*` regex toggle inside `file_search_box`, matching the composer `MD` pill.
    pub file_search_regex_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(24.0),
        height: Length::Pixels(20.0),
        radius: 4.5,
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
    /// Label inside `file_search_regex_btn`.
    pub file_search_regex_label(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.0,
        colour: if active { chrome(theme).md_active_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Clickable matching line snippet row in the Files search matches preview list.
    pub file_search_match_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(24.0),
        radius: 5.0,
        padding: pad(6.0, 6.0, 3.0, 3.0),
        background: if active { chrome(theme).accent_bg } else { Colour::CLEAR },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Inner row of a clickable search match snippet holding `L<num>` badge and preview text.
    pub file_search_match_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Line-number label (`L42`) inside a search match preview row.
    pub file_search_match_line_badge(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 10.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Truncated line snippet inside a search match preview row.
    pub file_search_match_snippet(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.0,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_secondary },
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Quiet muted status label shown when a regex search pattern is currently incomplete or invalid.
    pub file_search_error_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Ellipsis,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }
    /// Compact status + directory navigation row inside `files_sticky_header`.
    pub file_header_controls_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Clickable directory or file entry row inside the Files tree.
    pub file_entry_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Share(1.0),
        height: Length::Pixels(26.0),
        radius: 6.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Inner row of a File Tree entry.
    pub file_entry_row {
        width: Length::Share(1.0),
        gap: gap(7.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Entry name inside a File Tree row.
    pub file_entry_name(theme: WorkbenchTheme, is_dir: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if is_dir { chrome(theme).ink_primary } else { chrome(theme).ink_secondary },
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Quiet right-aligned binary kind badge pill (e.g. `ichor.asset.character_manifest`) on a File Tree row or File
    /// Stage header.
    pub file_kind_badge_pill(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(18.0),
        max_width: Length::Pixels(168.0),
        min_width: Length::Pixels(0.0),
        padding: pad(5.0, 5.0, 0.0, 0.0),
        radius: 4.0,
        background: palette.drawer_card_bg,
        border: Border { width: 1.0, colour: palette.drawer_card_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.5,
    }
    /// Monospace label inside [`file_kind_badge_pill`].
    pub file_kind_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_secondary,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }
    /// Quiet cross-branch links section displayed above the file tree when a branch mounts links.
    pub files_links_section {
        width: Length::Share(1.0),
        padding: pad(0.0, 0.0, 2.0, 8.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Vertical list of mounted cross-branch link rows.
    pub files_links_list {
        width: Length::Share(1.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// One cross-branch link row with path/status on the left and quiet hover-fill actions on the right.
    pub file_link_row {
        width: Length::Share(1.0),
        padding: pad(6.0, 4.0, 4.0, 4.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Left text stack (mounted path + freshness status) inside a cross-branch link row.
    pub file_link_info {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 1.0),
        align_items: Alignment::Stretch,
    }
    /// Mounted link path label.
    pub file_link_path_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Ellipsis,
    }
    /// Freshness status caption (`Up to date`, `Update available`, or `Upstream missing`).
    pub file_link_meta_text(theme: WorkbenchTheme, needs_update: bool) {
        font: Font::Sans,
        font_size: 11.0,
        colour: if needs_update { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        text_flow: Flow::Ellipsis,
    }
    /// Inline link action control (`Update` / `Follow` / `Pinned`) with a quiet neutral hairline outline.
    pub file_link_action_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(22.0),
        radius: 5.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: Colour::CLEAR,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside the `Update` link sync button.
    pub file_link_action_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
    /// Label inside the `Follow` / `Pinned` toggle control.
    pub file_link_toggle_text(theme: WorkbenchTheme, follow: bool) {
        font: Font::Mono,
        font_size: 11.0,
        colour: if follow { chrome(theme).ink_secondary } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
    }
    /// Full-stage File Viewer header bar above the scrolled file content or live `Screens` viewer viewport.
    pub file_stage_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(FILE_STAGE_HEADER_HEIGHT_PIXELS),
        padding: pad(16.0, 16.0, 0.0, 0.0),
        gap: gap(10.0, 0.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Header-only shell for `FileStage` when a `Board`-layer actor viewer is active, keeping the center viewport
    /// completely transparent and interactive below the 42px header bar.
    pub file_stage_actor_shell(left: f32, width: f32) {
        margin: Edges {
            left: Length::Pixels(left),
            top: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS),
            right: Length::Pixels(0.0),
            bottom: Length::Pixels(0.0),
        },
        width: Length::Pixels(width),
        height: Length::Pixels(FILE_STAGE_HEADER_HEIGHT_PIXELS + 1.0),
        background: Colour::CLEAR,
    }
    /// Quiet 1px neutral hairline viewer picker trigger inside `file_stage_header`.
    pub file_stage_view_as_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(26.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        radius: 5.0,
        background: Colour::CLEAR,
        hover_background: hover_tint(theme),
        press_background: press_tint(theme),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label and chevron row inside [`file_stage_view_as_btn`].
    pub file_stage_view_as_row {
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Checkmark slot and label row inside one viewer picker candidate.
    pub file_viewer_candidate_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Fixed slot holding the active candidate's checkmark, kept by the others so every label starts at one edge.
    pub file_viewer_check_slot {
        width: Length::Pixels(12.0),
        height: Length::Pixels(12.0),
        shrink: 0.0,
    }
    /// Label text inside [`file_stage_view_as_btn`].
    pub file_stage_view_as_text(theme: WorkbenchTheme) {
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
    /// Padded container for a calm fallback notice alert inside `FileStage`.
    pub file_stage_fault_wrap {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 10.0, 4.0),
        shrink: 0.0,
    }
    /// Monospace hex offset column inside the built-in `Hex` file viewer.
    pub file_hex_offset(theme: WorkbenchTheme) {
        width: Length::Pixels(76.0),
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Monospace hex bytes column inside the built-in `Hex` file viewer.
    pub file_hex_bytes(theme: WorkbenchTheme) {
        width: Length::Pixels(368.0),
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Monospace ASCII gutter column inside the built-in `Hex` file viewer.
    pub file_hex_ascii(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }
    /// Quiet neutral badge row inside `Settings -> File Viewers`.
    pub settings_viewer_meta_row {
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Subtle hairline pill badge inside `Settings -> File Viewers`.
    pub settings_viewer_badge(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        padding: pad(7.0, 7.0, 2.0, 2.0),
        border: Border { width: 1.0, colour: palette.btn_border },
        radius: 5.0,
        background: palette.header_bg,
        shrink: 0.0,
    }
    /// Text inside [`settings_viewer_badge`].
    pub settings_viewer_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Monospace file path heading inside `file_stage_header` with a safe non-collapsing minimum width.
    pub file_stage_title(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 13.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(64.0),
        text_flow: Flow::MiddleEllipsis,
    }
    /// Single-line ellipsizing branch and line-count readout inside `file_stage_header`.
    pub file_stage_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        max_width: Length::Pixels(210.0),
        text_flow: Flow::Ellipsis,
    }
    /// Scrollable full-stage body for rendered Markdown.
    pub file_stage_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 14.0, 20.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }
    /// Virtualized scrollable source-line list inside `FileStage` so `Jump::Item` jumps straight to any matched line.
    pub file_stage_lines_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 10.0, 16.0),
        gap: gap(0.0, 1.0),
        background: chrome(theme).code_bg,
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }
    /// One line row inside `file_stage_lines_scroll`, tinted when matching the active file search query.
    pub file_code_line(theme: WorkbenchTheme, kind: DiffLineKind, matched: bool, active_match: bool) {
        width: Length::Share(1.0),
        radius: 4.0,
        padding: pad(8.0, 8.0, 1.0, 1.0),
        gap: gap(8.0, 0.0),
        background: if active_match {
            chrome(theme).accent_bg
        } else if matched {
            Colour { alpha: 0.42, ..chrome(theme).accent_bg }
        } else {
            diff_background(theme, kind)
        },
        border: Border {
            width: 1.0,
            colour: if active_match { chrome(theme).accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Start,
        shrink: 0.0,
    }
    /// Monospace line-number gutter inside `file_code_line`.
    pub file_code_gutter(theme: WorkbenchTheme, matched: bool, active_match: bool) {
        width: Length::Pixels(36.0),
        font: Font::Mono,
        font_size: 12.0,
        colour: if active_match {
            chrome(theme).accent_ink
        } else if matched {
            chrome(theme).ink_primary
        } else {
            chrome(theme).ink_muted
        },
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
    /// Salience / role pill badge (`DEFECT 86` or `HOTSPOT 64`) on an attention frame.
    pub review_badge(colour: Colour) {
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
    pub review_badge_text(colour: Colour) {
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
    /// Quiet sub-bar beneath the drawer tabs holding the project scope filter and summary counts.
    pub queue_filter_bar(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        gap: gap(4.0, 0.0),
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Borderless filter pill button (`All`) inside `queue_filter_bar`.
    pub queue_filter_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(22.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if active { chrome(theme).drawer_card_bg } else { Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Bounded current-scope filter pill (`This stage`) capped so trailing `Code` and `Open Stage` never overflow.
    pub queue_filter_current_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(22.0),
        min_width: Length::Pixels(44.0),
        max_width: Length::Pixels(96.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if active { chrome(theme).drawer_card_bg } else { Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 1.0,
    }
    /// Label inside `queue_filter_btn`.
    pub queue_filter_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
    }
    /// Ellipsizing label inside `queue_filter_current_btn`.
    pub queue_filter_current_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Monospace active/ready summary on the right of `queue_filter_bar`.
    pub queue_filter_meta(theme: WorkbenchTheme) {
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Ellipsis,
    }
    /// Subtle count pill next to `Queue` inside the drawer tab strip.
    pub queue_drawer_tab_badge(theme: WorkbenchTheme) {
        height: Length::Pixels(16.0),
        radius: 8.0,
        padding: pad(5.0, 5.0, 0.0, 0.0),
        background: chrome(theme).accent_bg,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Numeric count inside `queue_drawer_tab_badge`.
    pub queue_drawer_tab_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).accent_ink,
        text_flow: Flow::Unbroken,
    }
    /// Anchored collapsible section toggle (`Workers (N)`, `Ready to Review (N)`), staying in place when count is 0.
    pub queue_section_toggle {
        width: Length::Share(1.0),
        height: Length::Pixels(24.0),
        radius: 5.0,
        padding: pad(4.0, 4.0, 0.0, 0.0),
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Inner row inside `queue_section_toggle`.
    pub queue_section_toggle_row {
        width: Length::Share(1.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Section heading text inside `queue_section_toggle`, muted when empty (`count == 0`).
    pub queue_section_toggle_text(theme: WorkbenchTheme, enabled: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if enabled { chrome(theme).ink_secondary } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
    }
    /// Clickable quiet card surface for a worker or patch row inside the Queue drawer.
    pub queue_row_card(theme: WorkbenchTheme, highlighted: bool) {
        width: Length::Share(1.0),
        radius: 8.0,
        background: if highlighted { chrome(theme).accent_bg } else { chrome(theme).drawer_card_bg },
        border: Border {
            width: 1.0,
            colour: if highlighted { chrome(theme).accent_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Flex-shrinking clickable main area inside a quiet queue row card so trailing actions stay inside card bounds.
    pub queue_row_trigger {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        radius: 7.0,
        padding: pad(9.0, 9.0, 8.0, 8.0),
        background: Colour::CLEAR,
        align_items: Alignment::Stretch,
        justify_content: Distribute::Start,
    }
    /// Inner vertical stack inside `queue_row_trigger`.
    pub queue_row_stack {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 5.0),
        align_items: Alignment::Stretch,
    }
    /// Indented metadata row (line 2) beneath a worker intent or patch title.
    pub queue_row_meta {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(13.0, 0.0, 0.0, 0.0),
        gap: gap(6.0, 3.0),
        align_items: Alignment::Center,
        wrap: true,
    }
    /// Wrapping monospace file summary inside a queue patch card.
    pub queue_card_files(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }
    /// Quiet borderless inline `×` icon button (`22x22px` hit target) for atomic Cancel/Discard/Delete.
    pub queue_inline_x_btn {
        width: Length::Pixels(22.0),
        height: Length::Pixels(22.0),
        radius: 5.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Phase step label (`Edit`, `Build`, `Verify`, `Build failed`) inside a compact worker row.
    pub worker_phase_word(theme: WorkbenchTheme, active: bool, done: bool, failed: bool) {
        font: Font::Sans,
        font_size: 11.0,
        colour: if failed {
            chrome(theme).dot_danger
        } else if active {
            chrome(theme).accent_ink
        } else if done {
            chrome(theme).dot_ready
        } else {
            chrome(theme).ink_muted
        },
        text_flow: Flow::Unbroken,
    }
    /// Compact added-line count (`+42`) inside a patch row or diff file header.
    pub patch_diff_add_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).diff_add_ink,
        text_flow: Flow::Unbroken,
    }
    /// Compact removed-line count (`-9`) inside a patch row or diff file header.
    pub patch_diff_del_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).diff_del_ink,
        text_flow: Flow::Unbroken,
    }
    /// Quiet pill of whether a patch merges inside a patch row, in its card's tone.
    pub patch_status_pill(theme: WorkbenchTheme, tone: PillTone) {
        height: Length::Pixels(18.0),
        radius: 4.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: Colour {
            alpha: 0.14,
            ..pill_indicator_colour(tone, theme)
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `patch_status_pill`.
    pub patch_status_pill_text(theme: WorkbenchTheme, tone: PillTone) {
        font: Font::Sans,
        font_size: 11.0,
        colour: pill_indicator_colour(tone, theme),
        text_flow: Flow::Unbroken,
    }
}

#[must_use]
pub fn patch_row_card_style(theme: WorkbenchTheme, reviewing: bool, previewing: bool) -> Style {
    queue_row_card(theme, reviewing || previewing)
}

#[must_use]
pub fn patch_previewing_style(theme: WorkbenchTheme) -> Style {
    worker_phase_word(theme, true, false, false)
}

/// Shell style for `FileStage`: header-only transparent strip when a `Board`-layer viewer actor is active, or the
/// full opaque stage-well surface for built-in `Text` / `Hex` views.
#[must_use]
pub fn file_stage_shell(theme: WorkbenchTheme, left: f32, width: f32, height: f32, actor_active: bool) -> Style {
    if actor_active {
        file_stage_actor_shell(left, width)
    } else {
        super::agent::agent_stage_shell(theme, left, width, height)
    }
}

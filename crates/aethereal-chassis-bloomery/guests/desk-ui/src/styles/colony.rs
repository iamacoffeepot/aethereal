//! Restrained dark/light styles for Bloomery ADR-0007 Unified Colony Workbench chrome:
//! 34px `Projects` header, unified tree guides & scoped creation popover, `Inbox` header & stage,
//! `<- Back to Inbox` return strip, searchable Agent tree switcher, collapsible hierarchy trail,
//! always-visible Code Source strip, message origin headers, typed Patch chips, and `/` tool autocomplete.

use super::theme::{WorkbenchTheme, chrome, desk_modal_surface, desk_popover_surface};
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Quiet section title (`Projects`) aligned left inside the 34px left-sidebar header.
    pub projects_header_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Padded footer wrapper holding the quiet bottom `+ New Project` row inside `projects_sidebar_scroll`.
    pub projects_new_footer_wrap {
        width: Length::Share(1.0),
        padding: pad(6.0, 6.0, 0.0, 6.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Quiet full-width borderless `+ New Project` row anchored at the bottom of the projects tree.
    pub projects_tree_new_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(26.0),
        radius: 5.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: Colour::CLEAR,
        hover_background: palette.row_hover,
        press_background: palette.row_selected,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// Quiet `+ New Project` label resting at `ink_muted` and brightening to `ink_primary` on hover.
    pub projects_tree_new_text(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 12.0,
        colour: palette.ink_muted,
        hover_colour: palette.ink_primary,
        press_colour: palette.ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Non-shrinking `16x16` hit-target tooltip wrapper centering a `13x13` `AgentStatusMark` icon slot.
    pub status_mark_tip {
        width: Length::Pixels(16.0),
        height: Length::Pixels(16.0),
        align_items: Alignment::Center,
        justify_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Borderless `+` glyph resting at `ink_muted` and brightening to `ink_primary` on hover.
    pub projects_header_add_text(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 14.0,
        colour: palette.ink_muted,
        hover_colour: palette.ink_primary,
        press_colour: palette.ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Borderless disclosure chevron button on collapsible Project and parent Agent tree rows (no hover fill or border).
    pub tree_disclosure_btn {
        width: Length::Pixels(16.0),
        height: Length::Pixels(20.0),
        radius: 4.0,
        background: Colour::CLEAR,
        hover_background: Colour::CLEAR,
        press_background: Colour::CLEAR,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Quiet spacer preserving horizontal alignment on leaf tree rows without a disclosure chevron.
    pub tree_disclosure_spacer {
        width: Length::Pixels(16.0),
        height: Length::Pixels(16.0),
        shrink: 0.0,
    }

    /// Borderless per-project `+` trigger opening the scoped `Agent | Stage` creation popover (no hover fill or border).
    pub tree_project_add_btn(_theme: WorkbenchTheme) {
        width: Length::Pixels(20.0),
        height: Length::Pixels(20.0),
        radius: 4.0,
        background: Colour::CLEAR,
        hover_background: Colour::CLEAR,
        press_background: Colour::CLEAR,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Comfortable `320px` scoped `Agent | Stage` creation popover anchored to a Project row.
    pub tree_create_popover(theme: WorkbenchTheme): desk_popover_surface(theme) {
        width: Length::Pixels(320.0),
        padding: pad(8.0, 8.0, 8.0, 8.0),
        gap: gap(0.0, 8.0),
    }

    /// Two-line archetype option row inside `tree_create_popover` (`popup_hover` / `popup_selected`, radius 4).
    pub tree_archetype_row(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        radius: 4.0,
        background: Colour::CLEAR,
        hover_background: palette.popup_hover,
        press_background: palette.popup_selected,
        align_items: Alignment::Stretch,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// Vertical stack holding the archetype title above its description inside `tree_archetype_row`.
    pub tree_archetype_col {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Start,
    }

    /// Unbroken archetype name inside `tree_archetype_row`.
    pub tree_archetype_name(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Wrapping secondary archetype description underneath `tree_archetype_name`.
    pub tree_archetype_desc(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Subtle floating top-right `Exit Play · Esc / F1` pill shown during full-bleed Play Mode.
    pub play_mode_exit_btn(theme: WorkbenchTheme, top_pixels: f32) {
        let palette = chrome(theme);
        height: Length::Pixels(24.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        margin: Edges {
            left: Length::Pixels(0.0),
            right: Length::Pixels(12.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        radius: 5.0,
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::End),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        background: palette.header_bg,
        hover_background: palette.btn_bg,
        press_background: palette.card_bg,
        border: Border { width: 1.0, colour: palette.btn_border },
        shrink: 0.0,
    }

    /// Quiet monospace label inside `play_mode_exit_btn`.
    pub play_mode_exit_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Inline 2-step confirmation button for permanent removal from the Archive drawer.
    pub archive_confirm_delete_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(20.0),
        padding: pad(6.0, 6.0, 0.0, 0.0),
        radius: 4.0,
        background: palette.btn_bg,
        border: Border { width: 1.0, colour: palette.dot_danger },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Danger-tinted label inside `archive_confirm_delete_btn`.
    pub archive_confirm_delete_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).dot_danger,
        text_flow: Flow::Unbroken,
    }

    /// Borderless `input_bg` segmented track for `Agent | Stage` tabs inside the scoped creation popover.
    pub tree_create_tab_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(26.0),
        padding: pad(2.0, 2.0, 2.0, 2.0),
        gap: gap(2.0, 0.0),
        radius: 6.0,
        background: chrome(theme).input_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Borderless tab button (`Agent` or `Stage`) inside `tree_create_tab_row`.
    pub tree_create_tab_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(22.0),
        radius: 4.0,
        background: if active { palette.popup_selected } else { Colour::CLEAR },
        hover_background: if active { palette.popup_selected } else { palette.popup_hover },
        press_background: palette.popup_selected,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
    }

    /// Label inside `tree_create_tab_btn`.
    pub tree_create_tab_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { palette.ink_primary } else { palette.ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Wrap row of creation-time provider chips inside the scoped `Agent` creation popover.
    pub tree_provider_row {
        width: Length::Share(1.0),
        gap: gap(4.0, 4.0),
        wrap: true,
        align_items: Alignment::Center,
    }

    /// Borderless provider chip inside the scoped `Agent` creation popover (`popup_selected` when active).
    pub tree_provider_chip(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(22.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        radius: 4.0,
        background: if active { palette.popup_selected } else { Colour::CLEAR },
        hover_background: if active { palette.popup_selected } else { palette.popup_hover },
        press_background: palette.popup_selected,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `tree_provider_chip`.
    pub tree_provider_chip_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { palette.ink_primary } else { palette.ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Container for nested child Stage and Agent rows beneath an expanded Project (`0` gap for continuous guides).
    pub colony_children_list {
        width: Length::Share(1.0),
        gap: gap(0.0, 0.0),
        align_items: Alignment::Stretch,
    }

    /// One nested Stage or Agent row inside the unified tree (3 clear steps: clear / `row_hover` / `row_selected` / `row_selected_hover`).
    pub colony_tree_row(theme: WorkbenchTheme, selected: bool, indent_pixels: f32) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(26.0),
        radius: 5.0,
        padding: Edges {
            left: Space::Pixels(indent_pixels),
            right: Space::Pixels(4.0),
            top: Space::Pixels(0.0),
            bottom: Space::Pixels(0.0),
        },
        gap: gap(4.0, 0.0),
        background: if selected { palette.row_selected } else { Colour::CLEAR },
        hover_background: if selected { palette.row_selected_hover } else { palette.row_hover },
        press_background: if selected { palette.row_selected_hover } else { palette.row_hover },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Continuous 1px vertical tree guide hairline (`26px` tall to join seamlessly across adjacent child rows).
    pub colony_tree_guide(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Pixels(26.0),
        background: chrome(theme).header_rim,
        shrink: 0.0,
    }

    /// Icon slot for lifecycle marks (`▢`, `⊙`, `○`, check, dashed, `!`) in tree and switcher rows.
    pub colony_icon_slot(colour: Colour) {
        width: Length::Pixels(13.0),
        height: Length::Pixels(13.0),
        colour: colour,
        shrink: 0.0,
    }

    /// Clickable label span inside a unified tree child row (defers hover/press fill to the outer row).
    pub colony_tree_select_btn {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(24.0),
        padding: pad(2.0, 4.0, 0.0, 0.0),
        background: Colour::CLEAR,
        hover_background: Colour::CLEAR,
        press_background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }

    /// Text label for a Stage or Agent row (`ink_primary` when selected in every theme, `ink_secondary` at rest).
    pub colony_tree_label(theme: WorkbenchTheme, selected: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 12.0,
        colour: if selected { palette.ink_primary } else { palette.ink_secondary },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Quiet monospace countdown or metadata label on the trailing edge of a tree row (`4m`).
    pub colony_tree_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Compact search box inside the collapsible Archive footer.
    pub archive_search_input(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(24.0),
        padding: pad(8.0, 8.0, 3.0, 3.0),
        radius: 5.0,
        font: Font::Sans,
        font_size: 11.5,
        colour: palette.ink_primary,
        background: palette.input_bg,
        border: Border { width: 1.0, colour: palette.input_border },
        shrink: 0.0,
    }

    /// Single quiet `<- Back to Inbox` return strip shown at the top of Chat when jumping from Inbox.
    pub back_to_inbox_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(30.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        background: palette.header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Quiet 1px neutral hairline `<- Back to Inbox` button (single return action only).
    pub back_to_inbox_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(22.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        radius: 5.0,
        background: palette.btn_bg,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `back_to_inbox_btn`.
    pub back_to_inbox_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Searchable `<Agent> ▾` switcher trigger filling the left side of the Chat header bar.
    pub agent_switcher_trigger(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(80.0),
        height: Length::Pixels(24.0),
        padding: pad(7.0, 6.0, 0.0, 0.0),
        radius: 5.0,
        background: palette.btn_bg,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        columns: vec![Track::Share(1.0)],
        align_items: Alignment::Center,
        justify_items: Alignment::Stretch,
    }

    /// Elevated searchable full-colony Agent tree switcher popover panel.
    pub agent_switcher_panel(theme: WorkbenchTheme): desk_popover_surface(theme) {
        width: Length::Pixels(264.0),
        padding: pad(4.0, 4.0, 4.0, 4.0),
        gap: gap(0.0, 1.0),
    }

    /// Scrollable list inside the Agent switcher popover.
    pub agent_switcher_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        max_height: Length::Pixels(240.0),
        colour: chrome(theme).scroll_thumb,
    }

    /// Quiet 1px neutral hairline text button (`Code`, `Keep`, `Restore`, `Open Stage`) in headers.
    pub hairline_text_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(22.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        radius: 5.0,
        background: if active { palette.accent_bg } else { palette.btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { palette.accent_border } else { palette.btn_border },
        },
        hover_border: Border {
            width: 1.0,
            colour: if active { palette.accent_border } else { palette.btn_hover_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `hairline_text_btn`.
    pub hairline_text_btn_label(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.0,
        colour: if active { palette.accent_ink } else { palette.ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Single-line collapsible file-path hierarchy trail (`Root › … › Parent › Current [ N children ▾ ]`).
    pub hierarchy_trail_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(26.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(2.0, 0.0),
        background: palette.sidebar_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Clickable ancestor or current segment in the hierarchy trail.
    pub hierarchy_crumb_btn(theme: WorkbenchTheme, current: bool) {
        height: Length::Pixels(20.0),
        padding: pad(4.0, 4.0, 0.0, 0.0),
        radius: 4.0,
        background: if current { chrome(theme).btn_bg } else { Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }

    /// Text label inside a hierarchy trail segment.
    pub hierarchy_crumb_text(theme: WorkbenchTheme, current: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.0,
        colour: if current { palette.ink_primary } else { palette.ink_secondary },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Clickable `›` or `…` popover trigger inside the hierarchy trail.
    pub hierarchy_sep_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(20.0),
        padding: pad(3.0, 3.0, 0.0, 0.0),
        radius: 4.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
        colour: chrome(theme).ink_muted,
    }

    /// Quiet `›` / `…` glyph text inside `hierarchy_sep_btn`.
    pub hierarchy_sep_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Always-visible compact Code Source strip beneath the Chat header/trail.
    pub code_source_strip(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(26.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        background: palette.sidebar_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Clickable source filename trigger inside `code_source_strip`.
    pub code_source_file_btn {
        height: Length::Pixels(20.0),
        padding: pad(2.0, 4.0, 0.0, 0.0),
        radius: 4.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }

    /// Monospace filename and inheritance state text inside `code_source_strip`.
    pub code_source_file_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_secondary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Quiet monospace inheritance status (`· Following main` / `· Local override`) inside `code_source_strip`.
    pub code_source_state_text(theme: WorkbenchTheme, overridden: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 10.5,
        colour: if overridden { palette.dot_working } else { palette.ink_muted },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Distinct message origin header row (`from <Agent>` or `on <Event>`) above a chat bubble.
    pub msg_source_row {
        width: Length::Share(1.0),
        gap: gap(5.0, 0.0),
        padding: pad(0.0, 0.0, 0.0, 3.0),
        align_items: Alignment::Center,
    }

    /// Quiet tinted origin badge for peer-agent mail (`from`) or subscribed triggers (`on`).
    pub msg_source_pill(theme: WorkbenchTheme, is_trigger: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(18.0),
        padding: pad(6.0, 6.0, 0.0, 0.0),
        radius: 4.0,
        background: if is_trigger { palette.banner_bg } else { palette.chip_bg },
        border: Border {
            width: 1.0,
            colour: if is_trigger { palette.banner_border } else { palette.chip_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Text inside `msg_source_pill`.
    pub msg_source_pill_text(theme: WorkbenchTheme, is_trigger: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 10.0,
        colour: if is_trigger { palette.banner_ink } else { palette.ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Row holding clickable inline typed `Patch` attachment chips inside a chat bubble.
    pub chat_patch_chips_row {
        width: Length::Share(1.0),
        padding: pad(0.0, 0.0, 4.0, 0.0),
        gap: gap(6.0, 4.0),
        wrap: true,
        align_items: Alignment::Center,
    }

    /// Clickable typed `Patch` chip button inside a chat message.
    pub chat_patch_chip_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(22.0),
        padding: pad(7.0, 7.0, 0.0, 0.0),
        radius: 5.0,
        background: palette.btn_bg,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `chat_patch_chip_btn`.
    pub chat_patch_chip_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Compact `/` direct-tool autocomplete tray docked above the composer input when typing `/`.
    pub slash_tool_tray(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        padding: pad(6.0, 6.0, 5.0, 5.0),
        gap: gap(0.0, 2.0),
        radius: 6.0,
        background: palette.popup_bg,
        border: Border { width: 1.0, colour: palette.popup_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Clickable tool suggestion row inside `slash_tool_tray`, highlighted when keyboard-selected.
    pub slash_tool_row(theme: WorkbenchTheme, selected: bool) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(26.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        radius: 4.0,
        background: if selected { palette.popup_selected } else { Colour::CLEAR },
        hover_background: if selected { palette.popup_selected } else { palette.popup_hover },
        press_background: palette.popup_selected,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// Crisp 2-choice Delete Project confirmation modal card using elevated popup tokens.
    pub delete_project_modal_card(theme: WorkbenchTheme): desk_modal_surface(theme) {
        width: Length::Pixels(380.0),
        max_width: Length::Share(0.90),
        padding: pad(16.0, 16.0, 16.0, 16.0),
        gap: gap(0.0, 12.0),
    }

    /// Heading inside `delete_project_modal_card`.
    pub delete_project_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }

    /// Explanation copy inside `delete_project_modal_card`.
    pub delete_project_body(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Action button cluster inside `delete_project_modal_card`.
    pub delete_project_actions {
        width: Length::Share(1.0),
        gap: gap(8.0, 6.0),
        wrap: true,
        align_items: Alignment::Center,
        justify_content: Distribute::End,
        shrink: 0.0,
    }

    /// Primary or neutral action button inside `delete_project_modal_card`.
    pub delete_project_action_btn(theme: WorkbenchTheme, primary: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(28.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        radius: 6.0,
        background: if primary { palette.popup_selected } else { Colour::CLEAR },
        hover_background: if primary { palette.popup_selected } else { palette.popup_hover },
        press_background: palette.popup_selected,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside `delete_project_action_btn`.
    pub delete_project_action_text(theme: WorkbenchTheme, primary: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 12.0,
        colour: if primary { palette.ink_primary } else { palette.ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Destructive action button (`Delete with contents`) inside `delete_project_modal_card`.
    pub delete_project_danger_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(28.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        radius: 6.0,
        background: Colour::CLEAR,
        hover_background: palette.popup_hover,
        press_background: palette.popup_selected,
        border: Border { width: 1.0, colour: palette.dot_danger },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Danger label (`dot_danger`) inside `delete_project_danger_btn`.
    pub delete_project_danger_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).dot_danger,
        text_flow: Flow::Unbroken,
    }

    /// Left title/inheritance column inside `CodeStage` header so action buttons stay cleanly right-aligned.
    pub code_stage_header_info {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(80.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
    }

    /// Right-aligned action button cluster inside `CodeStage` header.
    pub code_stage_header_actions {
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::End,
        shrink: 0.0,
    }

    /// Quiet read-only or local-override guidance banner above the `CodeStage` source card.
    pub code_stage_guidance_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 7.0, 7.0),
        gap: gap(8.0, 0.0),
        radius: 6.0,
        background: palette.drawer_card_bg,
        border: Border { width: 1.0, colour: palette.drawer_card_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Guidance text inside `code_stage_guidance_bar`.
    pub code_stage_guidance_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }

    /// Padded source card inside `CodeStage` so code never touches its card border.
    pub code_stage_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(14.0, 14.0, 12.0, 12.0),
        radius: 7.0,
        background: chrome(theme).code_bg,
        border: Border { width: 1.0, colour: chrome(theme).code_border },
        align_items: Alignment::Stretch,
    }

    /// Constrained archive-undo toast strip inside the Projects Sidebar that never overflows narrow widths.
    pub archive_undo_toast_row(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(8.0, 6.0, 6.0, 6.0),
        gap: gap(5.0, 0.0),
        background: palette.header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Ellipsizing status label inside `archive_undo_toast_row`.
    pub archive_undo_toast_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Monospace `/tool_name` label inside `slash_tool_row`.
    pub slash_tool_name(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Muted tool description inside `slash_tool_row`.
    pub slash_tool_desc(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Full-width Center Stage body container for `CodeStage` and `InboxStage`.
    pub colony_stage_body(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 12.0, 16.0),
        gap: gap(0.0, 10.0),
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Stretch,
    }

    /// Compact per-`(provider, model)` TTL row inside Settings -> Agents.
    pub settings_ttl_row(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(8.0, 6.0),
        radius: 6.0,
        background: palette.drawer_card_bg,
        border: Border { width: 1.0, colour: palette.drawer_card_border },
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Monospace `(provider · model)` identifier label inside `settings_ttl_row`.
    pub settings_ttl_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_primary,
        shrink: 1.0,
        min_width: Length::Pixels(120.0),
        text_flow: Flow::Ellipsis,
    }
}

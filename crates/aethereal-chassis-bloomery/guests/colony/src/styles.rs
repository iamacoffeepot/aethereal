//! Layout and surface styles for [`ColonyPanel`](crate::ColonyPanel), routing all colours through
//! [`aethereal_bloomery_desk_ui::styles::chrome`].

use aethereal_bloomery_desk_ui::styles::{WorkbenchTheme, chrome};
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Full-bleed root container filling the `child { ... }` slot allocated by `Desk`.
    pub panel_root(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        background: chrome(theme).sidebar_bg,
    }

    /// Top inspector header bar with agent title, metadata, and direct action buttons.
    pub panel_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 10.0, 10.0),
        gap: gap(8.0, 0.0),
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

    /// Single-pixel vertical hairline divider separating the roster rail from the detail inspector.
    pub hairline_v(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Share(1.0),
        background: chrome(theme).sidebar_rim,
        shrink: 0.0,
    }

    /// Flexible spacer pushing trailing actions to the right edge.
    pub flex_spacer {
        grow: 1.0,
        shrink: 1.0,
    }

    /// Main split body row holding the Colony Roster rail and the Agent Inspector pane.
    pub body_split {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }

    /// Left Colony Roster rail showing live colony hierarchy, filters, and branch/build footer.
    pub roster_rail(theme: WorkbenchTheme) {
        width: Length::Pixels(256.0),
        height: Length::Share(1.0),
        background: chrome(theme).sidebar_bg,
        shrink: 0.0,
    }

    /// Filter pill row inside the Colony Roster rail.
    pub filter_row {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 8.0, 6.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Quiet filter pill button (`All`, `Active`, `Needs You`, `Paused`).
    pub filter_pill(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(24.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        radius: 5.0,
        background: if active { chrome(theme).card_bg } else { Colour::CLEAR },
        hover_background: chrome(theme).btn_bg,
        press_background: chrome(theme).card_bg,
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).card_border } else { Colour::CLEAR },
        },
        shrink: 0.0,
    }

    /// Filter pill label text.
    pub filter_pill_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 11.0,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
    }

    /// Wrapper holding the search input and overlaid placeholder.
    pub search_wrap {
        width: Length::Share(1.0),
        height: Length::Pixels(36.0),
        padding: pad(10.0, 10.0, 0.0, 8.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Inner stack sizing the search field cleanly inside `search_wrap`.
    pub search_inner {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        align_items: Alignment::Center,
    }

    /// Search text input inside the Colony Roster rail.
    pub search_input(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        padding: pad(8.0, 8.0, 3.0, 3.0),
        radius: 6.0,
        background: chrome(theme).card_bg,
        colour: chrome(theme).ink_primary,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        font_size: 12.0,
    }

    /// Muted placeholder overlay inside the search input.
    pub search_placeholder(theme: WorkbenchTheme) {
        font_size: 12.0,
        padding: pad(9.0, 8.0, 0.0, 0.0),
        colour: chrome(theme).text_placeholder,
        text_flow: Flow::Unbroken,
    }

    /// Scrollable list of colony agents inside the left roster rail.
    pub roster_scroll {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(0.0),
        padding: pad(8.0, 8.0, 4.0, 8.0),
        gap: gap(3.0, 0.0),
    }

    /// Vertical list wrapper for repeated items.
    pub item_list {
        width: Length::Share(1.0),
        gap: gap(4.0, 0.0),
    }

    /// Clickable borderless list row for one colony agent.
    pub roster_row(theme: WorkbenchTheme, selected: bool, indent_pixels: f32) {
        width: Length::Share(1.0),
        padding: pad(8.0 + indent_pixels, 8.0, 6.0, 6.0),
        gap: gap(2.0, 0.0),
        radius: 6.0,
        background: if selected { chrome(theme).card_bg } else { Colour::CLEAR },
        hover_background: chrome(theme).btn_bg,
        press_background: chrome(theme).card_bg,
    }

    /// Top horizontal row inside a roster item (dot + title + status).
    pub row_line {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Small coloured lifecycle status dot.
    pub status_dot(colour: Colour) {
        width: Length::Pixels(7.0),
        height: Length::Pixels(7.0),
        radius: 4.0,
        background: colour,
        shrink: 0.0,
    }

    /// Roster agent title text.
    pub roster_title(theme: WorkbenchTheme, selected: bool) {
        font: Font::Sans,
        font_size: 12.5,
        colour: if selected { chrome(theme).ink_primary } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Compact muted metadata label.
    pub muted_meta(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
    }

    /// Compact monospace badge label.
    pub mono_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Footer inside the roster rail displaying direct `BranchView` and `BuildView` status.
    pub status_footer(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(4.0, 0.0),
        background: chrome(theme).header_bg,
        shrink: 0.0,
    }

    /// Right-hand Agent Inspector column.
    pub detail_pane {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Share(1.0),
    }

    /// Title and subtitle stack inside the header bar.
    pub title_stack {
        gap: gap(2.0, 0.0),
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }

    /// Primary panel title text.
    pub header_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Action button strip in the top header.
    pub action_row {
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Inline text action button with a quiet 1px neutral hairline outline.
    pub hairline_btn(theme: WorkbenchTheme, enabled: bool) {
        height: Length::Pixels(26.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        radius: 5.0,
        background: Colour::CLEAR,
        hover_background: if enabled { chrome(theme).btn_bg } else { Colour::CLEAR },
        press_background: if enabled { chrome(theme).card_bg } else { Colour::CLEAR },
        border: Border {
            width: 1.0,
            colour: if enabled { chrome(theme).card_border } else { chrome(theme).sidebar_rim },
        },
        shrink: 0.0,
    }

    /// Text label inside a quiet 1px hairline action button.
    pub hairline_btn_text(theme: WorkbenchTheme, enabled: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if enabled { chrome(theme).ink_primary } else { chrome(theme).disabled_ink },
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }

    /// Code source and offered `/` tools strip above the agent timeline.
    pub info_strip(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 8.0, 8.0),
        gap: gap(6.0, 0.0),
        background: chrome(theme).header_bg,
        shrink: 0.0,
    }

    /// Horizontal row of offered `/` tool chips.
    pub tool_chips_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Compact non-interactive chip showing one offered `/` tool.
    pub tool_chip(theme: WorkbenchTheme) {
        padding: pad(7.0, 7.0, 2.0, 2.0),
        radius: 4.0,
        background: chrome(theme).card_bg,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        shrink: 0.0,
    }

    /// Scrollable full-width append-only transcript container.
    pub timeline_scroll {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 12.0, 12.0),
        gap: gap(8.0, 0.0),
    }

    /// One timeline entry card inside the Colony Agent Inspector.
    pub agent_timeline_card(theme: WorkbenchTheme, is_divider: bool) {
        width: Length::Share(1.0),
        padding: if is_divider { pad(10.0, 10.0, 5.0, 5.0) } else { pad(12.0, 12.0, 8.0, 8.0) },
        gap: gap(3.0, 0.0),
        radius: 6.0,
        background: if is_divider { chrome(theme).tool_group_bg } else { chrome(theme).card_bg },
        border: Border { width: 1.0, colour: chrome(theme).card_border },
    }

    /// Role/kind badge text inside a timeline entry card.
    pub agent_timeline_kind(theme: WorkbenchTheme, is_error: bool) {
        font: Font::Mono,
        font_size: 10.0,
        colour: if is_error { chrome(theme).dot_danger } else { chrome(theme).ink_muted },
    }

    /// Body prose inside a timeline entry card.
    pub agent_timeline_body(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.5,
        colour: chrome(theme).ink_primary,
    }
}

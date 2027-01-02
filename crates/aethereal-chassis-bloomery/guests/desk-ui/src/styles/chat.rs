//! Chat thread viewport, bubbles, tool call groups, thinking spinner, and queued message rows.

use super::theme::{
    ASIDE_INDENT_PIXELS, CHEVRON_SIDE, MINI_STAMP, THINKING_BUBBLE, THINKING_STAMP, VOID_CARD_WIDTH_PIXELS,
    WorkbenchTheme, chrome, tool_status_colour,
};
use crate::code::CODE_BLOCK_MAX_HEIGHT_PIXELS;
use crate::tool_group::{PillTone, ToolStatus};
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Align, Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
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
    /// Bottom-anchored borderless scroll container for the unified New agent / empty chat screen above the composer.
    pub empty_state_wrap(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 0.0,
        shrink: 1.0,
        basis: Length::Auto,
        min_height: Length::Pixels(0.0),
        max_height: Length::Share(1.0),
        padding: pad(16.0, 16.0, 16.0, 16.0),
        gap: gap(0.0, 16.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }
    /// Header row holding the 26px Hanko blossom and `"New agent"` title + subtitle.
    pub new_agent_header_row {
        width: Length::Share(1.0),
        gap: gap(10.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Stacked title and subtitle column beside the Hanko seal (also used alone for existing 0-message agents).
    pub new_agent_header_col {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
    }
    /// Primary title (`"New agent"` or active agent name) on the empty chat screen.
    pub new_agent_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 15.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }
    /// Subtitle (`"in {project} · works on its own branch"` or branch line) beneath `new_agent_title`.
    pub new_agent_subtitle(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }
    /// Section container for `"Start as"` and `"Continue"` lists on the unified New agent screen.
    pub new_agent_section {
        width: Length::Share(1.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Quiet sentence-case caption (`"Start as"`, `"Continue"`) above each empty-chat list.
    pub new_agent_section_caption(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        padding: pad(8.0, 8.0, 0.0, 2.0),
        text_flow: Flow::Unbroken,
    }
    /// Borderless 32px archetype selection row (`row_selected` / `row_selected_hover` / `row_hover`).
    pub new_agent_archetype_row(theme: WorkbenchTheme, selected: bool) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(32.0),
        radius: 5.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(8.0, 0.0),
        background: if selected { palette.row_selected } else { Colour::CLEAR },
        hover_background: if selected { palette.row_selected_hover } else { palette.row_hover },
        press_background: if selected { palette.row_selected_hover } else { palette.row_hover },
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Archetype display name inside `new_agent_archetype_row` (Sans 12 `ink_primary`).
    pub new_agent_archetype_name(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Ellipsized archetype description inside `new_agent_archetype_row` (Sans 11 `ink_muted`).
    pub new_agent_archetype_desc(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Borderless 28px recent-agent shortcut row inside `"Continue"` (`row_hover`).
    pub new_agent_continue_row(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        radius: 5.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        background: Colour::CLEAR,
        hover_background: palette.row_hover,
        press_background: palette.row_selected,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Agent title inside `new_agent_continue_row`.
    pub new_agent_continue_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Quiet status label on the trailing edge of `new_agent_continue_row`.
    pub new_agent_continue_status(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Virtualized vertical scroll column sized to its bubbles (anchored at the bottom of `chat_zone`
    /// so messages fill upward from the composer) and bounded by `chat_zone` on docked stages or
    /// `void_max_height_pixels` above the floating card on Void.
    pub chat_scroll(theme: WorkbenchTheme, is_void: bool, sidebar_width_pixels: f32, void_max_height_pixels: f32) {
        width: if is_void {
            Length::Pixels(VOID_CARD_WIDTH_PIXELS)
        } else {
            Length::Pixels((sidebar_width_pixels - 6.0).max(240.0))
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
    /// Clickable header button folding or unfolding a scannable 2-line activity bubble.
    pub tool_header {
        width: Length::Share(1.0),
        min_height: Length::Pixels(26.0),
        radius: 8.0,
        padding: pad(8.0, 9.0, 6.0, 6.0),
    }
    /// Vertical 2-line stack inside `tool_header` (Line 1 headline + Line 2 wrapping pill trail).
    pub tool_header_stack {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 5.0),
        align_items: Alignment::Stretch,
    }
    /// Inner Line-1 row of a tool group header (chevron + status dot + headline + optional outcome pill).
    pub tool_header_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }
    /// 7px semantic status indicator dot leading a scannable activity headline.
    pub tool_status_dot(tone: PillTone, theme: WorkbenchTheme) {
        width: Length::Pixels(7.0),
        height: Length::Pixels(7.0),
        radius: 3.5,
        background: pill_indicator_colour(tone, theme),
        shrink: 0.0,
    }
    /// Chevron icon leading a tool group header or dropdown trigger.
    pub tool_chevron(colour: Colour) {
        width: Length::Pixels(CHEVRON_SIDE),
        height: Length::Pixels(CHEVRON_SIDE),
        colour: colour,
        shrink: 0.0,
    }
    /// Concise Line-1 headline of a collapsible activity group.
    pub tool_header_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Compact semantic outcome/duration badge trailing Line 1 of an activity header.
    pub tool_outcome_pill(tone: PillTone, theme: WorkbenchTheme) {
        radius: 4.0,
        padding: pad(5.0, 5.0, 1.5, 1.5),
        background: pill_bg_colour(tone, theme),
        border: Border { width: 1.0, colour: pill_border_colour(tone, theme) },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Label inside `tool_outcome_pill`.
    pub tool_outcome_text(tone: PillTone, theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: pill_ink_colour(tone, theme),
        text_flow: Flow::Unbroken,
    }
    /// Wrapping Line-2 inline trail of coalesced phase pills, always visible even when collapsed.
    pub tool_pill_trail {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(16.0, 0.0, 0.0, 0.0),
        gap: gap(4.0, 4.0),
        wrap: true,
        align_items: Alignment::Center,
    }
    /// One `[→] [pill]` pair inside `tool_pill_trail`.
    pub tool_pill_item {
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Quiet arrow separator between consecutive phase pills.
    pub tool_pill_arrow(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// One coalesced phase pill (`Read 3 files`, `Build #13 err → fixed`, `Queued patch`).
    pub tool_pill(tone: PillTone, theme: WorkbenchTheme) {
        radius: 4.0,
        padding: pad(5.0, 5.0, 1.5, 1.5),
        background: pill_bg_colour(tone, theme),
        border: Border { width: 1.0, colour: pill_border_colour(tone, theme) },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Label inside `tool_pill`.
    pub tool_pill_text(tone: PillTone, theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: pill_ink_colour(tone, theme),
        text_flow: Flow::Unbroken,
    }
    /// Vertical container interleaving normal Markdown blocks and collapsible oversized code cards inside a bubble.
    pub md_bubble_segments {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 5.0),
        align_items: Alignment::Stretch,
    }
    /// Collapsible card wrapping an oversized fenced code or JSON block (`>20` lines or `>2,048` bytes).
    pub code_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: 7.0,
        background: chrome(theme).code_bg,
        border: Border { width: 1.0, colour: chrome(theme).code_border },
        align_items: Alignment::Stretch,
    }
    /// Compact top header bar of an oversized code card (`[▸ LANG stats] [Expand] [Copy]`).
    pub code_card_header {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(4.0, 4.0, 3.0, 3.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Borderless quiet toggle button holding the chevron, language pill, and line/byte stats.
    pub code_card_toggle {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(24.0),
        radius: 5.0,
        padding: pad(5.0, 5.0, 3.0, 3.0),
    }
    /// Inner row of `code_card_toggle`.
    pub code_card_toggle_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Restrained monospaced 1px outline chip (`JSON`, `RUST`, `CODE`) inside an oversized code header.
    pub code_lang_pill(theme: WorkbenchTheme) {
        radius: 4.0,
        padding: pad(5.0, 5.0, 1.0, 1.0),
        background: Colour::CLEAR,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Language label inside `code_lang_pill`.
    pub code_lang_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Compact line and byte count readout inside an oversized code header.
    pub code_stats_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Quiet 1px neutral hairline action button (`Expand`/`Collapse` and `Copy`) inside an oversized code header.
    pub code_action_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        min_width: Length::Pixels(24.0),
        min_height: Length::Pixels(22.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 2.0, 2.0),
        background: palette.btn_bg,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.ink_muted },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `code_action_btn`.
    pub code_action_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// 1px divider separating an expanded code header from its capped scrollable body.
    pub code_card_divider(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
        background: chrome(theme).code_border,
    }
    /// Capped `220px` vertical windowed `Scroll` container for an expanded oversized code block.
    pub code_card_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(CODE_BLOCK_MAX_HEIGHT_PIXELS),
        max_height: Length::Pixels(CODE_BLOCK_MAX_HEIGHT_PIXELS),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        gap: gap(0.0, 1.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }
    /// Monospace line rendered inside an expanded oversized code block's windowed scroll viewport.
    pub code_card_line(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::BreakWord,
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
    /// Interactive hit wrapper around `time_label` ensuring >= 18px hit height for the timestamp tooltip.
    pub time_label_hit {
        min_height: Length::Pixels(18.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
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
        text_flow: Flow::BreakWord,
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
}

/// Resolves the background fill for an activity pill or outcome badge of `tone` on `theme`.
fn pill_bg_colour(tone: PillTone, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match tone {
        PillTone::Neutral => palette.chip_bg,
        PillTone::Active => palette.diff_hunk_bg,
        PillTone::Success => palette.diff_add_bg,
        PillTone::Warning => palette.banner_bg,
        PillTone::Danger => palette.diff_del_bg,
    }
}

/// Resolves the subtle border colour for an activity pill or outcome badge of `tone` on `theme`.
fn pill_border_colour(tone: PillTone, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match tone {
        PillTone::Neutral => palette.chip_border,
        PillTone::Active => Colour { alpha: 0.50, ..palette.accent_border },
        PillTone::Success => Colour { alpha: 0.45, ..palette.dot_ready },
        PillTone::Warning => Colour { alpha: 0.55, ..palette.banner_border },
        PillTone::Danger => Colour { alpha: 0.45, ..palette.dot_danger },
    }
}

/// Resolves the high-contrast text colour for an activity pill or outcome badge of `tone` on `theme`.
fn pill_ink_colour(tone: PillTone, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match tone {
        PillTone::Neutral => palette.ink_secondary,
        PillTone::Active => palette.diff_hunk_ink,
        PillTone::Success => palette.diff_add_ink,
        PillTone::Warning => palette.banner_ink,
        PillTone::Danger => palette.diff_del_ink,
    }
}

/// Resolves the 7px header status dot colour for an activity burst of `tone` on `theme`.
pub fn pill_indicator_colour(tone: PillTone, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match tone {
        PillTone::Neutral => palette.ink_muted,
        PillTone::Active => palette.dot_active,
        PillTone::Success => palette.dot_ready,
        PillTone::Warning => palette.dot_working,
        PillTone::Danger => palette.dot_danger,
    }
}

//! Restrained Studio v5 styles for Bloomery's multi-agent header bar, switcher popover, inline rename,
//! degraded-connection banner, sidebar agent tree, Main-chat active-agent cards, and full-stage `StageLens::Agent`.

use super::theme::{STAGE_LENS_STRIP_HEIGHT_PIXELS, WorkbenchTheme, chrome, desk_popover_surface};
use aethereal_lattice::styles::{gap, pad};
use aethereal_math::Vec2;
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Compact top header bar inside the right chat dock holding `[● Main ▾]`, chips, and quiet actions.
    pub agent_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        height: px(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        padding: xy(10.0, 4.0),
        gap: xy(4.0, 4.0),
        align_items: Alignment::Center,
        background: palette.header_bg,
    }

    /// Borderless switcher trigger (`[● Main ▾]`) that fills cleanly on hover.
    pub agent_switcher_btn(theme: WorkbenchTheme, open: bool) {
        let palette = chrome(theme);
        let fill_bg = if open {
            palette.btn_bg
        } else {
            Colour::CLEAR
        };
        height: 24,
        padding: xy(8.0, 0.0),
        gap: xy(0.0, 6.0),
        align_items: Alignment::Center,
        radius: 5,
        background: fill_bg,
    }

    /// Active agent title inside the switcher trigger.
    pub agent_switcher_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12,
        colour: chrome(theme).ink_primary,
        max_width: 180,
        shrink: 1,
        min_width: 0,
        text_flow: Flow::Ellipsis,
    }

    /// Quiet 1px neutral hairline icon/text control inside the agent bar (`+`, history, pop-out).
    pub agent_bar_icon_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        width: 24,
        height: 24,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        radius: 5,
        background: if active { palette.accent_bg } else { palette.btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { palette.accent_border } else { palette.btn_border },
        },
        hover_border: Border {
            width: 1.0,
            colour: if active { palette.accent_border } else { palette.btn_hover_border },
        },
        shrink: 0.0,
    }

    /// Label for text-glyph controls (`+`, `⋯`, `⤢`, `📌`) inside the agent bar.
    pub agent_bar_icon_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        let ink = if active {
            palette.accent_ink
        } else {
            palette.ink_secondary
        };
        font: Font::Sans,
        font_size: 12,
        colour: ink,
    }

    /// Compact muted status chip inside the agent bar (`Behind main`, `→ Review #N`).
    pub agent_meta_chip(theme: WorkbenchTheme, actionable: bool) {
        let palette = chrome(theme);
        let chip_bg = if actionable {
            palette.accent_bg
        } else {
            palette.btn_bg
        };
        height: 20,
        padding: xy(6.0, 0.0),
        align_items: Alignment::Center,
        radius: 4,
        background: chip_bg,
    }
}

/// Text inside a compact agent bar chip.
#[must_use]
pub fn agent_meta_chip_text(theme: WorkbenchTheme, actionable: bool) -> Style {
    let palette = chrome(theme);
    Style {
        font: Font::Sans,
        font_size: 10.0,
        colour: if actionable {
            palette.accent_ink
        } else {
            palette.ink_muted
        },
        ..Style::default()
    }
}

/// Inline dropdown panel below the agent bar and sidebar actions (constrained `<= 230px` so sidebar menus never overhang).
#[must_use]
pub fn agent_dropdown_panel(theme: WorkbenchTheme) -> Style {
    Style {
        width: Length::Pixels(224.0),
        padding: pad(6.0, 6.0, 6.0, 6.0),
        gap: gap(0.0, 2.0),
        ..desk_popover_surface(theme)
    }
}

/// Clickable row inside the agent switcher dropdown or `⋯` overflow menu.
#[must_use]
pub fn agent_dropdown_row(theme: WorkbenchTheme, active: bool) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(0.0, 6.0),
        align_items: Alignment::Center,
        radius: 5.0,
        background: if active {
            palette.btn_bg
        } else {
            Colour::CLEAR
        },
        ..Style::default()
    }
}

/// Primary label inside a dropdown row.
#[must_use]
pub fn agent_dropdown_label(theme: WorkbenchTheme, active: bool) -> Style {
    let palette = chrome(theme);
    Style {
        font: Font::Sans,
        font_size: 12.0,
        colour: if active {
            palette.ink_primary
        } else {
            palette.ink_secondary
        },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
        ..Style::default()
    }
}

/// Quiet secondary metadata (scope, patch count, bucket) inside a dropdown row.
#[must_use]
pub fn agent_dropdown_meta(theme: WorkbenchTheme) -> Style {
    Style { font: Font::Mono, font_size: 10.0, colour: chrome(theme).ink_muted, ..Style::default() }
}

/// Inline rename strip shown beneath the agent bar while editing an agent's title.
#[must_use]
pub fn agent_rename_bar(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 6.0, 6.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        background: palette.card_bg,
        ..Style::default()
    }
}

/// Text input for inline agent rename.
#[must_use]
pub fn agent_rename_input(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        grow: 1.0,
        height: Length::Pixels(24.0),
        padding: pad(8.0, 8.0, 3.0, 3.0),
        radius: 4.0,
        font: Font::Sans,
        font_size: 12.0,
        colour: palette.ink_primary,
        background: palette.input_bg,
        border: Border { width: 1.0, colour: palette.input_border },
        ..Style::default()
    }
}

/// Outer padding wrapper giving the inline agent notice banner breathing room inside the Chat pane.
#[must_use]
pub fn agent_notice_banner_wrap() -> Style {
    Style {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 8.0, 2.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Calm non-blocking banner shown at the top of chat when an agent is Hibernated, Detached, Unavailable, or `AuthRequired`.
#[must_use]
pub fn agent_notice_banner(theme: WorkbenchTheme, severe: bool) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 7.0, 7.0),
        gap: gap(10.0, 0.0),
        radius: 7.0,
        align_items: Alignment::Center,
        justify_content: Distribute::SpaceBetween,
        background: if severe {
            palette.alert_bg
        } else {
            palette.tool_group_bg
        },
        border: Border {
            width: 1.0,
            colour: if severe {
                palette.alert_border
            } else {
                palette.card_border
            },
        },
        shrink: 0.0,
        ..Style::default()
    }
}

/// Wrapping copy inside the degraded connection banner or read-only footer.
#[must_use]
pub fn agent_notice_text(theme: WorkbenchTheme, severe: bool) -> Style {
    let palette = chrome(theme);
    Style {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 11.5,
        colour: if severe {
            palette.alert_ink
        } else {
            palette.ink_secondary
        },
        text_flow: Flow::Wraps,
        ..Style::default()
    }
}

/// Compact 1px hairline action button for inline rename `Save`, read-only footer actions, and `Open in Dock`.
#[must_use]
pub fn agent_notice_action_btn(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        height: Length::Pixels(24.0),
        padding: pad(9.0, 9.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        radius: 5.0,
        background: palette.btn_bg,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Some(Border { width: 1.0, colour: palette.btn_hover_border }),
        shrink: 0.0,
        ..Style::default()
    }
}

/// Non-shrinking recovery hairline button (`Continue` / `Retry`) inside [`agent_notice_banner`].
#[must_use]
pub fn agent_notice_banner_btn(theme: WorkbenchTheme, severe: bool) -> Style {
    let palette = chrome(theme);
    Style {
        height: Length::Pixels(24.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        radius: 5.0,
        background: if severe {
            palette.alert_btn_bg
        } else {
            palette.btn_bg
        },
        border: Border {
            width: 1.0,
            colour: if severe {
                palette.alert_btn_border
            } else {
                palette.btn_border
            },
        },
        hover_border: Some(Border {
            width: 1.0,
            colour: if severe {
                palette.alert_ink
            } else {
                palette.btn_hover_border
            },
        }),
        shrink: 0.0,
        ..Style::default()
    }
}

/// Non-clipping label inside [`agent_notice_banner_btn`] and [`agent_notice_action_btn`].
#[must_use]
pub fn agent_notice_action_text(theme: WorkbenchTheme, severe: bool) -> Style {
    let palette = chrome(theme);
    Style {
        font: Font::Sans,
        font_size: 11.5,
        colour: if severe {
            palette.alert_ink
        } else {
            palette.ink_primary
        },
        text_flow: Flow::Unbroken,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Compact strip above the Main composer showing live clickable background agent cards.
#[must_use]
pub fn active_agents_strip(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 6.0, 6.0),
        gap: gap(4.0, 0.0),
        background: palette.sidebar_bg,
        ..Style::default()
    }
}

/// Single clickable background agent card inside Main's chat dock.
#[must_use]
pub fn active_agent_card(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        gap: gap(2.0, 6.0),
        align_items: Alignment::Center,
        radius: 6.0,
        background: palette.card_bg,
        border: Border { width: 1.0, colour: palette.card_border },
        ..Style::default()
    }
}

/// Title of a compact clickable agent card in Main.
#[must_use]
pub fn active_agent_card_title(theme: WorkbenchTheme) -> Style {
    Style {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
        ..Style::default()
    }
}

/// Live step / status subtitle inside a compact clickable agent card in Main.
#[must_use]
pub fn active_agent_card_meta(theme: WorkbenchTheme) -> Style {
    Style {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_muted,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
        ..Style::default()
    }
}

/// Quiet uppercase section label inside the left sidebar (`AGENTS`, `RECENT`).
#[must_use]
pub fn sidebar_section_label(theme: WorkbenchTheme) -> Style {
    Style {
        padding: pad(10.0, 10.0, 8.0, 8.0),
        font: Font::Sans,
        font_size: 10.0,
        colour: chrome(theme).ink_muted,
        ..Style::default()
    }
}

/// Full-stage `StageLens::Agent` container overlaid cleanly on the stage well.
#[must_use]
pub fn agent_stage_shell(theme: WorkbenchTheme, left: f32, width: f32, height: f32) -> Style {
    let palette = chrome(theme);
    Style {
        margin: Edges {
            left: Length::Pixels(left),
            top: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS),
            right: Length::Pixels(0.0),
            bottom: Length::Pixels(0.0),
        },
        width: Length::Pixels(width),
        height: Length::Pixels(height),
        background: palette.sidebar_bg,
        ..Style::default()
    }
}

/// Header strip inside the full-stage `StageLens::Agent` canvas.
#[must_use]
pub fn agent_stage_header(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 10.0, 10.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        background: palette.header_bg,
        ..Style::default()
    }
}

/// Scrollable full-width append-only transcript container for `StageLens::Agent`.
#[must_use]
pub fn agent_stage_scroll() -> Style {
    Style {
        width: Length::Share(1.0),
        grow: 1.0,
        padding: pad(18.0, 18.0, 12.0, 12.0),
        gap: gap(8.0, 0.0),
        ..Style::default()
    }
}

/// One timeline entry card inside the full-stage `StageLens::Agent` view.
#[must_use]
pub fn agent_timeline_card(theme: WorkbenchTheme, is_divider: bool) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: if is_divider {
            pad(10.0, 10.0, 5.0, 5.0)
        } else {
            pad(12.0, 12.0, 8.0, 8.0)
        },
        gap: gap(3.0, 0.0),
        radius: 6.0,
        background: if is_divider {
            palette.tool_group_bg
        } else {
            palette.card_bg
        },
        border: Border { width: 1.0, colour: palette.card_border },
        ..Style::default()
    }
}

/// Role/kind badge text inside a `StageLens::Agent` timeline entry.
#[must_use]
pub fn agent_timeline_kind(theme: WorkbenchTheme, is_error: bool) -> Style {
    let palette = chrome(theme);
    Style {
        font: Font::Mono,
        font_size: 10.0,
        colour: if is_error {
            palette.dot_danger
        } else {
            palette.ink_muted
        },
        ..Style::default()
    }
}

/// Body text inside a `StageLens::Agent` timeline entry.
#[must_use]
pub fn agent_timeline_body(theme: WorkbenchTheme) -> Style {
    Style { font: Font::Sans, font_size: 12.5, colour: chrome(theme).ink_primary, ..Style::default() }
}

/// Horizontal filter and search toolbar inside full-stage `StageLens::History`.
#[must_use]
pub fn history_toolbar_row(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 10.0, 10.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        background: palette.header_bg,
        ..Style::default()
    }
}

/// Filter pill button (`All`, `Recent`, `Archived`) inside `StageLens::History`.
#[must_use]
pub fn history_filter_pill(theme: WorkbenchTheme, active: bool) -> Style {
    let palette = chrome(theme);
    Style {
        height: Length::Pixels(24.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        background: if active {
            palette.card_bg
        } else {
            Colour::CLEAR
        },
        radius: 6.0,
        ..Style::default()
    }
}

/// Search input box inside `StageLens::History`.
#[must_use]
pub fn history_search_input(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        padding: pad(8.0, 8.0, 3.0, 3.0),
        background: palette.card_bg,
        colour: palette.ink_primary,
        font_size: 12.0,
        radius: 6.0,
        ..Style::default()
    }
}

/// Row card for one agent inside full-stage `StageLens::History`.
#[must_use]
pub fn history_agent_row_card(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(4.0, 0.0),
        background: palette.card_bg,
        radius: 8.0,
        ..Style::default()
    }
}

/// Subtle queued-config caption shown in the composer footer when a switch waits for turn settle.
#[must_use]
pub fn pending_config_badge_text(theme: WorkbenchTheme) -> Style {
    Style { font_size: 10.5, colour: chrome(theme).ink_muted, ..Style::default() }
}

/// Inset wrapper for the left sidebar `AGENTS` and `Agent History` sections so rows align with Projects.
#[must_use]
pub fn sidebar_agents_wrap() -> Style {
    Style {
        width: Length::Share(1.0),
        padding: pad(6.0, 6.0, 4.0, 4.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
        ..Style::default()
    }
}

/// Stack wrapper around `history_search_input` allowing an overlaid placeholder when empty.
#[must_use]
pub fn history_search_wrap() -> Style {
    Style {
        width: Length::Pixels(240.0),
        height: Length::Pixels(28.0),
        align_items: Alignment::Center,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Muted placeholder text inside `history_search_wrap`.
#[must_use]
pub fn history_search_placeholder(theme: WorkbenchTheme) -> Style {
    Style {
        font_size: 12.0,
        padding: pad(9.0, 8.0, 0.0, 0.0),
        colour: chrome(theme).text_placeholder,
        text_flow: Flow::Unbroken,
        ..Style::default()
    }
}

/// Non-wrapping label for pill action buttons (`Open in Dock`, `Continue`, `Retry`).
#[must_use]
pub fn agent_action_btn_text(theme: WorkbenchTheme) -> Style {
    Style {
        font_size: 11.5,
        colour: chrome(theme).accent_ink,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Horizontal pure Agent Tab Bar row at the top of the Chat pane.
#[must_use]
pub fn agent_tabs_row() -> Style {
    Style {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        ..Style::default()
    }
}

/// Single open agent tab pill inside the pure Agent Tab Bar.
#[must_use]
pub fn agent_tab_shell(theme: WorkbenchTheme, active: bool) -> Style {
    let palette = chrome(theme);
    Style {
        height: Length::Pixels(24.0),
        padding: pad(6.0, 5.0, 0.0, 0.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        radius: 5.0,
        shrink: 1.0,
        min_width: Length::Pixels(48.0),
        max_width: Length::Pixels(156.0),
        background: if active {
            palette.btn_bg
        } else {
            Colour::CLEAR
        },
        ..Style::default()
    }
}

/// Select button covering the dot and title inside one agent tab pill.
#[must_use]
pub fn agent_tab_select_btn() -> Style {
    Style {
        height: Length::Pixels(22.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
        hover_background: Some(Colour::CLEAR),
        press_background: Some(Colour::CLEAR),
        radius: 5.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        ..Style::default()
    }
}

/// Ellipsized title text inside an agent tab pill.
#[must_use]
pub fn agent_tab_title(theme: WorkbenchTheme, active: bool) -> Style {
    let palette = chrome(theme);
    Style {
        font: Font::Sans,
        font_size: 11.5,
        colour: if active {
            palette.ink_primary
        } else {
            palette.ink_secondary
        },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        max_width: Length::Pixels(96.0),
        text_flow: Flow::Ellipsis,
        ..Style::default()
    }
}

/// Compact inline `⋯` or `×` icon button inside an agent tab pill (`22x22px` hit target).
#[must_use]
pub fn agent_tab_inline_btn() -> Style {
    Style {
        width: Length::Pixels(22.0),
        height: Length::Pixels(22.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        radius: 4.0,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Non-interactive branch header row at the top of an agent context menu (`⎇ branch`).
#[must_use]
pub fn agent_context_branch_header(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 4.0, 5.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        background: Colour::CLEAR,
        colour: palette.ink_muted,
        ..Style::default()
    }
}

/// Branch name text inside `agent_context_branch_header`.
#[must_use]
pub fn agent_context_branch_text(theme: WorkbenchTheme) -> Style {
    Style {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
        ..Style::default()
    }
}

/// Lightweight History popover panel anchored beneath the `⏱` button inside Chat with clean right window inset.
#[must_use]
pub fn agent_history_popover_panel(theme: WorkbenchTheme) -> Style {
    Style {
        width: Length::Pixels(272.0),
        padding: pad(8.0, 8.0, 8.0, 8.0),
        gap: gap(0.0, 6.0),
        translate: Vec2::new(-8.0, 0.0),
        ..desk_popover_surface(theme)
    }
}

/// Bounded scroll list of past agents inside the `⏱` History popover.
#[must_use]
pub fn agent_history_popover_scroll(theme: WorkbenchTheme) -> Style {
    Style {
        width: Length::Share(1.0),
        max_height: Length::Pixels(220.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
        ..Style::default()
    }
}

/// Quiet read-only footer replacing the composer when viewing an archived or disconnected chat inline.
#[must_use]
pub fn agent_readonly_footer(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        background: palette.card_bg,
        border: Border { width: 1.0, colour: palette.sidebar_rim },
        radius: 8.0,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Unified Right Panel header strip (`[ Chat ]  [ Queue (N) ]  [ Files ]`).
#[must_use]
pub fn right_panel_header(theme: WorkbenchTheme) -> Style {
    let palette = chrome(theme);
    Style {
        width: Length::Share(1.0),
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        background: palette.header_bg,
        shrink: 0.0,
        ..Style::default()
    }
}

/// Body container for one active tab (`Chat`, `Queue`, or `Files`) inside the unified Right Panel.
#[must_use]
pub fn right_panel_tab_body() -> Style {
    Style {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
        ..Style::default()
    }
}

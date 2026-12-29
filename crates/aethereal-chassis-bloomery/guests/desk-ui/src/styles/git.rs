//! Restrained styles for Desk's per-project `GIT REMOTE` section inside the Files drawer (ADR-0068).

use super::theme::{WorkbenchTheme, chrome};
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Quiet per-branch Git remote section container inside the Files scroll area.
    pub git_remote_section {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(0.0, 0.0, 2.0, 10.0),
        gap: gap(0.0, 6.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Header row pairing `GIT REMOTE`, link policy badge, spacer, and borderless `Configure` toggle.
    pub git_remote_header_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Subtle monospace badge showing the configured `GitLinkPolicy` (`Refuse` / `Materialize` / `Skip`).
    pub git_policy_badge(theme: WorkbenchTheme) {
        height: Length::Pixels(18.0),
        padding: pad(6.0, 6.0, 0.0, 0.0),
        radius: 4.0,
        background: chrome(theme).chip_bg,
        border: Border { width: 1.0, colour: chrome(theme).chip_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Text inside [`git_policy_badge`].
    pub git_policy_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Compact vertical summary showing remote URL/branch and latest sync state.
    pub git_remote_summary {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Primary remote target line (`host/repo · branch`) with ellipsis truncation.
    pub git_remote_target_text(theme: WorkbenchTheme, configured: bool) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Mono,
        font_size: 11.5,
        colour: if configured { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        text_flow: Flow::Ellipsis,
    }
    /// Secondary sync status line (`Synced · Pull · a1b2c3d` or `Pulling…`).
    pub git_remote_status_text(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Ellipsis,
    }
    /// Left-aligned row of persistent borderless `Pull`, `Push`, and `Remove` controls.
    pub git_action_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(4.0, 4.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }
    /// Inline Git action button with a quiet neutral hairline outline; softly recessed when disabled.
    pub git_action_btn(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(24.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        radius: 5.0,
        background: Colour::CLEAR,
        border: Border { width: 1.0, colour: if enabled { palette.btn_border } else { palette.disabled_border } },
        hover_border: Border { width: 1.0, colour: if enabled { palette.btn_hover_border } else { palette.disabled_border } },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Label inside [`git_action_btn`], clearly quieter when disabled so persistent controls stay in place cleanly.
    pub git_action_btn_text(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if enabled { palette.ink_primary } else { palette.disabled_ink },
        text_flow: Flow::Unbroken,
    }
    /// Inline collapsible configuration form for URL, branch, secret name, author identity, and link policy.
    pub git_config_form(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(8.0, 8.0, 8.0, 8.0),
        gap: gap(0.0, 6.0),
        radius: 6.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Labeled vertical field wrapper inside [`git_config_form`].
    pub git_field_group {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Monospace uppercase caption for one input field inside [`git_config_form`].
    pub git_field_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Single-line input field inside [`git_config_form`].
    pub git_field_input(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(28.0),
        padding: pad(7.0, 7.0, 5.0, 5.0),
        radius: 5.0,
        background: chrome(theme).input_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
    }
    /// Wrapper around `SegmentedControl` for choosing `Refuse | Materialize | Skip`.
    pub git_policy_segment_wrap {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        align_items: Alignment::Start,
        shrink: 0.0,
    }
    /// Footer row inside [`git_config_form`] holding borderless `Save` and `Cancel` buttons.
    pub git_form_footer_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(0.0, 0.0, 2.0, 0.0),
        gap: gap(4.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
}

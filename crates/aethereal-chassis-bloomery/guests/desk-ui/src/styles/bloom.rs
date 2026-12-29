//! Modal, capability trust audit, and `.bloom` import/export styles for the Bloomery Studio Desk.

use super::theme::{WorkbenchTheme, chrome, desk_modal_surface};
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

/// Translucent dark scrim behind centered `.bloom` import/export and capability review modals.
const MODAL_SCRIM_DARK: Colour = Colour { red: 0.01, green: 0.01, blue: 0.015, alpha: 0.62 };

/// Translucent warm scrim behind centered `.bloom` modals in light theme.
const MODAL_SCRIM_LIGHT: Colour = Colour { red: 0.08, green: 0.07, blue: 0.06, alpha: 0.34 };

/// Modal width in logical pixels.
const BLOOM_MODAL_WIDTH_PIXELS: f32 = 540.0;

/// Maximum height of the scrollable actors/capabilities body inside the trust review modal.
const BLOOM_AUDIT_LIST_MAX_HEIGHT_PIXELS: f32 = 240.0;

aethereal_ui::style! {
    /// Subtle helper caption at the bottom of the `+ New Project` popout menu.
    pub projects_new_menu_caption(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        padding: pad(8.0, 8.0, 5.0, 4.0),
    }

    /// Scrollable container for the per-project Export tab inside the right Project Panel.
    pub export_panel_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        colour: chrome(theme).scroll_thumb,
    }

    /// Padded vertical stack inside the right-panel Export tab.
    pub export_panel_body {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 12.0, 12.0),
        gap: gap(10.0, 10.0),
        align_items: Alignment::Stretch,
    }

    /// Active export target card (`.bloom Bundle`) inside the Export tab.
    pub export_target_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 12.0, 12.0),
        gap: gap(8.0, 8.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        shrink: 0.0,
    }

    /// Quiet upcoming export target card (`Desktop App`, `Web App`, `Project Source Files`).
    pub export_target_upcoming_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 9.0, 9.0),
        gap: gap(8.0, 8.0),
        radius: 7.0,
        background: Colour::CLEAR,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Header row inside an export target card.
    pub export_target_header_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 6.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Title text on an export target card.
    pub export_target_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Muted title text on an upcoming export target card.
    pub export_target_upcoming_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Secondary description text on an export target card.
    pub export_target_desc(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
    }

    /// Small green `Live` badge on the active `.bloom Bundle` export card.
    pub export_live_badge(theme: WorkbenchTheme) {
        height: Length::Pixels(18.0),
        padding: pad(6.0, 6.0, 0.0, 0.0),
        radius: 4.0,
        background: chrome(theme).diff_add_bg,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Text inside [`export_live_badge`].
    pub export_live_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 9.5,
        colour: chrome(theme).diff_add_ink,
        text_flow: Flow::Unbroken,
    }

    /// Quiet `Soon` tag on upcoming export target cards.
    pub export_soon_tag(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Full-width primary Export button inside the `.bloom Bundle` card.
    pub export_primary_btn(theme: WorkbenchTheme, enabled: bool) {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        padding: pad(12.0, 12.0, 0.0, 0.0),
        radius: 5.0,
        background: if enabled { chrome(theme).send_ready_bg } else { chrome(theme).send_idle_bg },
        border: Border {
            width: 1.0,
            colour: if enabled { chrome(theme).send_ready_border } else { chrome(theme).send_idle_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Click-outside scrim button filling the entire viewport behind the centered `.bloom` dialog card.
    pub bloom_modal_scrim(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        background: if theme.is_dark() { MODAL_SCRIM_DARK } else { MODAL_SCRIM_LIGHT },
        border: Border { width: 0.0, colour: Colour::CLEAR },
        radius: 0.0,
    }

    /// Centered wrapper holding the elevated `.bloom` modal card above the scrim.
    pub bloom_modal_center {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        padding: pad(24.0, 24.0, 24.0, 24.0),
    }

    /// Elevated `.bloom` modal surface aligned with `aethereal-lattice` (`RADIUS_MODAL_PIXELS` + `Shadow::POPUP`).
    pub bloom_modal_card(theme: WorkbenchTheme): desk_modal_surface(theme) {
        width: Length::Pixels(BLOOM_MODAL_WIDTH_PIXELS),
        padding: pad(20.0, 20.0, 18.0, 18.0),
        gap: gap(12.0, 12.0),
    }

    /// Top header row inside the `.bloom` modal.
    pub bloom_modal_header_row {
        width: Length::Share(1.0),
        gap: gap(8.0, 8.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Primary modal title text.
    pub bloom_modal_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 15.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Secondary metadata line beneath the modal title.
    pub bloom_modal_subtitle(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
    }

    /// Body prose inside the `.bloom` modal.
    pub bloom_modal_body_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
    }

    /// Section eyebrow label inside the `.bloom` modal.
    pub bloom_section_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Compact pill badge showing bundle mode (`Hybrid`, `Play-Only`, `Source-Only`).
    pub bloom_mode_badge(theme: WorkbenchTheme) {
        height: Length::Pixels(20.0),
        padding: pad(7.0, 7.0, 0.0, 0.0),
        radius: 4.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Text inside [`bloom_mode_badge`].
    pub bloom_mode_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Inset summary box showing `.wasm` size, source count, and entry pin/kind.
    pub bloom_summary_box(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(4.0, 4.0),
        radius: 6.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        shrink: 0.0,
    }

    /// Monospace detail line inside [`bloom_summary_box`].
    pub bloom_summary_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
    }

    /// Trust banner summarizing Standard-only vs Elevated host capabilities.
    pub bloom_trust_banner(theme: WorkbenchTheme, elevated: bool) {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(6.0, 6.0),
        radius: 6.0,
        background: if elevated { chrome(theme).banner_bg } else { chrome(theme).diff_add_bg },
        border: Border {
            width: 1.0,
            colour: if elevated { chrome(theme).banner_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Text inside [`bloom_trust_banner`].
    pub bloom_trust_banner_text(theme: WorkbenchTheme, elevated: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if elevated { chrome(theme).banner_ink } else { chrome(theme).diff_add_ink },
    }

    /// Scrollable container for declared actors and capabilities.
    pub bloom_audit_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        max_height: Length::Pixels(BLOOM_AUDIT_LIST_MAX_HEIGHT_PIXELS),
        colour: chrome(theme).scroll_thumb,
        shrink: 1.0,
    }

    /// Vertical stack inside [`bloom_audit_scroll`].
    pub bloom_audit_list {
        width: Length::Share(1.0),
        gap: gap(6.0, 6.0),
    }

    /// One declared actor or capability row inside the trust review modal.
    pub bloom_audit_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(9.0, 9.0, 6.0, 6.0),
        gap: gap(8.0, 8.0),
        radius: 5.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Small semantic tier badge (`STANDARD` vs `ELEVATED`).
    pub bloom_cap_badge(theme: WorkbenchTheme, elevated: bool) {
        height: Length::Pixels(18.0),
        padding: pad(6.0, 6.0, 0.0, 0.0),
        radius: 4.0,
        background: if elevated { chrome(theme).banner_bg } else { chrome(theme).diff_add_bg },
        border: Border {
            width: 1.0,
            colour: if elevated { chrome(theme).banner_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Text inside [`bloom_cap_badge`].
    pub bloom_cap_badge_text(theme: WorkbenchTheme, elevated: bool) {
        font: Font::Mono,
        font_size: 9.5,
        colour: if elevated { chrome(theme).banner_ink } else { chrome(theme).diff_add_ink },
        text_flow: Flow::Unbroken,
    }

    /// Monospace kind name on a declared actor or capability row.
    pub bloom_row_primary(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Secondary description on a declared actor or capability row.
    pub bloom_row_secondary(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
    }

    /// Single-line path or directory input inside `.bloom` import/export modals.
    /// Horizontal row pairing a path [`TextInput`] with a native OS `Browse...` button.
    pub bloom_path_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 6.0),
        align_items: Alignment::Center,
    }

    /// Quiet secondary `Browse...` button beside a path input.
    pub bloom_browse_btn(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(30.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        radius: 5.0,
        background: if enabled { palette.input_bg } else { Colour::CLEAR },
        border: Border { width: 1.0, colour: if enabled { palette.btn_border } else { palette.disabled_border } },
        hover_border: Border {
            width: 1.0,
            colour: if enabled { palette.btn_hover_border } else { palette.disabled_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`bloom_browse_btn`].
    pub bloom_browse_btn_text(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if enabled { palette.ink_primary } else { palette.disabled_ink },
        text_flow: Flow::Unbroken,
    }

    pub bloom_path_input(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(30.0),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        radius: 5.0,
        background: chrome(theme).input_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
    }

    /// Recessed segmented control track for bundle mode selection inside the Export card and modal.
    pub bloom_mode_picker_row {
        width: Length::Share(1.0),
        padding: pad(2.0, 2.0, 2.0, 2.0),
        gap: gap(2.0, 2.0),
        radius: 6.0,
        background: Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.14 },
        border: Border { width: 1.0, colour: Colour { red: 0.12, green: 0.12, blue: 0.13, alpha: 0.28 } },
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Selectable mode segment inside [`bloom_mode_picker_row`] (`Play-Only` / `Hybrid` / `Source`).
    pub bloom_mode_chip(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(24.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        radius: 4.5,
        background: if active { palette.accent_bg } else { Colour::CLEAR },
        border: Border {
            width: if active { 1.0 } else { 0.0 },
            colour: if active { palette.accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
    }

    /// Label inside [`bloom_mode_chip`].
    pub bloom_mode_chip_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 11.0,
        colour: if active { palette.accent_ink } else { palette.ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Inline feedback/error line inside `.bloom` modals.
    pub bloom_status_text(theme: WorkbenchTheme, is_error: bool) {
        font: Font::Mono,
        font_size: 11.0,
        colour: if is_error { chrome(theme).dot_danger } else { chrome(theme).diff_add_ink },
    }

    /// Modal footer button row.
    pub bloom_footer_row {
        width: Length::Share(1.0),
        gap: gap(8.0, 8.0),
        align_items: Alignment::Center,
        justify_content: Distribute::End,
        padding: pad(0.0, 0.0, 4.0, 0.0),
        shrink: 0.0,
    }

    /// Restrained borderless secondary action button (`Cancel` / `Close`).
    pub bloom_secondary_btn {
        height: Length::Pixels(28.0),
        padding: pad(12.0, 12.0, 0.0, 0.0),
        radius: 5.0,
        background: Colour::CLEAR,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`bloom_secondary_btn`].
    pub bloom_secondary_btn_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// Primary confirmation button (`Inspect`, `Open & Run`, `Export`).
    pub bloom_primary_btn(theme: WorkbenchTheme, enabled: bool) {
        height: Length::Pixels(28.0),
        padding: pad(14.0, 14.0, 0.0, 0.0),
        radius: 5.0,
        background: if enabled { chrome(theme).send_ready_bg } else { chrome(theme).send_idle_bg },
        border: Border {
            width: 1.0,
            colour: if enabled { chrome(theme).send_ready_border } else { chrome(theme).send_idle_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`bloom_primary_btn`].
    pub bloom_primary_btn_text(theme: WorkbenchTheme, enabled: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if enabled { chrome(theme).send_ready_ink } else { chrome(theme).send_idle_ink },
        text_flow: Flow::Unbroken,
    }
}

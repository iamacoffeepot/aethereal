//! Restrained studio styles for [`KindViewer`](crate::KindViewer) following Bloomery's hairline chrome rules.

use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_lattice::styles::{
    DIVIDER_PIXELS, RADIUS_CONTROL_PIXELS, RADIUS_PANEL_PIXELS, RADIUS_PILL_PIXELS, Spacing, body_small, gap, mono,
    mono_small, pad, surfaced,
};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::Flow;

/// Indentation step per tree nesting depth, in logical pixels.
const TREE_INDENT_STEP_PIXELS: f32 = 16.0;

/// Maximum indentation cap so deeply nested fields retain comfortable input width, in logical pixels.
const TREE_INDENT_MAX_PIXELS: f32 = 112.0;

/// Fixed label column width on leaf editor rows so inputs align cleanly vertically, in logical pixels.
const FIELD_LABEL_WIDTH_PIXELS: f32 = 148.0;

/// Minimum height of quiet hairline action buttons, in logical pixels.
const HAIRLINE_BUTTON_MIN_HEIGHT_PIXELS: f32 = 26.0;

/// Compact minimum height of inline row action buttons (`+ Add`, `Remove`), in logical pixels.
const ROW_ACTION_MIN_HEIGHT_PIXELS: f32 = 22.0;

/// Computes the capped left indentation for a schema row at `depth`, in logical pixels.
#[must_use]
pub fn row_indent_pixels(depth: u32) -> f32 {
    (depth as f32 * TREE_INDENT_STEP_PIXELS).min(TREE_INDENT_MAX_PIXELS)
}

aethereal_ui::style! {
    pub viewer_root(p: &Palette) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        background: p.surface(Surface::Sheet),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    pub header_bar(p: &Palette) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        background: p.surface(Surface::Raised),
        padding: Spacing::pad_xy(Spacing::Md, Spacing::Sm),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
        overflow: Overflow::Clip,
    }

    pub header_identity {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    pub header_title_row {
        min_width: Length::Pixels(0.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub header_meta_row {
        min_width: Length::Pixels(0.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub header_title(p: &Palette) {
        font: Font::Sans,
        font_size: 14.0,
        colour: p.ink(Ink::Text),
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }

    pub header_path(p: &Palette): mono_small(p, Ink::Dim) {
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }

    pub header_meta(p: &Palette): mono_small(p, Ink::Dim) {
        shrink: 0.0,
    }

    pub header_actions {
        gap: Spacing::Xs.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    pub divider_rule(p: &Palette) {
        width: Length::Share(1.0),
        height: Length::Pixels(DIVIDER_PIXELS),
        background: p.ink(Ink::Divider),
        shrink: 0.0,
    }

    pub status_badge(p: &Palette, ink: Ink): surfaced(p, Surface::Inset, Ink::Divider) {
        radius: RADIUS_PILL_PIXELS,
        padding: pad(7.0, 7.0, 2.0, 2.0),
        align_items: Alignment::Center,
        shrink: 0.0,
        border: Border { width: 1.0, colour: p.ink(ink) },
    }

    pub status_badge_text(p: &Palette, ink: Ink): mono_small(p, ink) {
        font_size: 11.0,
        shrink: 0.0,
    }

    pub hairline_button(p: &Palette, disabled: bool) {
        let edge = if disabled { p.ink(Ink::Divider) } else { p.ink(Ink::Faint) };
        let bg = if disabled { p.surface(Surface::Deepest) } else { Colour::CLEAR };
        let hover_bg = if disabled { None } else { Some(p.surface(Surface::Hover)) };
        let press_bg = if disabled { None } else { Some(p.surface(Surface::Inset)) };
        let hover_edge = if disabled { None } else { Some(Border { width: 1.0, colour: p.ink(Ink::Dim) }) };
        background: bg,
        hover_background: hover_bg,
        press_background: press_bg,
        border: Border { width: 1.0, colour: edge },
        hover_border: hover_edge,
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(10.0, 10.0, 4.0, 4.0),
        min_height: Length::Pixels(HAIRLINE_BUTTON_MIN_HEIGHT_PIXELS),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
        transition: Transition::fast(),
    }

    pub hairline_button_text(p: &Palette, disabled: bool): mono_small(p, Ink::Text) {
        let fg = if disabled { p.ink(Ink::Dim) } else { p.ink(Ink::Text) };
        colour: fg,
        shrink: 0.0,
    }

    pub row_action_button(p: &Palette, disabled: bool): hairline_button(p, disabled) {
        padding: pad(7.0, 7.0, 2.0, 2.0),
        min_height: Length::Pixels(ROW_ACTION_MIN_HEIGHT_PIXELS),
    }

    pub alert_strip {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 8.0, 0.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
        overflow: Overflow::Clip,
    }

    pub body_scroll(p: &Palette) {
        width: Length::Share(1.0),
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        background: p.surface(Surface::Sheet),
        padding: Spacing::Md.pad_all(),
        gap: Spacing::Xs.gap_rows(),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    pub empty_card(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: RADIUS_PANEL_PIXELS,
        padding: Spacing::Lg.pad_all(),
        gap: Spacing::Xs.gap_rows(),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    pub empty_title(p: &Palette): mono(p, Ink::Text) {
        min_width: Length::Pixels(0.0),
        text_flow: Flow::BreakWord,
    }

    pub empty_detail(p: &Palette): body_small(p, Ink::Dim) {
        min_width: Length::Pixels(0.0),
        text_flow: Flow::BreakWord,
    }

    pub rows_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
    }

    pub row_wrapper(depth: u32) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(row_indent_pixels(depth), 0.0, 0.0, 0.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    pub section_row(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub leaf_row(p: &Palette) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        background: p.surface(Surface::Sheet),
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(6.0, 6.0, 3.0, 3.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub disclosure_button(p: &Palette) {
        background: Colour::CLEAR,
        hover_background: Some(p.surface(Surface::Hover)),
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(4.0, 6.0, 2.0, 2.0),
        gap: Spacing::Xs.gap_columns(),
        align_items: Alignment::Center,
        min_width: Length::Pixels(0.0),
        shrink: 0.0,
    }

    pub disclosure_glyph(p: &Palette): mono_small(p, Ink::Dim) {
        shrink: 0.0,
    }

    pub section_label(p: &Palette): mono_small(p, Ink::Text) {
        shrink: 0.0,
    }

    pub field_label_col {
        width: Length::Pixels(FIELD_LABEL_WIDTH_PIXELS),
        min_width: Length::Pixels(96.0),
        gap: gap(0.0, 1.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
        overflow: Overflow::Clip,
    }

    pub field_label(p: &Palette): mono_small(p, Ink::Text) {
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    pub type_badge_text(p: &Palette): mono_small(p, Ink::Dim) {
        font_size: 11.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    pub flex_spacer {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
    }

    pub input_well(p: &Palette, invalid: bool, read_only: bool) {
        let edge = if invalid {
            p.ink(Ink::Error)
        } else if read_only {
            p.ink(Ink::Divider)
        } else {
            p.ink(Ink::Faint)
        };
        let bg = if read_only { p.surface(Surface::Deepest) } else { p.surface(Surface::Inset) };
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        background: bg,
        border: Border { width: 1.0, colour: edge },
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(8.0, 8.0, 4.0, 4.0),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub field_input(p: &Palette, read_only: bool) {
        let fg = if read_only { p.ink(Ink::Dim) } else { p.ink(Ink::Input) };
        font: Font::Mono,
        font_size: 12.0,
        width: Length::Share(1.0),
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(20.0),
        colour: fg,
    }

    pub compact_cells_row {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        gap: Spacing::Xs.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub compact_cell_well(p: &Palette, invalid: bool, read_only: bool): input_well(p, invalid, read_only) {
        basis: Length::Pixels(0.0),
        padding: pad(6.0, 6.0, 4.0, 4.0),
        gap: Spacing::Xs.gap_columns(),
    }

    pub compact_axis_text(p: &Palette): mono_small(p, Ink::Dim) {
        font_size: 11.0,
        shrink: 0.0,
    }

    pub enum_readonly_pill(p: &Palette): surfaced(p, Surface::Deepest, Ink::Divider) {
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(8.0, 8.0, 4.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    pub inline_error_text(p: &Palette): body_small(p, Ink::Error) {
        min_width: Length::Pixels(0.0),
        padding: pad(6.0, 6.0, 0.0, 2.0),
        text_flow: Flow::BreakWord,
    }

    pub json_panel(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: RADIUS_PANEL_PIXELS,
        padding: Spacing::Md.pad_all(),
        gap: Spacing::Sm.gap_rows(),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    pub json_toolbar {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub json_editor_well(p: &Palette, read_only: bool): input_well(p, false, read_only) {
        width: Length::Share(1.0),
        grow: 0.0,
        min_height: Length::Pixels(240.0),
        padding: Spacing::Sm.pad_all(),
        align_items: Alignment::Stretch,
    }

    pub json_editor_input(p: &Palette, read_only: bool): field_input(p, read_only) {
        min_height: Length::Pixels(220.0),
    }
}

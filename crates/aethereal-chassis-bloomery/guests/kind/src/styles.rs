//! Restrained studio styles for [`KindViewer`](crate::KindViewer) matching Bloomery's hairline chrome across all themes.

use crate::model::TypeCategory;
use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_lattice::styles::{
    DIVIDER_PIXELS, RADIUS_CONTROL_PIXELS, RADIUS_PANEL_PIXELS, RADIUS_PILL_PIXELS, Spacing, body_small, mono,
    mono_small, pad, surfaced,
};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::Flow;

/// Indentation step per tree nesting depth inside the `FIELD` column, in logical pixels.
const TREE_INDENT_STEP_PIXELS: f32 = 16.0;

/// Maximum indentation cap inside the `FIELD` column so deep fields remain readable, in logical pixels.
const TREE_INDENT_MAX_PIXELS: f32 = 128.0;

/// Width reserved for `Scroll`'s vertical scrollbar gutter (`Scrollbar::Reserve`), in logical pixels.
const SCROLLBAR_GUTTER_PIXELS: f32 = 8.0;

/// Minimum height of quiet hairline toolbar buttons, in logical pixels.
const HAIRLINE_BUTTON_MIN_HEIGHT_PIXELS: f32 = 24.0;

/// Fixed logical width of the disclosure chevron slot inside the `FIELD` column.
const CHEVRON_SLOT_PIXELS: f32 = 14.0;

/// Logical size of inline color swatches rendered beside color struct values.
const SWATCH_SIZE_PIXELS: f32 = 12.0;

/// Fixed logical width of the monospace line-number gutter in `Code` and `JSON` modes.
const LINE_GUTTER_WIDTH_PIXELS: f32 = 42.0;

/// Computes the capped left indentation for a tree row at `depth`, in logical pixels.
#[must_use]
pub fn row_indent_pixels(depth: u32) -> f32 {
    (depth as f32 * TREE_INDENT_STEP_PIXELS).min(TREE_INDENT_MAX_PIXELS)
}

const fn category_ink(category: TypeCategory) -> Ink {
    match category {
        TypeCategory::Primitive => Ink::Dim,
        TypeCategory::Container => Ink::Link,
        TypeCategory::Enum => Ink::Pass2,
    }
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
        padding: pad(14.0, 14.0, 9.0, 9.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
        overflow: Overflow::Clip,
    }

    pub header_left {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub header_path(p: &Palette): mono(p, Ink::Text) {
        font_size: 12.5,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::MiddleEllipsis,
    }

    pub header_kind_pill(p: &Palette) {
        background: p.faded(Ink::Link, 0.12),
        border: Border { width: 1.0, colour: p.faded(Ink::Link, 0.28) },
        radius: RADIUS_PILL_PIXELS,
        padding: pad(7.0, 7.0, 2.0, 2.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    pub header_kind_text(p: &Palette): mono_small(p, Ink::Link) {
        font_size: 11.0,
        shrink: 0.0,
    }

    pub header_bytes(p: &Palette): mono_small(p, Ink::Dim) {
        font_size: 11.0,
        shrink: 0.0,
    }

    pub header_right {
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

    pub subbar(p: &Palette) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        background: p.surface(Surface::Band),
        padding: pad(14.0, 14.0, 7.0, 7.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
        overflow: Overflow::Clip,
    }

    pub filter_well(p: &Palette) {
        width: Length::Pixels(260.0),
        min_width: Length::Pixels(120.0),
        shrink: 1.0,
        background: p.surface(Surface::Inset),
        border: Border { width: 1.0, colour: p.ink(Ink::Divider) },
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(8.0, 8.0, 4.0, 4.0),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub filter_input(p: &Palette) {
        font: Font::Mono,
        font_size: 12.0,
        width: Length::Share(1.0),
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(18.0),
        colour: p.ink(Ink::Text),
    }

    pub flex_spacer {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
    }

    pub subbar_meta(p: &Palette): mono_small(p, Ink::Dim) {
        font_size: 11.0,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }

    pub subbar_meta_fixed(p: &Palette): mono_small(p, Ink::Dim) {
        font_size: 11.0,
        shrink: 0.0,
    }

    pub subbar_actions {
        gap: Spacing::Xs.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    pub hairline_button(p: &Palette, disabled: bool) {
        let edge = if disabled { p.faded(Ink::Divider, 0.55) } else { p.ink(Ink::Divider) };
        min_height: Length::Pixels(HAIRLINE_BUTTON_MIN_HEIGHT_PIXELS),
        background: Colour::CLEAR,
        hover_background: (!disabled).then(|| p.surface(Surface::Hover)),
        border: Border { width: 1.0, colour: edge },
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(9.0, 9.0, 3.0, 3.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    pub hairline_button_text(p: &Palette, disabled: bool): body_small(p, if disabled { Ink::Dim } else { Ink::Text }) {
        font_size: 11.5,
        shrink: 0.0,
    }

    pub table_header_row(p: &Palette) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        background: p.surface(Surface::Raised),
        padding: pad(0.0, SCROLLBAR_GUTTER_PIXELS, 0.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
        overflow: Overflow::Clip,
    }

    pub table_header_col_field {
        grow: 0.34,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        padding: pad(14.0, 8.0, 6.0, 6.0),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub table_header_col_type {
        grow: 0.20,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub table_header_col_value {
        grow: 0.46,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        padding: pad(8.0, 12.0, 6.0, 6.0),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub table_header_label(p: &Palette): mono_small(p, Ink::Dim) {
        font_size: 10.5,
        shrink: 0.0,
    }

    pub body_pane(p: &Palette) {
        width: Length::Share(1.0),
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        background: p.surface(Surface::Deepest),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    pub tree_scroll(p: &Palette) {
        width: Length::Share(1.0),
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        colour: p.ink(Ink::Dim),
        align_items: Alignment::Stretch,
    }

    pub tree_item_shell {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    pub tree_row_button(p: &Palette) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        background: Colour::CLEAR,
        hover_background: Some(p.surface(Surface::Hover)),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub tree_row_leaf {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub row_hairline(p: &Palette) {
        width: Length::Share(1.0),
        height: Length::Pixels(DIVIDER_PIXELS),
        background: p.faded(Ink::Divider, 0.45),
        shrink: 0.0,
    }

    pub col_field {
        grow: 0.34,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        padding: pad(14.0, 8.0, 6.0, 6.0),
        gap: Spacing::Xs.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub indent_spacer(depth: u32) {
        width: Length::Pixels(row_indent_pixels(depth)),
        shrink: 0.0,
    }

    pub chevron_slot {
        width: Length::Pixels(CHEVRON_SLOT_PIXELS),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    pub chevron_text(p: &Palette): mono_small(p, Ink::Dim) {
        font_size: 11.5,
        shrink: 0.0,
    }

    pub field_name_text(p: &Palette): mono_small(p, Ink::Text) {
        font_size: 12.0,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }

    pub col_type {
        grow: 0.20,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub type_pill(p: &Palette, category: TypeCategory) {
        let ink = category_ink(category);
        background: p.faded(ink, 0.11),
        border: Border { width: 1.0, colour: p.faded(ink, 0.26) },
        radius: RADIUS_PILL_PIXELS,
        padding: pad(6.0, 6.0, 1.5, 1.5),
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub type_pill_text(p: &Palette, category: TypeCategory): mono_small(p, category_ink(category)) {
        font_size: 11.0,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }

    pub col_value {
        grow: 0.46,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        padding: pad(8.0, 12.0, 6.0, 6.0),
        gap: Spacing::Xs.gap_columns(),
        align_items: Alignment::Center,
        overflow: Overflow::Clip,
    }

    pub color_swatch(p: &Palette, fill: Colour) {
        width: Length::Pixels(SWATCH_SIZE_PIXELS),
        height: Length::Pixels(SWATCH_SIZE_PIXELS),
        background: fill,
        border: Border { width: 1.0, colour: p.ink(Ink::Divider) },
        radius: 3.0,
        shrink: 0.0,
    }

    pub value_text(p: &Palette, muted: bool): mono_small(p, if muted { Ink::Dim } else { Ink::Text }) {
        font_size: 12.0,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }

    pub code_scroll(p: &Palette) {
        width: Length::Share(1.0),
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(0.0, 0.0, 10.0, 10.0),
        colour: p.ink(Ink::Dim),
        align_items: Alignment::Stretch,
    }

    pub code_line_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(10.0, 14.0, 1.5, 1.5),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Start,
        overflow: Overflow::Clip,
    }

    pub code_gutter(p: &Palette): mono_small(p, Ink::Dim) {
        width: Length::Pixels(LINE_GUTTER_WIDTH_PIXELS),
        font_size: 11.5,
        shrink: 0.0,
    }

    pub code_text(p: &Palette) {
        font: Font::Mono,
        font_size: 12.0,
        colour: p.ink(Ink::Text),
        grow: 1.0,
        min_width: Length::Pixels(0.0),
    }

    pub empty_wrap {
        width: Length::Share(1.0),
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        padding: Spacing::Lg.pad_all(),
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
        font_size: 13.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::BreakWord,
    }

    pub empty_detail(p: &Palette): body_small(p, Ink::Dim) {
        min_width: Length::Pixels(0.0),
        text_flow: Flow::BreakWord,
    }

    pub footer_bar(p: &Palette) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        background: p.surface(Surface::Raised),
        padding: pad(14.0, 14.0, 6.0, 6.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
        overflow: Overflow::Clip,
    }

    pub footer_meta(p: &Palette): mono_small(p, Ink::Dim) {
        font_size: 11.0,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
        text_flow: Flow::Ellipsis,
    }

    pub footer_hint(p: &Palette): body_small(p, Ink::Dim) {
        font_size: 11.0,
        shrink: 0.0,
    }
}

//! The styles screens share (ADR-0060; ADR-0056: Styles are Rust items): each that colours takes the palette and the
//! role it colours by, so a screen writes `style: mono_small(&self.palette, Ink::Dim)` and never repeats a colour in an
//! extension; and the measures and layouts their screens lay out by.
//!
//! ```text
//! text      mono, mono_small (unbroken)     mono_wrap, mono_wrap_small     in (palette, ink)
//!           title, heading, caption (unbroken, sans)     body, body_small (wrapped, sans)
//!           figure (unbroken, monospace, for numbers that line up)     in (palette, ink)
//! surfaces  surfaced (palette, surface, edge ink)     toned (palette, tone)
//!           panel, inset_panel (palette): a column of content on the sheet, or in a well
//! controls  button, cta_button, chip                  in (palette, tone)
//! rules     rule_across, rule_down                    in (palette)
//! spacing   Spacing (None, Xs, Sm, Md, Lg, Xl) for consistent padding and gaps
//! layout    full_width, rule_spaced, row_bar, row_wrap, row_between, disclosed
//! markdown  prose (palette): the style set markdown is built with     syntax (palette): its code's tints
//! ```
//!
//! A screen's own style starts from one of these and adds its layout: `pub tray(p: &Palette): surfaced(p,
//! Surface::Sheet, Ink::Divider) { radius: 6.0 }`.

mod prose;

pub use prose::{CODE_LABEL_PIXELS, PROSE_PIXELS, prose, syntax};

use crate::controls::Tone;
use crate::palette::{Ink, Palette, Surface};
use aethereal_render::text::{Align, Font};
use aethereal_ui::prelude::*;

/// How thick a divider is, a rule or a grip's shadow, in logical pixels.
pub const DIVIDER_PIXELS: f32 = 1.0;
/// Standard corner radius for interactive controls (buttons, inputs, menu rows) in logical pixels.
pub const RADIUS_CONTROL_PIXELS: f32 = 6.0;
/// Standard corner radius for panels and cards in logical pixels.
pub const RADIUS_PANEL_PIXELS: f32 = 8.0;
/// Standard corner radius for anchored popovers and context menus in logical pixels.
pub const RADIUS_POPOVER_PIXELS: f32 = 8.0;
/// Standard corner radius for centered modal dialogs in logical pixels.
pub const RADIUS_MODAL_PIXELS: f32 = 12.0;
/// Full pill corner radius for badges and capsule chips in logical pixels.
pub const RADIUS_PILL_PIXELS: f32 = 999.0;

/// Padding of `left`, `right`, `top`, and `bottom` logical pixels.
#[must_use]
pub const fn pad(left: f32, right: f32, top: f32, bottom: f32) -> Edges<Space> {
    Edges {
        left: Space::Pixels(left),
        right: Space::Pixels(right),
        top: Space::Pixels(top),
        bottom: Space::Pixels(bottom),
    }
}

/// A margin of `left`, `right`, `top`, and `bottom` logical pixels.
#[must_use]
pub const fn margin(left: f32, right: f32, top: f32, bottom: f32) -> Edges<Length> {
    Edges {
        left: Length::Pixels(left),
        right: Length::Pixels(right),
        top: Length::Pixels(top),
        bottom: Length::Pixels(bottom),
    }
}

/// A gap of `columns` logical pixels between columns and `rows` between rows.
#[must_use]
pub const fn gap(columns: f32, rows: f32) -> Gap {
    Gap { rows: Space::Pixels(rows), columns: Space::Pixels(columns) }
}

/// Typed spacing scale in logical pixels so screens share consistent padding and rhythm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spacing {
    /// Zero spacing (`0px`).
    None,
    /// Extra-small spacing (`4px`): tight pairs and compact vertical padding.
    Xs,
    /// Small spacing (`8px`): control groups, list row padding, and card internals.
    Sm,
    /// Medium spacing (`12px`): standard panel padding and section rhythm.
    Md,
    /// Large spacing (`16px`): dialog padding and spacious section breaks.
    Lg,
    /// Extra-large spacing (`24px`): top-level screen margins and generous separation.
    Xl,
}

impl Spacing {
    /// This spacing step in logical pixels.
    #[must_use]
    pub const fn pixels(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Xs => 4.0,
            Self::Sm => 8.0,
            Self::Md => 12.0,
            Self::Lg => 16.0,
            Self::Xl => 24.0,
        }
    }

    /// Uniform padding of this step on every side.
    #[must_use]
    pub const fn pad_all(self) -> Edges<Space> {
        let pixels = self.pixels();
        pad(pixels, pixels, pixels, pixels)
    }

    /// Symmetric padding of `horizontal` on left and right and `vertical` on top and bottom.
    #[must_use]
    pub const fn pad_xy(horizontal: Self, vertical: Self) -> Edges<Space> {
        let horizontal_pixels = horizontal.pixels();
        let vertical_pixels = vertical.pixels();
        pad(horizontal_pixels, horizontal_pixels, vertical_pixels, vertical_pixels)
    }

    /// Horizontal gap of this step between columns with zero row gap.
    #[must_use]
    pub const fn gap_columns(self) -> Gap {
        gap(self.pixels(), 0.0)
    }

    /// Vertical gap of this step between rows with zero column gap.
    #[must_use]
    pub const fn gap_rows(self) -> Gap {
        gap(0.0, self.pixels())
    }
}

aethereal_ui::style! {
    /// Body text in the monospace font, on one line, in `ink`.
    pub mono(p: &Palette, ink: Ink) {
        font: Font::Mono,
        font_size: 13.0,
        shrink: 0.0,
        text_flow: Flow::Unbroken,
        colour: p.ink(ink),
    }
    /// A label in the monospace font, on one line, in `ink`.
    pub mono_small(p: &Palette, ink: Ink): mono(p, ink) { font_size: 12.0 }
    /// Body text in the monospace font, wrapped at its width, in `ink`.
    pub mono_wrap(p: &Palette, ink: Ink) { font: Font::Mono, font_size: 13.0, colour: p.ink(ink) }
    /// A label in the monospace font, wrapped at its width, in `ink`.
    pub mono_wrap_small(p: &Palette, ink: Ink): mono_wrap(p, ink) { font_size: 12.0 }

    /// A screen's or a panel's title, in the proportional font, on one line, in `ink`.
    pub title(p: &Palette, ink: Ink) {
        font: Font::Sans,
        font_size: 20.0,
        shrink: 0.0,
        text_flow: Flow::Unbroken,
        colour: p.ink(ink),
    }
    /// A section's heading: a title a step smaller.
    pub heading(p: &Palette, ink: Ink): title(p, ink) { font_size: 15.0 }
    /// A small label under or beside what it names: a title three steps smaller.
    pub caption(p: &Palette, ink: Ink): title(p, ink) { font_size: 11.0 }
    /// Body text in the proportional font, wrapped at its width, in `ink`.
    pub body(p: &Palette, ink: Ink) { font: Font::Sans, font_size: 13.0, colour: p.ink(ink) }
    /// Body text a step smaller, wrapped at its width.
    pub body_small(p: &Palette, ink: Ink): body(p, ink) { font_size: 12.0 }
    /// A figure, a number read against others: in the monospace font, set against the right of its box, so the
    /// digits of figures in a column line up, on one line, in `ink`.
    pub figure(p: &Palette, ink: Ink): mono(p, ink) { text_align: Align::Right }

    /// A panel on `surface`, edged in `edge`.
    pub surfaced(p: &Palette, surface: Surface, edge: Ink) { background: p.surface(surface), border: p.border(edge) }
    /// A column of content on the sheet, edged in the divider ink, rounded and padded.
    pub panel(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        radius: 6.0,
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 8.0),
    }
    /// A column of content in a well, set into the panel around it: the inset surface, less rounded and padded.
    pub inset_panel(p: &Palette): surfaced(p, Surface::Inset, Ink::Divider) {
        radius: 4.0,
        padding: pad(8.0, 8.0, 6.0, 6.0),
        gap: gap(0.0, 6.0),
    }
    /// A control's face and edge, as `tone` colours them, with snappy hover/press crossfade motion.
    pub toned(p: &Palette, tone: Tone) {
        background: tone.background(p),
        hover_background: tone.hover_background(p),
        press_background: tone.press_background(p),
        border: tone.border(p),
        transition: Transition::fast(),
    }

    /// Elevated floating popover/menu surface: always opaque `Surface::Popover`, crisp `Ink::Faint` border,
    /// `Shadow::POPUP`, and consistent `RADIUS_POPOVER_PIXELS` corner radius.
    pub popover_surface(p: &Palette): surfaced(p, Surface::Popover, Ink::Faint) {
        radius: RADIUS_POPOVER_PIXELS,
        shadow: Shadow::POPUP,
        padding: pad(4.0, 4.0, 4.0, 4.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
    }

    /// Elevated centered modal dialog surface: always opaque `Surface::Popover`, crisp `Ink::Faint` border,
    /// `Shadow::POPUP`, and consistent `RADIUS_MODAL_PIXELS` corner radius.
    pub modal_surface(p: &Palette): surfaced(p, Surface::Popover, Ink::Faint) {
        radius: RADIUS_MODAL_PIXELS,
        shadow: Shadow::POPUP,
        padding: pad(16.0, 16.0, 14.0, 14.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
    }

    /// Left-aligned menu row inside a [`popover_surface`], guaranteeing comfortable pointer height (`>= 26px`).
    pub menu_item(p: &Palette, tone: Tone): toned(p, tone) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(26.0),
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(8.0, 8.0, 4.0, 4.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// A compact button.
    pub button(p: &Palette, tone: Tone): toned(p, tone) {
        radius: 4.0,
        padding: pad(9.0, 9.0, 4.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// A primary call to action: a button wider about its label, with subtle tactile press scale.
    pub cta_button(p: &Palette, tone: Tone): button(p, tone) {
        padding: pad(14.0, 14.0, 5.0, 5.0),
        press_scale: 0.985,
    }
    /// A rounded chip: a tag, a filter, an inline `+`.
    pub chip(p: &Palette, tone: Tone): toned(p, tone) {
        radius: 10.0,
        padding: pad(8.0, 8.0, 2.0, 2.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// A divider's line across its parent.
    pub rule_across(p: &Palette) {
        width: Length::Share(1.0),
        height: Length::Pixels(DIVIDER_PIXELS),
        background: p.ink(Ink::Divider),
    }
    /// A divider's line down a toolbar, between its controls.
    pub rule_down(p: &Palette) {
        width: Length::Pixels(DIVIDER_PIXELS),
        height: Length::Pixels(18.0),
        margin: margin(3.0, 3.0, 0.0, 0.0),
        shrink: 0.0,
        background: p.ink(Ink::Divider),
    }

    /// Its parent's whole width, its children stretched across it.
    pub full_width { width: Length::Share(1.0), align_items: Alignment::Stretch }
    /// Its parent's whole width, with room above and below a rule across it.
    pub rule_spaced { width: Length::Share(1.0), margin: margin(0.0, 0.0, 3.0, 3.0) }
    /// A row of controls, centred across it.
    pub row_bar { gap: gap(6.0, 0.0), align_items: Alignment::Center }
    /// A row of controls that wraps onto more lines.
    pub row_wrap { gap: gap(6.0, 4.0), align_items: Alignment::Center, wrap: true }
    /// What a disclosure shows while it is open: indented under its label.
    pub disclosed { width: Length::Share(1.0), padding: pad(16.0, 0.0, 0.0, 2.0), gap: gap(0.0, 2.0) }
    /// A row across its parent, its children spread to its ends.
    pub row_between {
        width: Length::Share(1.0),
        justify_content: Distribute::SpaceBetween,
        align_items: Alignment::Center,
        gap: gap(10.0, 0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::{Spacing, button, chip, cta_button, gap, mono, mono_small, mono_wrap, mono_wrap_small, pad, surfaced};
    use crate::controls::Tone;
    use crate::palette::{Ink, Palette, Surface, Theme};
    use aethereal_ui::Style;

    #[test]
    fn a_control_takes_its_tone_s_face_and_edge_and_a_label_its_ink() {
        // Catches a control's style started from a base that drops its tone, so a selected button draws as an idle
        // one; a cta that loses the button's face; a label's ink read from another role; and a small label that loses
        // the body text's one line, or its wrapped kin its wrapping.
        let palette = Palette::new(Theme::Slate);
        for tone in [Tone::Neutral, Tone::Selected, Tone::Danger, Tone::Chip] {
            let face = (tone.background(&palette), tone.border(&palette));
            for style in [button(&palette, tone), cta_button(&palette, tone), chip(&palette, tone)] {
                assert_eq!((style.background, style.border), face, "{tone:?}");
            }
        }
        let card = surfaced(&palette, Surface::Sheet, Ink::Lichen);

        assert_eq!((card.background, card.border), (palette.surface(Surface::Sheet), palette.border(Ink::Lichen)));
        assert_eq!(mono_small(&palette, Ink::Dim), Style { font_size: 12.0, ..mono(&palette, Ink::Dim) });
        assert_eq!(mono_wrap_small(&palette, Ink::Mark), Style { font_size: 12.0, ..mono_wrap(&palette, Ink::Mark) });
        assert_eq!(mono(&palette, Ink::Error).colour, palette.ink(Ink::Error));
    }

    #[test]
    fn spacing_scale_maps_every_step_to_expected_pixels_padding_and_gaps() {
        // Catches drifted spacing constants or swapped horizontal/vertical padding and gap axes.
        let steps = [
            (Spacing::None, 0.0),
            (Spacing::Xs, 4.0),
            (Spacing::Sm, 8.0),
            (Spacing::Md, 12.0),
            (Spacing::Lg, 16.0),
            (Spacing::Xl, 24.0),
        ];
        for (spacing, pixels) in steps {
            assert_eq!(spacing.pixels(), pixels);
            assert_eq!(spacing.pad_all(), pad(pixels, pixels, pixels, pixels));
            assert_eq!(spacing.gap_columns(), gap(pixels, 0.0));
            assert_eq!(spacing.gap_rows(), gap(0.0, pixels));
        }
        assert_eq!(Spacing::pad_xy(Spacing::Md, Spacing::Xs), pad(12.0, 12.0, 4.0, 4.0));
    }
}

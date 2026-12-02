//! The rows a panel of settings and readouts is built from, written in markup (ADR-0056: Your own widgets), each taking
//! the [`Palette`]: a section's header; a setting named on its left and switched or slid on its right; a label and its
//! value; and a disclosure, a label that shows or hides what follows it.
//!
//! A [`Disclosure`] is its label alone, a button that raises `toggle`: what it discloses is the children placed in it,
//! laid out after its label in its column, which its holder shows while it is open, styled `disclosed` to indent them
//! under it, as a composite cannot hide the children placed in it:
//!
//! ```text
//! Disclosure { palette: self.palette, label: "Passes", open: self.open, toggle => self.flip(),
//!     Column { show: self.open, style: disclosed, … }
//! }
//! ```

use crate::palette::{Ink, Palette};
use crate::styles::{full_width, gap, heading, margin, mono, mono_small, pad, row_between, rule_across};
use aethereal_render::text::{Align, Colour};
use aethereal_ui::prelude::*;

/// How wide a [`LabeledSlider`]'s label is, in logical pixels, so the sliders of a panel line up.
const SLIDER_LABEL_PIXELS: f32 = 110.0;

/// How wide a [`LabeledSlider`]'s readout is, in logical pixels: room for a figure and its unit.
const READOUT_PIXELS: f32 = 64.0;

aethereal_ui::style! {
    switch(p: &Palette) { font_size: 12.0, shrink: 0.0, colour: p.ink(Ink::Lichen) }
    setting: row_between { min_height: Length::Pixels(24.0) }
    slider_label(p: &Palette): mono_small(p, Ink::Text) { width: Length::Pixels(SLIDER_LABEL_PIXELS) }
    slider_track(p: &Palette) { font_size: 12.0, grow: 1.0, colour: p.ink(Ink::Lichen) }
    readout_text(p: &Palette): mono_small(p, Ink::Text) { width: Length::Pixels(READOUT_PIXELS), text_align: Align::Right }
    section: full_width { gap: gap(0.0, 4.0), margin: margin(0.0, 0.0, 6.0, 2.0) }
    disclosure: full_width { gap: gap(0.0, 2.0) }
    disclosure_head {
        gap: gap(6.0, 0.0),
        padding: pad(2.0, 6.0, 2.0, 2.0),
        radius: 3.0,
        align_items: Alignment::Center,
        shrink: 0.0,
        background: Colour::CLEAR,
    }
    mark(p: &Palette): mono(p, Ink::Dim) { width: Length::Pixels(10.0) }
}

aethereal_ui::widget! {
    /// A section's heading across its panel, a rule beneath it.
    pub struct SectionHeader {
        palette: Palette,
        text: String,
    }

    Column { style: section,
        Text { style: heading(&palette, Ink::Text), "{text}" }
        Row { style: rule_across(&palette) }
    }
}

aethereal_ui::widget! {
    /// A setting named on its left and switched by a [`Toggle`] on its right, raising `change` with the other.
    pub struct LabeledToggle {
        palette: Palette,
        label: String,
        on: bool,
    }
    raises change;

    Row { style: setting,
        Text { style: mono_small(&palette, Ink::Text), "{label}" }
        Toggle { style: switch(&palette), on: on, change => change }
    }
}

aethereal_ui::widget! {
    /// A setting named on its left, set by a [`Slider`] across the middle, and read out on its right, raising `change`
    /// with each new value.
    pub struct LabeledSlider {
        palette: Palette,
        label: String,
        value: f32,
        min: f32,
        max: f32,
        step: f32,
        readout: String,
    }
    raises change;

    Row { style: setting { gap: gap(10.0, 0.0) },
        Text { style: slider_label(&palette), "{label}" }
        Slider { style: slider_track(&palette), value: value, min: min, max: max, step: step, change => change }
        Text { style: readout_text(&palette), "{readout}" }
    }
}

aethereal_ui::widget! {
    /// A label on its left, dim, naming the value on its right, set as a figure.
    pub struct KeyValueRow {
        palette: Palette,
        label: String,
        value: String,
    }

    Row { style: setting { min_height: Length::Pixels(20.0) },
        Text { style: mono_small(&palette, Ink::Dim), "{label}" }
        Text { style: mono_small(&palette, Ink::Text) { text_align: Align::Right }, "{value}" }
    }
}

aethereal_ui::widget! {
    /// A label that shows or hides what follows it, marked with whether it is `open`, a minus while it is and a plus
    /// while it is shut, as the engine's fonts hold no triangles, raising `toggle` when pressed.
    pub struct Disclosure {
        palette: Palette,
        label: String,
        open: bool,
    }
    raises toggle;

    Column { style: disclosure,
        Button { style: disclosure_head, click => toggle,
            Text { show: open, style: mark(&palette), "−" }
            Text { show: !open, style: mark(&palette), "+" }
            Text { style: mono_small(&palette, Ink::Text), "{label}" }
        }
    }
}

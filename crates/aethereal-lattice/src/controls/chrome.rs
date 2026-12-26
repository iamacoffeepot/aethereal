//! Themed chrome: buttons, chips, tags, inputs, a grip bar along either axis, and rules, written in markup (ADR-0056: Your own widgets).
//!
//! Each takes a [`Palette`] and, where it is pressed, a [`Tone`], and is coloured by the shared styles that take them
//! (`crate::styles`), so a screen places a control by its role and never repeats its colours.

use super::{Grip, Tone};
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{
    button, chip, cta_button, full_width, gap, mono, mono_small, mono_wrap_small, pad, rule_across, rule_down, surfaced,
};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::Axis;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::DELAY;

/// How opaque a [`GripBar`]'s handle is drawn.
const HANDLE_OPACITY: f32 = 0.35;

/// How thick a [`GripBar`] is, along its axis, in logical pixels.
const GRIP_BAR_PIXELS: f32 = 10.0;

/// How wide a [`GripBar`] along `axis` is: its parent's whole width in a column, its thickness in a row.
const fn grip_width(axis: Axis) -> Length {
    match axis {
        Axis::Column => Length::Share(1.0),
        Axis::Row => Length::Pixels(GRIP_BAR_PIXELS),
    }
}

/// How tall a [`GripBar`] along `axis` is: its thickness in a column, its parent's whole height in a row.
const fn grip_height(axis: Axis) -> Length {
    match axis {
        Axis::Column => Length::Pixels(GRIP_BAR_PIXELS),
        Axis::Row => Length::Share(1.0),
    }
}

aethereal_ui::style! {
    wrapped { shrink: 0.0 }
    grown { grow: 1.0, align_items: Alignment::Stretch }
    input(p: &Palette) {
        font: Font::Mono,
        font_size: 13.0,
        width: Length::Share(1.0),
        grow: 1.0,
        colour: p.ink(Ink::Input),
    }
    input_small(p: &Palette): input(p) { font_size: 12.0 }
    bare {
        radius: 8.0,
        padding: pad(4.0, 4.0, 1.0, 1.0),
        align_items: Alignment::Center,
        shrink: 0.0,
        background: Colour::CLEAR,
        transition: Transition::fast(),
    }
    chip_group(p: &Palette): surfaced(p, Surface::Deepest, Ink::Divider) {
        radius: 10.0,
        padding: pad(4.0, 4.0, 1.0, 1.0),
        gap: gap(1.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    input_pill(p: &Palette): surfaced(p, Surface::Inset, Ink::Lichen) {
        radius: 10.0,
        padding: pad(8.0, 4.0, 1.0, 1.0),
        gap: gap(3.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    input_field { width: Length::Pixels(96.0), align_items: Alignment::Stretch, shrink: 0.0 }
    tag_badge(p: &Palette): surfaced(p, Surface::Deepest, Ink::Lichen) {
        radius: 9.0,
        padding: pad(7.0, 7.0, 1.0, 1.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    input_box(p: &Palette): surfaced(p, Surface::Inset, Ink::Divider) {
        width: Length::Share(1.0),
        grow: 1.0,
        radius: 4.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        align_items: Alignment::Stretch,
    }
    tip_anchor { shrink: 0.0, align_items: Alignment::Center }
    tip_box(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        radius: 4.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        max_width: Length::Pixels(280.0),
    }
    grip_wrap(axis: Axis) { width: grip_width(axis), height: grip_height(axis), shrink: 0.0 }
    grip_bar(p: &Palette, axis: Axis) {
        width: grip_width(axis),
        height: grip_height(axis),
        shrink: 0.0,
        background: p.surface(Surface::Inset),
        colour: p.faded(Ink::Dim, HANDLE_OPACITY),
    }
}

aethereal_ui::widget! {
    /// A compact themed action or toggle button with an unbroken 12px monospace label.
    pub struct ChromeButton {
        palette: Palette,
        tone: Tone,
        text: Str,
    }
    raises click;

    Row { style: wrapped,
        Button { style: button(&palette, tone), disabled: tone.is_disabled(), click => click,
            Text { style: mono_small(&palette, tone.label()), text: text }
        }
    }
}

aethereal_ui::widget! {
    /// A body-sized (13px) themed tab or header button with an unbroken monospace label.
    pub struct ChromeTab {
        palette: Palette,
        tone: Tone,
        text: Str,
    }
    raises click;

    Row { style: wrapped,
        Button { style: button(&palette, tone), disabled: tone.is_disabled(), click => click,
            Text { style: mono(&palette, tone.label()), text: text }
        }
    }
}

aethereal_ui::widget! {
    /// A prominent primary call-to-action button with wider horizontal padding.
    pub struct PrimaryButton {
        palette: Palette,
        tone: Tone,
        text: Str,
    }
    raises click;

    Row { style: wrapped,
        Button { style: cta_button(&palette, tone), disabled: tone.is_disabled(), click => click,
            Text { style: mono(&palette, tone.label()), text: text }
        }
    }
}

aethereal_ui::widget! {
    /// A rounded pill button for removable tag pills, filters, and inline `+` triggers.
    pub struct ChipButton {
        palette: Palette,
        tone: Tone,
        text: Str,
    }
    raises click;

    Row { style: wrapped,
        Button { style: chip(&palette, tone), disabled: tone.is_disabled(), click => click,
            Text { style: mono_small(&palette, tone.label()), text: text }
        }
    }
}

aethereal_ui::widget! {
    /// A reusable tag suggestion chip (`+ label`) with an optional `×` forget button when `removable` is true.
    pub struct TagChip {
        palette: Palette,
        label: Str,
        removable: bool,
    }
    raises select, remove;

    Row { style: wrapped,
        Row { style: chip_group(&palette),
            Button { style: bare, click => select,
                Text { style: mono_small(&palette, Ink::Dim), "+ {label}" }
            }
            Button { show: removable, style: bare, click => remove,
                Text { style: mono_small(&palette, Ink::Error), "×" }
            }
        }
    }
}

aethereal_ui::widget! {
    /// A read-only rounded tag pill rendered inside list rows and summaries.
    pub struct TagBadge {
        palette: Palette,
        text: Str,
    }

    Row { style: wrapped,
        Row { style: tag_badge(&palette),
            Text { style: mono_small(&palette, Ink::Lichen), text: text }
        }
    }
}

aethereal_ui::widget! {
    /// An inline expandable tag-entry pill: compact `TextInput` plus `Add` and `×` buttons.
    pub struct InlineTagInput {
        palette: Palette,
        value: String,
    }
    raises change, submit, add, cancel;

    Row { style: wrapped,
        Row { style: input_pill(&palette),
            Row { style: input_field,
                TextInput {
                    style: input_small(&palette),
                    text: value,
                    most_lines: 1,
                    enter: Enter::Submits,
                    change => change,
                    submit => submit,
                    blur: Raises::Nothing,
                }
            }
            Button { style: bare, click => add,
                Text { style: mono_small(&palette, Ink::Lichen), "Add" }
            }
            Button { style: bare, click => cancel,
                Text { style: mono_small(&palette, Ink::Dim), "×" }
            }
        }
    }
}

aethereal_ui::widget! {
    /// An inset, bordered [`TextInput`] box themed by [`Palette`], raising `blur`, when it is an event, as it loses
    /// focus, as a [`TextInput`] does: `blur => self.left()`, or `blur: Raises::Nothing`.
    ///
    /// Defaults to `grow: 1.0` for placement inside a `Row`; pass `style: full_width` when placing inside a `Column`.
    pub struct InputBox {
        palette: Palette,
        text: String,
        most_lines: u32,
        enter: Enter,
        blur: Raises<E>,
    }
    raises change, submit;

    Row { style: grown,
        Row { style: input_box(&palette),
            TextInput {
                style: input(&palette),
                text: text,
                most_lines: most_lines,
                enter: enter,
                change => change,
                submit => submit,
                blur: blur,
            }
        }
    }
}

/// The key path of the text input inside an [`InputBox`] placed at `at`, which a screen gives its focus to, as a bar's
/// line takes it as the bar opens: `ui.focus(&input_box_field(&MyNode::Prompt.path()))`. The box's markup stands its
/// well at its own root's first place and the input at the well's.
#[must_use]
pub fn input_box_field(at: &KeyPath) -> KeyPath {
    at.child(Segment::Place(0)).child(Segment::Place(0))
}

aethereal_ui::widget! {
    /// A 10px resize [`Grip`] along `axis` on the inset surface, its handle a faded dim ink: across its parent's
    /// whole width between panels stacked down (`Axis::Column`), and down its whole height between panels side by
    /// side (`Axis::Row`).
    pub struct GripBar {
        palette: Palette,
        axis: Axis,
    }
    raises change;

    Row { style: grip_wrap(axis),
        Grip { style: grip_bar(&palette, axis), axis: axis, change => change }
    }
}

aethereal_ui::widget! {
    /// A label that explains itself: once the pointer has rested on `label` for the library's [`DELAY`], `tip` shows
    /// on `side` of it in a raised box, over the rest of its screen, as a [`Tooltip`] does.
    pub struct TooltipBox {
        palette: Palette,
        label: Str,
        tip: Str,
        side: Side,
    }

    Tooltip { side: side, delay: DELAY,
        Row { style: tip_anchor,
            Text { style: mono_small(&palette, Ink::Dim), text: label }
        }
        Column { style: tip_box(&palette),
            Text { style: mono_wrap_small(&palette, Ink::Text), text: tip }
        }
    }
}

aethereal_ui::widget! {
    /// A 1px horizontal divider in [`Ink::Divider`]. Pass `style: rule_spaced` for room above and below it.
    pub struct RuleH {
        palette: Palette,
    }

    Row { style: full_width,
        Row { style: rule_across(&palette) }
    }
}

aethereal_ui::widget! {
    /// A 1px vertical toolbar separator in [`Ink::Divider`].
    pub struct RuleV {
        palette: Palette,
    }

    Row { style: wrapped,
        Row { style: rule_down(&palette) }
    }
}

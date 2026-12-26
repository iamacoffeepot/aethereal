//! [`Checkbox`]: crisp studio checkbox control with MSDF checkmark icon, optional label, focus ring, keyboard toggle,
//! and stable layout across enabled and disabled states (ADR-0060).

use crate::icons::Icon;
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{RADIUS_CONTROL_PIXELS, mono_small};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;

/// Minimum interactive row height and standalone hit target size in logical pixels.
const CHECKBOX_MIN_HIT_PIXELS: f32 = 24.0;

/// Side length of the visible checkbox square in logical pixels.
const CHECKBOX_BOX_PIXELS: f32 = 16.0;

/// Side length of the MSDF checkmark glyph inside the box in logical pixels.
const CHECKBOX_MARK_PIXELS: f32 = 11.0;

aethereal_ui::style! {
    checkbox_button(p: &Palette, disabled: bool) {
        let hover_bg = if disabled { None } else { Some(p.surface(Surface::Hover)) };
        let press_bg = if disabled { None } else { Some(p.surface(Surface::Inset)) };
        background: Colour::CLEAR,
        hover_background: hover_bg,
        press_background: press_bg,
        radius: RADIUS_CONTROL_PIXELS,
        padding: xy(4.0, 2.0),
        gap: xy(8.0, 0.0),
        min_width: px(CHECKBOX_MIN_HIT_PIXELS),
        min_height: px(CHECKBOX_MIN_HIT_PIXELS),
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    checkbox_box(p: &Palette, checked: bool, disabled: bool) {
        let bg = if disabled {
            p.surface(Surface::Deepest)
        } else if checked {
            p.surface(Surface::Raised)
        } else {
            p.surface(Surface::Inset)
        };
        let edge = if disabled {
            Border { width: 1.0, colour: p.ink(Ink::Divider) }
        } else if checked {
            Border { width: 1.0, colour: p.ink(Ink::Lichen) }
        } else {
            Border { width: 1.0, colour: p.ink(Ink::Faint) }
        };
        width: px(CHECKBOX_BOX_PIXELS),
        height: px(CHECKBOX_BOX_PIXELS),
        background: bg,
        border: edge,
        radius: 3.0,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    checkbox_mark(p: &Palette, disabled: bool) {
        let fg = if disabled { p.ink(Ink::Dim) } else { p.ink(Ink::Lichen) };
        width: px(CHECKBOX_MARK_PIXELS),
        height: px(CHECKBOX_MARK_PIXELS),
        colour: fg,
        shrink: 0.0,
    }

    checkbox_label(p: &Palette, disabled: bool): mono_small(p, Ink::Text) {
        let fg = if disabled { p.ink(Ink::Dim) } else { p.ink(Ink::Text) };
        colour: fg,
    }
}

aethereal_ui::widget! {
    /// Studio checkbox raising `toggle` on click, `Space`, or `Enter`.
    pub struct Checkbox {
        palette: Palette,
        checked: bool = false,
        label: Str = Str::empty(),
        disabled: bool = false,
    }
    raises toggle;

    Button {
        style: checkbox_button(&palette, disabled),
        disabled: disabled,
        click => toggle,
        Stack {
            style: checkbox_box(&palette, checked, disabled),
            Svg {
                ..,
                show: checked,
                style: checkbox_mark(&palette, disabled),
                source: Icon::Check.source(),
                fit: PictureFit::Contain
            }
        }
        Text {
            show: !label.is_empty(),
            style: checkbox_label(&palette, disabled),
            text: label
        }
    }
}

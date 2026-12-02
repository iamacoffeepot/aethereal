//! Shared themed chrome widgets for overlay surfaces (`TicketBar`, session panels, and toolbars), built on
//! [`aethereal_ui::widget!`] and [`Palette`].
//!
//! Each control takes a [`Palette`] and (where interactive) a [`Tone`], resolving surface, border, and ink colours in
//! one place so overlay views do not repeat inline `Button`/`Row`/`TextInput` trees and per-control colour getters.

use crate::colour::{Ink, Palette, Surface};
use crate::widgets::Grip;
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

/// How opaque a [`GripBar`]'s handle is drawn, matching `Overlay`'s console grip.
const HANDLE_OPACITY: f32 = 0.35;

pub(super) fn pad(left: f32, right: f32, top: f32, bottom: f32) -> Edges<Space> {
    Edges {
        left: Space::Pixels(left),
        right: Space::Pixels(right),
        top: Space::Pixels(top),
        bottom: Space::Pixels(bottom),
    }
}

fn margin(left: f32, right: f32, top: f32, bottom: f32) -> Edges<Length> {
    Edges {
        left: Length::Pixels(left),
        right: Length::Pixels(right),
        top: Length::Pixels(top),
        bottom: Length::Pixels(bottom),
    }
}

pub(super) fn gap(columns: f32, rows: f32) -> Gap {
    Gap { rows: Space::Pixels(rows), columns: Space::Pixels(columns) }
}

pub(super) fn border_of(palette: &Palette, ink: Ink) -> Border {
    palette.border(ink)
}

/// Visual tone for themed chrome buttons and chips, mapped through [`Palette`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// Default neutral button: inset surface, divider border, primary text.
    #[default]
    Neutral,
    /// Quiet neutral button: inset surface, divider border, dim text.
    Muted,
    /// Highlighted toggle whose label stays primary text: raised surface, divider border, primary text.
    Raised,
    /// Active tool/mode button: raised surface, lichen border, primary text.
    Selected,
    /// Active tab, chip, or primary CTA: raised surface, lichen border, lichen text.
    Active,
    /// Quiet accent highlight (e.g. unread replies): inset surface, lichen border, lichen text.
    Accent,
    /// Caution / pinned / frozen highlight: raised surface, mark border, mark text.
    Mark,
    /// Subtle warning text on an inset surface: inset surface, divider border, mark text.
    Warn,
    /// Subtle error text on an inset surface: inset surface, divider border, error text.
    ErrorText,
    /// Destructive action: inset surface, error border, error text.
    Danger,
    /// Idle chip resting on a deep surface: deepest surface, divider border, dim text.
    Chip,
    /// Accent chip resting on a deep surface (e.g. inline `+`): deepest surface, divider border, lichen text.
    ChipAccent,
    /// Elevated sheet button (e.g. lightbox close): sheet surface, lichen border, primary text.
    Sheet,
}

impl Tone {
    /// Picks `on` when `active` is true and `off` otherwise.
    #[must_use]
    pub const fn when(active: bool, on: Self, off: Self) -> Self {
        if active {
            on
        } else {
            off
        }
    }

    /// [`Tone::Raised`] when `active` is true, [`Tone::Neutral`] otherwise.
    #[must_use]
    pub const fn raised_if(active: bool) -> Self {
        Self::when(active, Self::Raised, Self::Neutral)
    }

    /// [`Tone::Active`] when `active` is true, [`Tone::Neutral`] otherwise.
    #[must_use]
    pub const fn active_if(active: bool) -> Self {
        Self::when(active, Self::Active, Self::Neutral)
    }

    /// [`Tone::Selected`] when `active` is true, [`Tone::Neutral`] otherwise.
    #[must_use]
    pub const fn selected_if(active: bool) -> Self {
        Self::when(active, Self::Selected, Self::Neutral)
    }

    /// [`Tone::Active`] when `active` is true, [`Tone::Chip`] otherwise.
    #[must_use]
    pub const fn chip_if(active: bool) -> Self {
        Self::when(active, Self::Active, Self::Chip)
    }

    /// Surface fill for this tone under `palette`.
    #[must_use]
    pub fn background(self, palette: &Palette) -> Colour {
        let surface = match self {
            Self::Neutral | Self::Muted | Self::Accent | Self::Warn | Self::ErrorText | Self::Danger => Surface::Inset,
            Self::Raised | Self::Selected | Self::Active | Self::Mark => Surface::Raised,
            Self::Chip | Self::ChipAccent => Surface::Deepest,
            Self::Sheet => Surface::Sheet,
        };
        palette.surface(surface)
    }

    /// 1px border for this tone under `palette`.
    #[must_use]
    pub fn border(self, palette: &Palette) -> Border {
        let ink = match self {
            Self::Neutral
            | Self::Muted
            | Self::Raised
            | Self::Warn
            | Self::ErrorText
            | Self::Chip
            | Self::ChipAccent => Ink::Divider,
            Self::Selected | Self::Active | Self::Accent | Self::Sheet => Ink::Lichen,
            Self::Mark => Ink::Mark,
            Self::Danger => Ink::Error,
        };
        border_of(palette, ink)
    }

    /// Label ink for this tone under `palette`.
    #[must_use]
    pub fn ink(self, palette: &Palette) -> Colour {
        let ink = match self {
            Self::Neutral | Self::Raised | Self::Selected | Self::Sheet => Ink::Text,
            Self::Muted | Self::Chip => Ink::Dim,
            Self::Active | Self::Accent | Self::ChipAccent => Ink::Lichen,
            Self::Mark | Self::Warn => Ink::Mark,
            Self::ErrorText | Self::Danger => Ink::Error,
        };
        palette.ink(ink)
    }
}

aethereal_ui::style! {
    chrome_wrap { shrink: 0.0 }
    chrome_grow { grow: 1.0, align_items: Alignment::Stretch }
    pub chrome_full_width { width: Length::Share(1.0), align_items: Alignment::Stretch }
    chrome_label_sm { font: Font::Mono, font_size: 12.0, shrink: 0.0, text_flow: Flow::Unbroken }
    chrome_label_md { font: Font::Mono, font_size: 13.0, shrink: 0.0, text_flow: Flow::Unbroken }
    chrome_input_md { font: Font::Mono, font_size: 13.0, width: Length::Share(1.0), grow: 1.0 }
    chrome_input_sm { font: Font::Mono, font_size: 12.0, width: Length::Share(1.0), grow: 1.0 }

    chrome_btn {
        radius: 4.0,
        padding: pad(9.0, 9.0, 4.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    chrome_cta_btn {
        radius: 4.0,
        padding: pad(14.0, 14.0, 5.0, 5.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    chrome_chip {
        radius: 10.0,
        padding: pad(8.0, 8.0, 2.0, 2.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    chrome_chip_group {
        radius: 10.0,
        padding: pad(4.0, 4.0, 1.0, 1.0),
        gap: gap(1.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    chrome_chip_inner {
        radius: 8.0,
        padding: pad(4.0, 4.0, 1.0, 1.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    chrome_chip_input_pill {
        radius: 10.0,
        padding: pad(8.0, 4.0, 1.0, 1.0),
        gap: gap(3.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    chrome_chip_input_field {
        width: Length::Pixels(96.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    chrome_tag_badge {
        radius: 9.0,
        padding: pad(7.0, 7.0, 1.0, 1.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    chrome_input_box {
        width: Length::Share(1.0),
        grow: 1.0,
        radius: 4.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        align_items: Alignment::Stretch,
    }
    chrome_grip_wrap {
        width: Length::Share(1.0),
        shrink: 0.0,
    }
    chrome_grip_bar {
        width: Length::Share(1.0),
        height: Length::Pixels(10.0),
        shrink: 0.0,
    }
    chrome_rule_h {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
    }
    pub chrome_rule_h_spaced {
        width: Length::Share(1.0),
        margin: margin(0.0, 0.0, 3.0, 3.0),
    }
    chrome_rule_v {
        width: Length::Pixels(1.0),
        height: Length::Pixels(18.0),
        margin: margin(3.0, 3.0, 0.0, 0.0),
        shrink: 0.0,
    }
}

aethereal_ui::widget! {
    /// A compact themed action or toggle button with an unbroken 12px monospace label.
    pub struct ChromeButton {
        palette: Palette,
        tone: Tone,
        text: String,
    }
    raises click;

    Row { style: chrome_wrap,
        Button {
            style: chrome_btn {
                background: tone.background(&palette),
                border: tone.border(&palette),
            },
            click => click,
            Text { style: chrome_label_sm { colour: tone.ink(&palette) }, "{text}" }
        }
    }
}

aethereal_ui::widget! {
    /// A body-sized (13px) themed tab or header button with an unbroken monospace label.
    pub struct ChromeTab {
        palette: Palette,
        tone: Tone,
        text: String,
    }
    raises click;

    Row { style: chrome_wrap,
        Button {
            style: chrome_btn {
                background: tone.background(&palette),
                border: tone.border(&palette),
            },
            click => click,
            Text { style: chrome_label_md { colour: tone.ink(&palette) }, "{text}" }
        }
    }
}

aethereal_ui::widget! {
    /// A prominent primary call-to-action button with wider horizontal padding.
    pub struct PrimaryButton {
        palette: Palette,
        tone: Tone,
        text: String,
    }
    raises click;

    Row { style: chrome_wrap,
        Button {
            style: chrome_cta_btn {
                background: tone.background(&palette),
                border: tone.border(&palette),
            },
            click => click,
            Text { style: chrome_label_md { colour: tone.ink(&palette) }, "{text}" }
        }
    }
}

aethereal_ui::widget! {
    /// A rounded pill button for removable tag pills, filters, and inline `+` triggers.
    pub struct ChipButton {
        palette: Palette,
        tone: Tone,
        text: String,
    }
    raises click;

    Row { style: chrome_wrap,
        Button {
            style: chrome_chip {
                background: tone.background(&palette),
                border: tone.border(&palette),
            },
            click => click,
            Text { style: chrome_label_sm { colour: tone.ink(&palette) }, "{text}" }
        }
    }
}

aethereal_ui::widget! {
    /// A reusable tag suggestion chip (`+ label`) with an optional `×` forget button when `removable` is true.
    pub struct TagChip {
        palette: Palette,
        label: String,
        removable: bool,
    }
    raises select, remove;

    Row { style: chrome_wrap,
        Row {
            style: chrome_chip_group {
                background: palette.surface(Surface::Deepest),
                border: border_of(&palette, Ink::Divider),
            },
            Button {
                style: chrome_chip_inner { background: Colour::CLEAR },
                click => select,
                Text { style: chrome_label_sm { colour: palette.ink(Ink::Dim) }, "+ {label}" }
            }
            Button {
                show: removable,
                style: chrome_chip_inner { background: Colour::CLEAR },
                click => remove,
                Text { style: chrome_label_sm { colour: palette.ink(Ink::Error) }, "×" }
            }
        }
    }
}

aethereal_ui::widget! {
    /// A read-only rounded tag pill rendered inside list rows and summaries.
    pub struct TagBadge {
        palette: Palette,
        text: String,
    }

    Row { style: chrome_wrap,
        Row {
            style: chrome_tag_badge {
                background: palette.surface(Surface::Deepest),
                border: border_of(&palette, Ink::Lichen),
            },
            Text { style: chrome_label_sm { colour: palette.ink(Ink::Lichen) }, "{text}" }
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

    Row { style: chrome_wrap,
        Row {
            style: chrome_chip_input_pill {
                background: palette.surface(Surface::Inset),
                border: border_of(&palette, Ink::Lichen),
            },
            Row { style: chrome_chip_input_field,
                TextInput {
                    style: chrome_input_sm { colour: palette.ink(Ink::Input) },
                    text: value,
                    most_lines: 1,
                    enter: Enter::Submits,
                    change => change,
                    submit => submit,
                    blur: Raises::Nothing,
                }
            }
            Button {
                style: chrome_chip_inner { background: Colour::CLEAR },
                click => add,
                Text { style: chrome_label_sm { colour: palette.ink(Ink::Lichen) }, "Add" }
            }
            Button {
                style: chrome_chip_inner { background: Colour::CLEAR },
                click => cancel,
                Text { style: chrome_label_sm { colour: palette.ink(Ink::Dim) }, "×" }
            }
        }
    }
}

aethereal_ui::widget! {
    /// An inset, bordered [`TextInput`] box themed by [`Palette`].
    ///
    /// Defaults to `grow: 1.0` for placement inside a `Row`; pass `style: chrome_full_width` when placing inside a
    /// `Column`.
    pub struct InputBox {
        palette: Palette,
        text: String,
        most_lines: u32,
        enter: Enter,
    }
    raises change, submit;

    Row { style: chrome_grow,
        Row {
            style: chrome_input_box {
                background: palette.surface(Surface::Inset),
                border: border_of(&palette, Ink::Divider),
            },
            TextInput {
                style: chrome_input_md { colour: palette.ink(Ink::Input) },
                text: text,
                most_lines: most_lines,
                enter: enter,
                change => change,
                submit => submit,
                blur: Raises::Nothing,
            }
        }
    }
}

aethereal_ui::widget! {
    /// A full-width 10px resize [`Grip`] themed with the overlay's standard inset surface and handle opacity.
    pub struct GripBar {
        palette: Palette,
    }
    raises change;

    Row { style: chrome_grip_wrap,
        Grip {
            style: chrome_grip_bar {
                background: palette.surface(Surface::Inset),
                colour: Colour { alpha: HANDLE_OPACITY, ..palette.ink(Ink::Dim) },
            },
            change => change,
        }
    }
}

aethereal_ui::widget! {
    /// A 1px horizontal divider tinted with [`Ink::Divider`]. Pass `style: chrome_rule_h_spaced` for extra vertical
    /// breathing room.
    pub struct RuleH {
        palette: Palette,
    }

    Row { style: chrome_full_width,
        Row { style: chrome_rule_h { background: palette.ink(Ink::Divider) } }
    }
}

aethereal_ui::widget! {
    /// A 1px vertical toolbar separator tinted with [`Ink::Divider`].
    pub struct RuleV {
        palette: Palette,
    }

    Row { style: chrome_wrap,
        Row { style: chrome_rule_v { background: palette.ink(Ink::Divider) } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::Theme;

    #[test]
    fn tone_maps_every_semantic_role_to_expected_palette_colours() {
        // Catches mismatched surface/border/ink roles in shared chrome tones across all overlay themes.
        for theme in Theme::ALL {
            let palette = Palette::new(theme);

            assert_eq!(Tone::Neutral.background(&palette), palette.surface(Surface::Inset));
            assert_eq!(Tone::Neutral.border(&palette), border_of(&palette, Ink::Divider));
            assert_eq!(Tone::Neutral.ink(&palette), palette.ink(Ink::Text));

            assert_eq!(Tone::Active.background(&palette), palette.surface(Surface::Raised));
            assert_eq!(Tone::Active.border(&palette), border_of(&palette, Ink::Lichen));
            assert_eq!(Tone::Active.ink(&palette), palette.ink(Ink::Lichen));

            assert_eq!(Tone::Danger.background(&palette), palette.surface(Surface::Inset));
            assert_eq!(Tone::Danger.border(&palette), border_of(&palette, Ink::Error));
            assert_eq!(Tone::Danger.ink(&palette), palette.ink(Ink::Error));

            assert_eq!(Tone::Mark.background(&palette), palette.surface(Surface::Raised));
            assert_eq!(Tone::Mark.border(&palette), border_of(&palette, Ink::Mark));
            assert_eq!(Tone::Mark.ink(&palette), palette.ink(Ink::Mark));

            assert_eq!(Tone::Chip.background(&palette), palette.surface(Surface::Deepest));
            assert_eq!(Tone::Chip.ink(&palette), palette.ink(Ink::Dim));
        }
    }

    #[test]
    fn tone_combinators_select_active_and_idle_states() {
        // Catches inverted boolean predicates in shared toggle tone helpers.
        assert_eq!(Tone::raised_if(true), Tone::Raised);
        assert_eq!(Tone::raised_if(false), Tone::Neutral);
        assert_eq!(Tone::active_if(true), Tone::Active);
        assert_eq!(Tone::active_if(false), Tone::Neutral);
        assert_eq!(Tone::selected_if(true), Tone::Selected);
        assert_eq!(Tone::selected_if(false), Tone::Neutral);
        assert_eq!(Tone::chip_if(true), Tone::Active);
        assert_eq!(Tone::chip_if(false), Tone::Chip);
    }
}

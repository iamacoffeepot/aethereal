//! [`Tone`]: how a pressed control is coloured, its face, its edge, and its label, each a role of the
//! [`Palette`], so a control names its tone and never its colours.

use crate::palette::{Ink, Palette, Surface};
use aethereal_render::text::Colour;
use aethereal_ui::Border;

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
    /// Quiet borderless action (menu items, secondary toolbar actions): clear at rest, fills cleanly on hover/press.
    Ghost,
    /// Disabled action kept in stable layout position: clear at rest, faint ink, zero hover/press shift.
    Disabled,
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
    pub const fn background(self, palette: &Palette) -> Colour {
        let surface = match self {
            Self::Neutral | Self::Muted | Self::Accent | Self::Warn | Self::ErrorText | Self::Danger => Surface::Inset,
            Self::Raised | Self::Selected | Self::Active | Self::Mark => Surface::Raised,
            Self::Chip | Self::ChipAccent => Surface::Deepest,
            Self::Sheet => Surface::Sheet,
            Self::Ghost | Self::Disabled => return Colour::CLEAR,
        };
        palette.surface(surface)
    }

    /// Optional hover fill override for borderless or disabled tones (`None` lets the widget's default hover tint run).
    #[must_use]
    pub const fn hover_background(self, palette: &Palette) -> Option<Colour> {
        match self {
            Self::Ghost => Some(palette.surface(Surface::Hover)),
            Self::Disabled => Some(Colour::CLEAR),
            Self::Neutral
            | Self::Muted
            | Self::Raised
            | Self::Selected
            | Self::Active
            | Self::Accent
            | Self::Mark
            | Self::Warn
            | Self::ErrorText
            | Self::Danger
            | Self::Chip
            | Self::ChipAccent
            | Self::Sheet => None,
        }
    }

    /// Optional press fill override for borderless or disabled tones (`None` lets the widget's default press tint run).
    #[must_use]
    pub const fn press_background(self, palette: &Palette) -> Option<Colour> {
        match self {
            Self::Ghost => Some(palette.surface(Surface::Raised)),
            Self::Disabled => Some(Colour::CLEAR),
            Self::Neutral
            | Self::Muted
            | Self::Raised
            | Self::Selected
            | Self::Active
            | Self::Accent
            | Self::Mark
            | Self::Warn
            | Self::ErrorText
            | Self::Danger
            | Self::Chip
            | Self::ChipAccent
            | Self::Sheet => None,
        }
    }

    /// 1px border for this tone under `palette` (zero-width transparent border for `Ghost` and `Disabled`).
    #[must_use]
    pub const fn border(self, palette: &Palette) -> Border {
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
            Self::Ghost | Self::Disabled => return Border { width: 0.0, colour: Colour::CLEAR },
        };
        palette.border(ink)
    }

    /// The ink its label is drawn in.
    #[must_use]
    pub const fn label(self) -> Ink {
        match self {
            Self::Neutral | Self::Raised | Self::Selected | Self::Sheet | Self::Ghost => Ink::Text,
            Self::Muted | Self::Chip | Self::Disabled => Ink::Dim,
            Self::Active | Self::Accent | Self::ChipAccent => Ink::Lichen,
            Self::Mark | Self::Warn => Ink::Mark,
            Self::ErrorText | Self::Danger => Ink::Error,
        }
    }

    /// Label ink for this tone under `palette`.
    #[must_use]
    pub const fn ink(self, palette: &Palette) -> Colour {
        palette.ink(self.label())
    }

    /// Whether this tone represents a disabled control (`Tone::Disabled`).
    #[must_use]
    pub const fn is_disabled(self) -> bool {
        matches!(self, Self::Disabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Theme;

    #[test]
    fn tone_maps_every_semantic_role_to_expected_palette_colours() {
        // Catches mismatched surface/border/ink roles in shared chrome tones across every theme.
        for theme in Theme::ALL {
            let palette = Palette::new(theme);

            assert_eq!(Tone::Neutral.background(&palette), palette.surface(Surface::Inset));
            assert_eq!(Tone::Neutral.border(&palette), palette.border(Ink::Divider));
            assert_eq!(Tone::Neutral.ink(&palette), palette.ink(Ink::Text));

            assert_eq!(Tone::Active.background(&palette), palette.surface(Surface::Raised));
            assert_eq!(Tone::Active.border(&palette), palette.border(Ink::Lichen));
            assert_eq!(Tone::Active.ink(&palette), palette.ink(Ink::Lichen));

            assert_eq!(Tone::Danger.background(&palette), palette.surface(Surface::Inset));
            assert_eq!(Tone::Danger.border(&palette), palette.border(Ink::Error));
            assert_eq!(Tone::Danger.ink(&palette), palette.ink(Ink::Error));

            assert_eq!(Tone::Mark.background(&palette), palette.surface(Surface::Raised));
            assert_eq!(Tone::Mark.border(&palette), palette.border(Ink::Mark));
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

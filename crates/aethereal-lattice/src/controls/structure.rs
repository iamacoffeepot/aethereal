//! Structural layout controls ([`HeaderBar`] and [`ListRow`]) enforcing consistent alignment, spacing rhythm,
//! trailing slots, and accessible hover/disabled interaction across screens.

use crate::palette::{Ink, Palette, Surface};
use crate::styles::{RADIUS_CONTROL_PIXELS, Spacing, body, body_small, full_width, gap, heading, rule_across};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use aethereal_ui::{Border, Style};

/// Minimum height of a [`ListRow`] in logical pixels, keeping rows comfortable to scan and click.
const LIST_ROW_MIN_HEIGHT_PIXELS: f32 = 32.0;

aethereal_ui::style! {
    header_bar_root: full_width { shrink: 0.0 }
    header_bar_row {
        width: Length::Share(1.0),
        padding: Spacing::pad_xy(Spacing::Md, Spacing::Sm),
        gap: Spacing::Md.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    text_stack {
        grow: 1.0,
        gap: gap(0.0, 2.0),
        align_items: Alignment::Start,
    }
    header_trailing {
        shrink: 0.0,
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
    }
    row_inner {
        width: Length::Share(1.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
    }
    row_trailing {
        shrink: 0.0,
        gap: Spacing::Xs.gap_columns(),
        align_items: Alignment::Center,
    }
}

/// Resolves the interactive container style for a [`ListRow`], preserving identical border width across selected,
/// unselected, and disabled states and letting inherited-backdrop hover shading run over any parent surface.
fn list_row_style(palette: &Palette, selected: bool, disabled: bool) -> Style {
    let (background, border) = if selected && !disabled {
        (palette.surface(Surface::Raised), palette.border(Ink::Lichen))
    } else {
        (Colour::CLEAR, Border { width: 1.0, colour: Colour::CLEAR })
    };
    Style {
        width: Length::Share(1.0),
        min_height: Length::Pixels(LIST_ROW_MIN_HEIGHT_PIXELS),
        padding: Spacing::pad_xy(Spacing::Sm, Spacing::Xs),
        radius: RADIUS_CONTROL_PIXELS,
        align_items: Alignment::Center,
        shrink: 0.0,
        background,
        border,
        transition: Motion::Ease(Transition::fast()),
        ..Style::default()
    }
}

aethereal_ui::widget! {
    /// Standardized header bar with left-aligned title and optional muted subtitle, a right-aligned trailing action
    /// slot populated from its children, and a bottom divider rule.
    #[derive(Debug, Clone, PartialEq)]
    pub struct HeaderBar {
        palette: Palette,
        title: Str,
        subtitle: Str = Str::empty(),
    }

    Column { style: header_bar_root,
        Row { style: header_bar_row,
            Column { style: text_stack,
                Text { style: heading(&palette, Ink::Text), text: title }
                Text { show: !subtitle.is_empty(), style: body_small(&palette, Ink::Dim), text: subtitle }
            }
            Row { show: !children.is_empty(), style: header_trailing, children }
        }
        Row { style: rule_across(&palette) }
    }
}

aethereal_ui::widget! {
    /// Full-width interactive list row with left-aligned title, optional muted subtitle, trailing children slot,
    /// selection highlight, and first-class disabled support.
    #[derive(Debug, Clone, PartialEq)]
    pub struct ListRow {
        palette: Palette,
        title: Str,
        subtitle: Str = Str::empty(),
        selected: bool = false,
        disabled: bool = false,
    }
    raises click;

    Button { style: list_row_style(&palette, selected, disabled), click => click, disabled: disabled,
        Row { style: row_inner,
            Column { style: text_stack,
                Text { style: body(&palette, if disabled { Ink::Dim } else { Ink::Text }), text: title }
                Text { show: !subtitle.is_empty(), style: body_small(&palette, Ink::Dim), text: subtitle }
            }
            Row { show: !children.is_empty(), style: row_trailing, children }
        }
    }
}

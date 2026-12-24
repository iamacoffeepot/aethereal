//! Structural layout controls ([`HeaderBar`] and [`ListRow`]) enforcing consistent alignment, spacing rhythm,
//! trailing slots, and accessible hover/disabled interaction across screens.

use crate::palette::{Ink, Palette, Surface};
use crate::styles::{RADIUS_CONTROL_PIXELS, Spacing, body, body_small, full_width, gap, heading, rule_across};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use aethereal_ui::{Border, Composite, Element, Event, Node, Raising, Segment, Style};

/// Minimum height of a [`ListRow`] in logical pixels, keeping rows comfortable to scan and click.
const LIST_ROW_MIN_HEIGHT_PIXELS: f32 = 32.0;

aethereal_ui::style! {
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
        ..Style::default()
    }
}

/// Standardized header bar with left-aligned title and optional muted subtitle, a right-aligned trailing action slot
/// populated from its children, and a bottom divider rule.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderBar {
    pub palette: Palette,
    pub title: Str,
    pub subtitle: Str,
}

impl Composite for HeaderBar {}

impl Element for HeaderBar {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        Element::styled(self, segment, Style { shrink: 0.0, ..full_width() }, children)
    }

    fn styled(self, segment: Segment, style: Style, children: Vec<Node>) -> Node {
        let Self { palette, title, subtitle } = self;

        let mut titles = Vec::with_capacity(2);
        titles.push(Element::styled(Text::new(title), Segment::Place(0), heading(&palette, Ink::Text), Vec::new()));
        if !subtitle.is_empty() {
            titles.push(Element::styled(
                Text::new(subtitle),
                Segment::Place(1),
                body_small(&palette, Ink::Dim),
                Vec::new(),
            ));
        }

        let mut bar_children = Vec::with_capacity(2);
        bar_children.push(Element::styled(Column, Segment::Place(0), text_stack(), titles));
        if !children.is_empty() {
            bar_children.push(Element::styled(Row, Segment::Place(1), header_trailing(), children));
        }

        let top_row = Element::styled(Row, Segment::Place(0), header_bar_row(), bar_children);
        let divider = Element::styled(Row, Segment::Place(1), rule_across(&palette), Vec::new());

        Element::styled(Column, segment, style, vec![top_row, divider])
    }
}

/// Full-width interactive list row with left-aligned title, optional muted subtitle, trailing children slot,
/// selection highlight, and first-class disabled support.
#[derive(Debug, Clone, PartialEq)]
pub struct ListRow<E> {
    pub palette: Palette,
    pub title: Str,
    pub subtitle: Str,
    pub selected: bool,
    pub disabled: bool,
    pub click: E,
}

impl<E: Event> Raising for ListRow<E> {
    type Event = E;
}

impl<E: Event> Composite for ListRow<E> {}

impl<E: Event> Element for ListRow<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        let style = list_row_style(&self.palette, self.selected, self.disabled);
        Element::styled(self, segment, style, children)
    }

    fn styled(self, segment: Segment, style: Style, children: Vec<Node>) -> Node {
        let Self { palette, title, subtitle, selected: _, disabled, click } = self;
        let title_ink = if disabled {
            Ink::Dim
        } else {
            Ink::Text
        };

        let mut copy = Vec::with_capacity(2);
        copy.push(Element::styled(Text::new(title), Segment::Place(0), body(&palette, title_ink), Vec::new()));
        if !subtitle.is_empty() {
            copy.push(Element::styled(
                Text::new(subtitle),
                Segment::Place(1),
                body_small(&palette, Ink::Dim),
                Vec::new(),
            ));
        }

        let mut inner_children = Vec::with_capacity(2);
        inner_children.push(Element::styled(Column, Segment::Place(0), text_stack(), copy));
        if !children.is_empty() {
            inner_children.push(Element::styled(Row, Segment::Place(1), row_trailing(), children));
        }

        let inner = Element::styled(Row, Segment::Place(0), row_inner(), inner_children);
        Element::styled(Button { click, disabled }, segment, style, vec![inner])
    }
}

//! `Tooltip`: a popup that opens itself (ADR-0056: Popups draw in one top layer per screen). Its first child is its
//! anchor and the rest its content, as a `Popup`'s are; once the pointer has rested on its anchor for its `delay`, its
//! content shows in its screen's top layer, placed against its anchor on its `side`, and it shuts as the pointer leaves
//! its anchor or a press is made.
//!
//! The wait is its own state: its screen waits for it with a `Sleep` job (ADR-0018), numbered by the hover it began
//! for, and a sleep that ends for a hover that has ended, or for one before the hover now, opens nothing.
//!
//! It never takes focus and never blocks the pointer: it is reached over its anchor with a hit that passes the pointer
//! on to what is beneath, which tells its screen the pointer is there over an anchor that is reached by nothing else, and
//! its content lists no hit and nothing Tab reaches.
//!
//! ```text
//! Tooltip {                                    Tooltip::new()
//!     ItemSlot { item: item }                  its anchor
//!     Text { style: tip, "{item.name}" }      its content, shown once the pointer has rested on its anchor
//! }
//! ```

use crate::style::{Border, Edges, Length, Shadow, Space, Style, rgb};
use crate::tree::{Element, Node, Segment};
use crate::widget::{Arrange, Draws, Laid, Layer, Opens, Side, Tip, Widget};
use crate::widgets::{Column, Flow, Stack, Text};
use aethereal_data::Str;
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Font;
use aethereal_window::Cursor;
use core::time::Duration;

/// How long the pointer rests on a tooltip's anchor before it opens, unless it says otherwise: long enough that a
/// pointer passing over a row of slots opens none of them.
pub const DELAY: Duration = Duration::from_millis(500);

/// Content shown on `side` of its anchor once the pointer has rested on the anchor for `delay`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tooltip {
    pub side: Side,
    pub delay: Duration,
}

impl Tooltip {
    /// A tooltip shown below its anchor after [`DELAY`].
    #[must_use]
    pub const fn new() -> Self {
        Self { side: Side::Below, delay: DELAY }
    }

    /// It, shown on `side` of its anchor.
    #[must_use]
    pub const fn side(self, side: Side) -> Self {
        Self { side, ..self }
    }

    /// It, shown once the pointer has rested on its anchor for `delay`.
    #[must_use]
    pub const fn delay(self, delay: Duration) -> Self {
        Self { delay, ..self }
    }

    /// Default elevated high-contrast box style used by the `tooltip:` markup shorthand.
    #[must_use]
    pub fn default_box_style() -> Style {
        Style {
            radius: 6.0,
            padding: Edges {
                left: Space::Pixels(8.0),
                right: Space::Pixels(8.0),
                top: Space::Pixels(4.0),
                bottom: Space::Pixels(4.0),
            },
            background: rgb(28, 30, 36),
            border: Border { width: 1.0, colour: rgb(86, 92, 108) },
            shadow: Some(Shadow::TOOLTIP),
            max_width: Length::Pixels(300.0),
            shrink: 0.0,
            ..Style::default()
        }
    }

    /// Default high-contrast text style paired with [`Self::default_box_style`].
    #[must_use]
    pub fn default_text_style() -> Style {
        Style {
            font: Font::Mono,
            font_size: 12.0,
            colour: rgb(240, 242, 246),
            text_flow: Flow::Wraps,
            ..Style::default()
        }
    }

    /// Wraps `anchor` (already placed at `Segment::Place(0)`) in a [`Tooltip`] when `tip` is non-empty, or a
    /// transparent [`Stack`] when `tip` is empty so the anchor keeps its exact key path and layout without opening an
    /// empty popup.
    #[must_use]
    pub fn wrap(
        segment: Segment,
        side: Side,
        delay: Duration,
        box_style: Style,
        text_style: Style,
        anchor: Node,
        tip: Str,
    ) -> Node {
        if tip.is_empty() {
            return Element::node(Stack, segment, vec![anchor]);
        }
        let label = Element::styled(Text::new(tip), Segment::Place(0), text_style, Vec::new());
        let popup = Element::styled(Column, Segment::Place(1), box_style, vec![label]);

        Element::node(Self { side, delay }, segment, vec![anchor, popup])
    }
}

impl Default for Tooltip {
    fn default() -> Self {
        Self::new()
    }
}

impl Widget for Tooltip {
    type State = Tip;

    fn arrange(&self) -> Arrange {
        Arrange::Popup(Layer { side: self.side, opens: Opens::Rested { delay: self.delay } })
    }

    fn tip(&self, tip: &Tip) -> Tip {
        *tip
    }

    fn tip_to(&self, tip: &mut Tip, to: Tip) {
        *tip = to;
    }

    fn draw(&self, _: &Tip, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn pointer(&self, _: &Tip) -> Pointer {
        Pointer::Passes(Cursor::Default)
    }
}

//! Controls the design system draws (ADR-0060), each laid out by the widget library and drawing into the box it was
//! given (ADR-0056: Your own widgets):
//!
//! - primitives no stock widget draws: [`Tint`], a box filled with its style's colour that the pointer passes through,
//!   where a style's background would block the pointer from what is beneath; [`Grip`], a seam a drag moves; and
//!   [`StatusIcon`], a small [`Shape`] marking a status; and [`paint`], which draws the [`Fill`]s a primitive works out;
//! - themed chrome, written in markup: buttons, chips, tags, inputs, a grip bar, and rules, each taking the
//!   [`Palette`](crate::palette::Palette) and, where it is pressed, a [`Tone`].

mod chrome;
mod grip;
mod icon;
mod tone;

pub use chrome::{
    ChipButton, ChromeButton, ChromeTab, GripBar, InlineTagInput, InputBox, PrimaryButton, RuleH, RuleV, TagBadge,
    TagChip,
};
pub use grip::{Grip, Gripping};
pub use icon::{Shape, StatusIcon};
pub use tone::Tone;

use aethereal_math::Rect2;
use aethereal_render::text::Colour;
use aethereal_ui::{Arrange, Draws, Laid, Quad, Sample, Stateless, Style, Widget};

/// One box a primitive fills, in the window's pixels, and its colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub area: Rect2,
    pub colour: Colour,
}

/// Its box filled with its style's colour, over its style's background, the pointer passing through to what is
/// beneath where its style fills nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tint;

impl Widget for Tint {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        paint(draws, [Fill { area: laid.rect, colour: style.colour }], laid.clip);
    }
}

/// Draws each of `fills` as a square-cornered quad of its colour, cut to `clip`.
pub fn paint(draws: &mut Draws<'_, '_>, fills: impl IntoIterator<Item = Fill>, clip: Rect2) {
    for Fill { area, colour } in fills {
        draws.quad(Quad {
            rect: area,
            clip,
            colour,
            border_width: 0.0,
            border_colour: colour,
            radius: 0.0,
            sample: Sample::Solid,
        });
    }
}

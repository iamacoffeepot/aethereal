//! [`TargetHighlight`]: what marks the elements the composer's pins name, as a browser's inspector marks the target of
//! an anchor: a faint tint over each, inside a crisp outline.

use crate::desk::canvas::INKS;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::Colour;
use aethereal_ui::{Arrange, Draws, Laid, Quad, Raising, Sample, Stateless, Style, Widget};

/// The tint over a pinned element: light enough to read what it covers.
const FILL_ALPHA: f32 = 0.12;
/// The outline's width, in logical pixels.
const BORDER_WIDTH: f32 = 2.0;
/// How far the outline stands off the element, in logical pixels, so it never covers the element's own border.
const OUTSET: f32 = 2.0;
/// The outline's corner radius, in logical pixels.
const RADIUS: f32 = 5.0;

/// Draws a tinted, outlined box over each of `targets`, the shown bounds of every element a pin in the composer names,
/// in the screen's pixels. It is drawn only, and takes no pointer, so the elements beneath stay as usable as ever.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetHighlight {
    pub targets: Vec<Rect2>,
}

impl Raising for TargetHighlight {
    type Event = ();
}

impl Widget for TargetHighlight {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(f32::EPSILON);
        let outset = Vec2::new(OUTSET * scale, OUTSET * scale);
        let lichen = INKS[2];
        for target in &self.targets {
            draws.quad(Quad {
                rect: Rect2 { min: target.min - outset, max: target.max + outset },
                clip: laid.clip,
                colour: Colour { alpha: FILL_ALPHA, ..lichen },
                border_width: BORDER_WIDTH * scale,
                border_colour: lichen,
                radius: RADIUS * scale,
                sample: Sample::Solid,
            });
        }
    }
}

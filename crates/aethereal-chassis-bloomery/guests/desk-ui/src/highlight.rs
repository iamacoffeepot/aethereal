//! [`TargetHighlight`]: what marks the elements the composer's pins name, as a browser's inspector marks the target of
//! an anchor: a faint tint over each, inside a crisp outline hugging its corner radius.

use crate::canvas::INKS;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::Colour;
use aethereal_ui::{Arrange, Draws, Laid, Quad, Raising, Sample, Stateless, Style, Widget};

/// The tint over a pinned element: light enough to read what it covers.
const FILL_ALPHA: f32 = 0.12;
/// The outline's width, in logical pixels.
const BORDER_WIDTH: f32 = 2.0;
/// How far the outline stands off the element, in logical pixels, so it never covers the element's own border.
const OUTSET: f32 = 2.0;
/// Fallback corner radius, in logical pixels, for sharp rectangular elements (`radius == 0.0`).
const DEFAULT_RADIUS: f32 = 3.0;

/// One pinned element's live highlight geometry in screen surface pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HighlightTarget {
    pub rect: Rect2,
    pub radius: f32,
}

/// Draws a tinted, outlined box over each of `targets`, the shown bounds of every element a pin in the composer names,
/// in the screen's pixels. It is drawn only, and takes no pointer, so the elements beneath stay as usable as ever.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetHighlight {
    pub targets: Vec<HighlightTarget>,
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
        let pad = OUTSET * scale;
        let outset = Vec2::new(pad, pad);
        let lichen = INKS[2];
        for target in &self.targets {
            let radius = if target.radius > 0.0 {
                target.radius + pad
            } else {
                DEFAULT_RADIUS * scale
            };
            draws.quad(Quad {
                rect: Rect2 { min: target.rect.min - outset, max: target.rect.max + outset },
                clip: laid.clip,
                colour: Colour { alpha: FILL_ALPHA, ..lichen },
                border_width: BORDER_WIDTH * scale,
                border_colour: lichen,
                radius,
                sample: Sample::Solid,
            });
        }
    }
}

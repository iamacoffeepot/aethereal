//! The [`Math`] widget: renders a parsed LaTeX math expression in 2D using `aethereal-ui`'s native text and quad draws.

use super::layout::layout;
use super::parse::parse;
use crate::Stateless;
use crate::fonts::Measuring;
use crate::input::Raising;
use crate::style::Style;
use crate::widget::{Arrange, Draws, Laid, Offer, Reads, Widget};
use aethereal_data::Str;
use aethereal_math::Vec2;

/// A 2D LaTeX math widget rendered natively with MSDF text runs in `Font::Math`, whatever its style's font, and
/// geometric rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Math {
    pub source: Str,
    pub display: bool,
}

impl Math {
    /// A display-mode equation (`$$...$$`) with stacked big-operator limits and full-size fractions.
    #[must_use]
    pub const fn display(source: Str) -> Self {
        Self { source, display: true }
    }

    /// An inline-mode equation (`$...$`).
    #[must_use]
    pub const fn inline(source: Str) -> Self {
        Self { source, display: false }
    }
}

impl Raising for Math {
    type Event = ();
}

impl Widget for Math {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, style: &Style, measuring: &mut Measuring<'_>, _: Offer) -> Vec2 {
        let scale = measuring.scale();
        let ast = parse(self.source.as_str());
        let boxed = layout(&ast, style.font_size * scale, self.display, measuring);

        Vec2::new(boxed.width.ceil(), boxed.height().ceil())
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let ast = parse(self.source.as_str());
        let boxed = layout(&ast, style.font_size * laid.scale, self.display, draws.measuring());
        let pad_x = if self.display {
            ((laid.content.width() - boxed.width) * 0.5).max(0.0)
        } else {
            0.0
        };
        let origin = Vec2::new(laid.content.min.x + pad_x, laid.content.min.y);
        let clip = laid.clip.intersection(laid.content);
        boxed.paint(origin, clip, style.colour, draws);
    }

    fn reads(&self) -> Reads {
        Reads::Shown
    }

    fn read(&self) -> String {
        String::from(self.source.as_str())
    }
}

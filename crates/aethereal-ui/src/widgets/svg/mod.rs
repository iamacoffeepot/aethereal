//! `Svg`: a mark (ADR-0061), an icon written as a small SVG document, drawn from the multi-channel signed distance
//! field the renderer makes of it, in its style's colour, at any size and turned by any angle, its edges a pixel wide.
//! It measures as a [`Picture`](crate::widgets::Picture) does, its natural size the size its document asks to be drawn
//! at, in logical pixels, and fits its `viewBox` into its content box as `fit` says, centred.
//!
//! The screen asks the renderer for the mark the first time a layout meets its document, waiting a frame for it as it
//! waits for a picture's texture, and releases it once no widget shows it. A document the renderer refuses is logged
//! by the screen, naming what it could not draw, and its widget measures and draws nothing.

#[cfg(test)]
mod tests;

use super::picture::{PictureFit, fitted, measured};
use crate::fonts::Measuring;
use crate::style::Style;
use crate::svg::SvgSource;
use crate::widget::{Arrange, Draws, Laid, MarkDraw, Offer, Stateless, Widget};
use aethereal_math::{Rect2, Vec2};

/// Custom animation channel slot for smooth [`Svg::angle`] transitions when `style.transition` is active.
const ANGLE_SLOT: u16 = 0;

/// The mark `source`, tinted by its style's colour, fitted as `fit` says, and turned by `angle` radians clockwise
/// about its middle. By default it shows nothing, fits as a picture does, and is not turned.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Svg {
    pub source: SvgSource,
    pub fit: PictureFit,
    pub angle: f32,
}

impl Svg {
    /// The least height it takes, in logical pixels, unless its document asks to be drawn shorter: a picture's.
    pub const LEAST: f32 = super::Picture::LEAST;

    /// The mark of `source`, shrunk to fit without enlarging ([`PictureFit::ScaleDown`]), not turned.
    #[must_use]
    pub fn new(source: impl Into<SvgSource>) -> Self {
        Self { source: source.into(), fit: PictureFit::ScaleDown, angle: 0.0 }
    }

    /// It, fitted as `fit` says.
    #[must_use]
    pub fn fit(self, fit: PictureFit) -> Self {
        Self { fit, ..self }
    }

    /// It, turned by `angle` radians clockwise about its middle.
    #[must_use]
    pub fn turned(self, angle: f32) -> Self {
        Self { angle, ..self }
    }

    /// Draws `source` fitted as `fit` says and turned clockwise by `angle` radians in `style.colour` into `draws`.
    ///
    /// Shared by [`Svg`] and custom mark widgets (such as spinning status icons) so mark fitting and UV projection stay
    /// in one place.
    pub fn draw_mark(
        source: &SvgSource,
        fit: PictureFit,
        angle: f32,
        style: &Style,
        laid: &Laid,
        draws: &mut Draws<'_, '_>,
    ) {
        let Some(mark) = draws.measuring().mark(source.id()) else {
            return;
        };
        let content = laid.content;
        let shown = fitted(mark.size * laid.scale, content.size(), fit);
        let boxed = fitted(mark.view_box, shown, PictureFit::Contain);
        let at = content.min + (content.size() - boxed) * 0.5;
        let uv = mark.view_box_uv();
        let reach = uv.size();
        let per_uv = Vec2::new(boxed.x / reach.x.max(f32::MIN_POSITIVE), boxed.y / reach.y.max(f32::MIN_POSITIVE));
        let before = Vec2::new(uv.min.x * per_uv.x, uv.min.y * per_uv.y);
        let after = Vec2::new((1.0 - uv.max.x) * per_uv.x, (1.0 - uv.max.y) * per_uv.y);
        draws.mark(MarkDraw {
            svg: source.id(),
            rect: Rect2 { min: at - before, max: at + boxed + after },
            view_box: uv,
            pivot: at + boxed * 0.5,
            angle,
            span: mark.range * 2.0,
            clip: laid.clip,
            colour: style.colour,
        });
    }

    /// The size its document asks to be drawn at, in pixels at `measuring`'s scale: nothing while its mark is not
    /// made, or was refused.
    fn natural(&self, measuring: &Measuring<'_>) -> Vec2 {
        measuring.mark(self.source.id()).map_or(Vec2::ZERO, |mark| mark.size * measuring.scale())
    }
}

impl Widget for Svg {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    /// Its angle is drawing's alone: a mark turned every frame is not laid out again.
    fn same_layout(&self, other: &Self) -> bool {
        self.source == other.source && self.fit == other.fit
    }

    /// As a picture of the size its document asks to be drawn at measures.
    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let natural = self.natural(measuring);

        measured(natural, Self::LEAST * measuring.scale(), self.fit, offer)
    }

    fn least(&self, _: &Style, measuring: &mut Measuring<'_>) -> Vec2 {
        Vec2::new(0.0, self.natural(measuring).y.min(Self::LEAST * measuring.scale()))
    }

    fn svg_source(&self) -> Option<&SvgSource> {
        Some(&self.source)
    }

    /// The `viewBox` within its content box, fitted as its size asks and then into the `viewBox`'s own proportions,
    /// centred, the field's quad reaching past it as far as the field does.
    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let angle = if style.transition.is_instant() {
            self.angle
        } else {
            draws.animate_scalar(ANGLE_SLOT, self.angle, style.transition)
        };
        Self::draw_mark(&self.source, self.fit, angle, style, laid, draws);
    }
}

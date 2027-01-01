//! `Picture`: an image from pixels the caller decoded, drawn from a texture its screen makes of them (ADR-0056:
//! Pictures). By default (`PictureFit::ScaleDown`), its content is the image's size in logical pixels, shrunk to the
//! width it is offered with its height in proportion and never enlarged; with `PictureFit::Contain`, it scales up or
//! down proportionally to fill its content box, centred. It is never shorter than [`Picture::LEAST`], or its image's
//! own height when that is less, so a transcript of pictures alone still bounds how many fill its view.
//!
//! The screen makes the texture the first time a layout meets the picture, waiting a frame for it as it waits for a
//! font's metrics, and releases it once no widget shows it.

#[cfg(test)]
mod tests;

use crate::fonts::Measuring;
use crate::pixels::Pixels;
use crate::style::Style;
use crate::widget::{Arrange, Draws, Laid, Offer, Offered, Quad, Sample, Slices, Stateless, Widget};
use aethereal_math::{Rect2, Vec2};

/// How a [`Picture`] or [`ViewportTexture`](crate::widgets::ViewportTexture) fits inside its content box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PictureFit {
    /// Scales down to fit within its box, never enlarging past its natural pixel size.
    #[default]
    ScaleDown,
    /// Scales up or down to fill as much of its box as possible while keeping its proportions.
    Contain,
    /// Stretches to fill the entire content box without letterboxing.
    Fill,
}

/// The image `pixels`, tinted by its style's colour and fitted as `fit` says.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub pixels: Pixels,
    pub fit: PictureFit,
}

impl Picture {
    /// The least height a picture takes, in logical pixels, unless its image is shorter.
    pub const LEAST: f32 = 16.0;

    /// A picture of `pixels` that shrinks to fit without enlarging ([`PictureFit::ScaleDown`]).
    #[must_use]
    pub const fn new(pixels: Pixels) -> Self {
        Self { pixels, fit: PictureFit::ScaleDown }
    }

    /// Its image's size, in pixels at `scale`.
    fn natural(&self, scale: f32) -> Vec2 {
        let (width, height) = self.pixels.size();
        // A picture's sides are at most 8192, which an f32 holds exactly.
        #[allow(clippy::cast_precision_loss)]
        let size = Vec2::new(width as f32, height as f32);

        size * scale
    }

    /// The least height it takes at `scale`.
    fn least_height(&self, scale: f32) -> f32 {
        self.natural(scale).y.min(Self::LEAST * scale)
    }
}

/// `natural`, scaled to fit within `room` according to `fit`.
pub fn fitted(natural: Vec2, room: Vec2, fit: PictureFit) -> Vec2 {
    if fit == PictureFit::Fill {
        return Vec2::new(room.x.max(0.0), room.y.max(0.0));
    }
    let across = room.x / natural.x.max(f32::MIN_POSITIVE);
    let down = room.y / natural.y.max(f32::MIN_POSITIVE);
    let ratio = match fit {
        PictureFit::ScaleDown => across.min(down).clamp(0.0, 1.0),
        PictureFit::Contain => across.min(down).max(0.0),
        PictureFit::Fill => 1.0,
    };

    natural * ratio
}

/// What an image `natural` across and down measures within `offer`, fitted as `fit` says: shrunk to the width offered
/// with its height in proportion, never shorter than `least` or its own height when that is less, and, when
/// [`PictureFit::Contain`] is offered an exact box, that box, so draw can fill it proportionally. A [`Picture`]
/// measures so, and an [`Svg`](crate::widgets::Svg) as its document asks to be drawn.
pub fn measured(natural: Vec2, least: f32, fit: PictureFit, offer: Offer) -> Vec2 {
    if matches!(fit, PictureFit::Contain | PictureFit::Fill)
        && let (Offered::Exactly(width), Offered::Exactly(height)) = (offer.width, offer.height)
    {
        return Vec2::new(width.max(0.0), height.max(0.0));
    }
    let width = match offer.width {
        Offered::Exactly(width) | Offered::AtMost(width) => match fit {
            PictureFit::ScaleDown => width.min(natural.x),
            PictureFit::Contain | PictureFit::Fill => width,
        },
        Offered::MinContent => natural.x.min(least),
        Offered::MaxContent => natural.x,
    };
    let room_y = match offer.height {
        Offered::Exactly(height) | Offered::AtMost(height) => height.max(0.0),
        Offered::MinContent | Offered::MaxContent => match fit {
            PictureFit::ScaleDown | PictureFit::Fill => natural.y,
            PictureFit::Contain => f32::MAX,
        },
    };
    let sized = fitted(natural, Vec2::new(width.max(0.0), room_y), fit);

    Vec2::new(sized.x, sized.y.max(natural.y.min(least)))
}

impl Widget for Picture {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn picture(&self) -> Option<&Pixels> {
        Some(&self.pixels)
    }

    /// Its image's size, shrunk to the width offered with its height in proportion, never shorter than its least;
    /// when [`PictureFit::Contain`] is offered an exact box, it claims that box so draw can fill it proportionally.
    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let scale = measuring.scale();

        measured(self.natural(scale), Self::LEAST * scale, self.fit, offer)
    }

    fn least(&self, _: &Style, measuring: &mut Measuring<'_>) -> Vec2 {
        Vec2::new(0.0, self.least_height(measuring.scale()))
    }

    /// The whole image, within its content box, its proportions kept, centred.
    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let content = laid.content;
        let shown = fitted(self.natural(laid.scale), content.size(), self.fit);
        let at = content.min + (content.size() - shown) * 0.5;
        draws.quad(Quad {
            rect: Rect2 { min: at, max: at + shown },
            clip: laid.clip,
            colour: style.colour,
            border_width: 0.0,
            border_colour: style.colour,
            radius: style.radius * laid.scale,
            sample: Sample::Picture {
                picture: self.pixels.id(),
                uv: Rect2 { min: Vec2::ZERO, max: Vec2::new(1.0, 1.0) },
                slices: Slices::NONE,
            },
        });
    }
}

//! `ViewportTexture`: a zero-copy GPU texture presentation widget for live offscreen frames (such as an isolated
//! Environment texture in `EnvPreview` or a full-window viewport switch).
//!
//! When `texture` is `Some(id)`, it emits one textured quad over its laid-out content box using [`PictureFit`]
//! (`Contain`, `Fill`, or `ScaleDown`). When `texture` is `None`, it emits zero draw commands so callers can mount
//! the widget unconditionally before a GPU texture arrives.

use crate::fonts::Measuring;
use crate::style::Style;
use crate::widget::{Arrange, Draws, Laid, Offer, Offered, Quad, Sample, Slices, Stateless, Widget};
use crate::widgets::picture::{PictureFit, fitted, measured};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::texture::TextureId;

/// Displays an optional GPU [`TextureId`] inside its content box without copying pixels through CPU memory.
///
/// When `width_pixels` and `height_pixels` are both non-zero, [`PictureFit::Contain`] and [`PictureFit::ScaleDown`]
/// preserve the source aspect ratio centered within the content box; when either dimension is zero, or when `fit` is
/// [`PictureFit::Fill`], the texture spans the full content box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewportTexture {
    pub texture: Option<TextureId>,
    pub width_pixels: u32,
    pub height_pixels: u32,
    pub fit: PictureFit,
}

impl ViewportTexture {
    /// Creates a [`ViewportTexture`] showing `texture` stretched across its content box ([`PictureFit::Fill`]).
    #[must_use]
    pub const fn new(texture: Option<TextureId>) -> Self {
        Self { texture, width_pixels: 0, height_pixels: 0, fit: PictureFit::Fill }
    }

    /// Creates a [`ViewportTexture`] with known source pixel dimensions, fitted proportionally
    /// ([`PictureFit::Contain`]).
    #[must_use]
    pub const fn sized(texture: Option<TextureId>, width_pixels: u32, height_pixels: u32) -> Self {
        Self { texture, width_pixels, height_pixels, fit: PictureFit::Contain }
    }

    /// Sets how the texture fits inside its content box.
    #[must_use]
    pub const fn with_fit(mut self, fit: PictureFit) -> Self {
        self.fit = fit;

        self
    }

    /// Source texture size in physical pixels when both dimensions are known.
    fn natural_size(&self) -> Option<Vec2> {
        if self.width_pixels == 0 || self.height_pixels == 0 {
            return None;
        }
        // Offscreen texture dimensions are capped at 4096 pixels, which f32 represents exactly.
        #[allow(clippy::cast_precision_loss)]
        Some(Vec2::new(self.width_pixels as f32, self.height_pixels as f32))
    }
}

impl Widget for ViewportTexture {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        if let Some(natural) = self.natural_size() {
            return measured(natural, 1.0, self.fit, offer);
        }

        let width = match offer.width {
            Offered::Exactly(width) | Offered::AtMost(width) => width.max(0.0),
            Offered::MinContent | Offered::MaxContent => 0.0,
        };
        let height = match offer.height {
            Offered::Exactly(height) | Offered::AtMost(height) => height.max(0.0),
            Offered::MinContent | Offered::MaxContent => 0.0,
        };
        let _ = measuring.scale();

        Vec2::new(width, height)
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let Some(texture) = self.texture else {
            return;
        };

        let content = laid.content;
        let rect = match (self.fit, self.natural_size()) {
            (PictureFit::Fill, _) | (_, None) => content,
            (fit, Some(natural)) => {
                let shown = fitted(natural, content.size(), fit);
                let origin = content.min + (content.size() - shown) * 0.5;

                Rect2 { min: origin, max: origin + shown }
            }
        };

        draws.quad(Quad {
            rect,
            clip: laid.clip,
            colour: style.colour,
            border_width: 0.0,
            border_colour: style.colour,
            radius: style.radius * laid.scale,
            sample: Sample::Texture {
                texture,
                uv: Rect2 { min: Vec2::ZERO, max: Vec2::new(1.0, 1.0) },
                slices: Slices::NONE,
            },
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(test)]
mod tests {
    use super::ViewportTexture;
    use crate::fonts::{Fonts, Texts};
    use crate::style::Style;
    use crate::widget::{Draws, Focused, Laid, Lit, Piece, Sample, Slices, Span, Stateless, Widget};
    use crate::widgets::PictureFit;
    use aethereal_math::{Rect2, Vec2};
    use aethereal_render::texture::TextureId;

    fn draw_pieces(widget: &ViewportTexture, size: Vec2) -> Vec<Piece> {
        let fonts = Fonts::default();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let rect = Rect2::from_origin_size(Vec2::ZERO, size);
        let laid = Laid { rect, content: rect, clip: rect, extent: Vec2::ZERO, bar: Span::WHOLE, scale: 1.0 };
        let mut pieces = Vec::new();
        Widget::draw(
            widget,
            &Stateless,
            &Style::default(),
            &laid,
            &mut Draws::new(&mut pieces, &mut measuring, Focused::No, Lit::No),
        );

        pieces
    }

    #[test]
    fn emits_exact_texture_quad_when_texture_is_present() {
        // Catches ViewportTexture dropping the TextureId, corrupting full-frame UVs, or applying unwanted nine-slices.
        let texture = TextureId::for_test(42);
        let widget = ViewportTexture::new(Some(texture));
        let pieces = draw_pieces(&widget, Vec2::new(640.0, 360.0));

        let [Piece::Quad(quad)] = pieces.as_slice() else {
            panic!("expected exactly one quad draw piece, got {pieces:?}");
        };
        assert_eq!(quad.rect, Rect2 { min: Vec2::ZERO, max: Vec2::new(640.0, 360.0) });
        assert_eq!(
            quad.sample,
            Sample::Texture { texture, uv: Rect2 { min: Vec2::ZERO, max: Vec2::new(1.0, 1.0) }, slices: Slices::NONE }
        );
    }

    #[test]
    fn emits_zero_draw_commands_when_texture_is_none() {
        // Catches ViewportTexture emitting a solid fallback or placeholder quad before an offscreen texture arrives.
        let widget = ViewportTexture::new(None);
        let pieces = draw_pieces(&widget, Vec2::new(640.0, 360.0));

        assert!(pieces.is_empty(), "expected zero draw pieces for None texture, got {pieces:?}");
    }

    #[test]
    fn contain_preserves_aspect_ratio_centered_and_fill_stretches_to_box() {
        // Catches Contain distorting non-matching viewport aspect ratios or Fill failing to stretch edge-to-edge.
        let texture = TextureId::for_test(7);
        let contained = ViewportTexture::sized(Some(texture), 1280, 720).with_fit(PictureFit::Contain);
        let contained_pieces = draw_pieces(&contained, Vec2::new(640.0, 640.0));
        let [Piece::Quad(contained_quad)] = contained_pieces.as_slice() else {
            panic!("expected one quad for Contain");
        };
        assert_eq!(contained_quad.rect, Rect2 { min: Vec2::new(0.0, 140.0), max: Vec2::new(640.0, 500.0) });

        let filled = contained.with_fit(PictureFit::Fill);
        let filled_pieces = draw_pieces(&filled, Vec2::new(640.0, 640.0));
        let [Piece::Quad(filled_quad)] = filled_pieces.as_slice() else {
            panic!("expected one quad for Fill");
        };
        assert_eq!(filled_quad.rect, Rect2 { min: Vec2::ZERO, max: Vec2::new(640.0, 640.0) });
    }
}

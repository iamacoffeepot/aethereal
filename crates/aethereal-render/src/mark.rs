//! Marks (ADR-0061): an icon or a glyph-like shape, written as a small SVG document, made into a texture of its
//! multi-channel signed distance field by the generator text's glyphs are made by (ADR-0052), and drawn at any size and
//! turn in one colour. What is asked and answered is here; the reading of the SVG, the field, and the texture are the
//! render root's.
//!
//! A mark is a silhouette: every shape it fills is one filled outline, drawn in the colour it is tinted at draw time.
//! What the SVG asks for that a silhouette cannot show (a stroke, a gradient, a filter, a mask, a clip, text, a style
//! sheet) is refused, naming it, never left out.

use crate::font::DEFAULT_PADDING;
use crate::texture::TextureId;
use aethereal_actor::Utf8;
use aethereal_data::{Bound, Plain};
use aethereal_math::{Rect2, Vec2};

/// The most bytes a mark's SVG may take: far past any icon, and bounding the time its field takes.
pub const MOST_MARK_BYTES: u64 = 64 * 1024;

/// How many texels a mark's field is across the longer side of its `viewBox`: an icon's corners stay sharp drawn from
/// it at 512 pixels, and its edges stay one pixel wide drawn at 12.
pub const MARK_FIELD_SIZE: u32 = 64;

/// How many texels a mark's field reaches past its `viewBox` on every side, and past its outline from 0.5 to 0 and to
/// 1: a glyph's padding (ADR-0052).
pub const MARK_PADDING: u32 = DEFAULT_PADDING;

/// Asks the renderer for a mark of `svg`, the text of an SVG document of at most [`MOST_MARK_BYTES`]. It is a blob of
/// text, as a document may be longer than one piece of mail holds, proven UTF-8 as it was written, so the renderer
/// reads it with no check (ADR-0062). Answered with [`Marked`] once its field is made, off the render root's turn.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.create_mark")]
pub struct CreateMark {
    pub svg: Utf8,
}

/// What the renderer answers [`CreateMark`] with: the mark, or why it was not made.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.marked")]
pub enum Marked {
    Made(MarkMade),
    Refused(MarkRefused),
}

/// A mark made: `texture`, an [`Rgba8`](crate::texture::TextureFormat::Rgba8) texture `width` by `height` texels whose
/// red, green, and blue are the field, its alpha opaque, released as any texture is
/// ([`Release::Texture`](crate::Release::Texture)) by the actor that asked for it. The field covers the `viewBox`,
/// `view_box` across and down in the document's units, at `field_size` texels across its longer side, and reaches
/// `range` texels past it on every side; each channel is 0.5 on the outline, and 0 and 1 at `range` texels outside and
/// inside. `size` is the size the document asks to be drawn at, in logical pixels: its `width` and `height`, or its
/// `viewBox`'s.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.render.mark_made")]
pub struct MarkMade {
    pub texture: TextureId,
    pub view_box: Vec2,
    pub size: Vec2,
    pub width: u32,
    pub height: u32,
    pub field_size: u32,
    pub range: f32,
}

impl MarkMade {
    /// Where the `viewBox` lies in the texture, from 0 to 1 across and down: inside it by `range` texels on every side.
    pub fn view_box_uv(&self) -> Rect2 {
        // A field's sides are a few hundred texels at most, which an f32 holds exactly.
        #[allow(clippy::cast_precision_loss)]
        let (across, down) = (self.width.max(1) as f32, self.height.max(1) as f32);
        let longer = self.view_box.x.max(self.view_box.y).max(f32::MIN_POSITIVE);
        #[allow(clippy::cast_precision_loss)]
        let inside = self.view_box * (self.field_size as f32 / longer);
        let start = self.range;
        let min = Vec2::new(start / across, start / down);
        let max = Vec2::new((start + inside.x) / across, (start + inside.y) / down);

        Rect2 { min, max }
    }
}

/// Why a mark was not made. Nothing an SVG asks for is ever dropped without a word: what the mark cannot draw as it is
/// asked is refused here, named.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.mark_refused")]
pub enum MarkRefused {
    /// The document is `bytes` long, past the `most` a mark may take.
    TooLarge { bytes: u64, most: u64 },
    /// Its elements nest more than `most` deep.
    TooDeep { most: u32 },
    /// Its outline has more than `most` curves and lines, past what one field is made from in good time.
    TooComplex { most: u32 },
    /// It is not well-formed XML: what the reader said.
    MalformedXml(String),
    /// Its `svg` element has no `viewBox`, which says what part of its plane the mark is.
    MissingViewBox,
    /// Its `viewBox` is not four numbers with a positive width and height: the value.
    InvalidViewBox(String),
    /// It fills nothing: no shape, or every shape unfilled.
    EmptyMark,
    /// An element a silhouette cannot draw as asked, or one the reader does not know: its name.
    UnsupportedElement(String),
    /// An attribute, or a value of one, a silhouette cannot draw as asked: the attribute, with its value.
    UnsupportedAttribute(String),
    /// A value of an attribute the reader draws that does not read as the attribute's kind of value: the attribute,
    /// with its value.
    InvalidAttribute(String),
    /// A path's `d` that does not read as path data: where it went wrong.
    InvalidPath(String),
    /// The field could not be made of the outline: why.
    GenerationFailed(String),
}

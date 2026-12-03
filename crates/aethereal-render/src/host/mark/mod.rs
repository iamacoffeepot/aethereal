//! Marks as the render root makes them (ADR-0061): a mark's SVG read strictly into one filled outline, then the
//! outline's multi-channel signed distance field generated as a glyph's is (ADR-0052), laid on a canvas that covers the
//! `viewBox` exactly, [`MARK_PADDING`] texels past it on every side, so that where the field lies is known from the
//! `viewBox` alone.
//!
//! ```text
//! SVG bytes ──> svg::read ──> Document { outline, view_box, size } ──> msdf::generate ──> laid on the canvas ──> RGBA
//! ```

#[cfg(test)]
mod path_tests;
#[cfg(test)]
mod svg_tests;
#[cfg(test)]
mod tests;

mod colour;
pub mod generate;
pub mod path;
pub mod svg;
mod transform;

use crate::font::msdf::{self, Msdf};
use crate::font::outline::Outline;
use crate::mark::{MARK_FIELD_SIZE, MARK_PADDING, MOST_MARK_BYTES, MarkRefused};
use aethereal_math::Vec2;
use core::str;

/// A mark's document, read: its outline in the document's units, from the `viewBox`'s top left, `x` right and `y` up,
/// so the `viewBox` lies from `0` to `view_box.x` across and from `0` down to `-view_box.y`; the `viewBox`'s size; and
/// the size the document asks to be drawn at, in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub outline: Outline,
    pub view_box: Vec2,
    pub size: Vec2,
}

/// A mark's field, made: `width` by `height` texels of red, green, blue, and an opaque alpha, row by row from the top,
/// the `viewBox` `view_box` across and down at [`MARK_FIELD_SIZE`] texels across its longer side, [`MARK_PADDING`]
/// texels in from every edge; and the size the document asks to be drawn at.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub view_box: Vec2,
    pub size: Vec2,
}

/// The field of the mark `svg` is, made as the render root makes it.
///
/// # Errors
///
/// Why it was refused: bytes past [`MOST_MARK_BYTES`], not UTF-8, or what [`svg::read`] and [`field`] refuse.
pub fn make(svg: &[u8]) -> Result<Field, MarkRefused> {
    let bytes = svg.len() as u64;
    if bytes > MOST_MARK_BYTES {
        return Err(MarkRefused::TooLarge { bytes, most: MOST_MARK_BYTES });
    }
    let text = str::from_utf8(svg).map_err(|why| MarkRefused::MalformedXml(format!("not UTF-8: {why}")))?;
    let document = svg::read(text, MARK_FIELD_SIZE)?;

    field(&document, MARK_FIELD_SIZE, MARK_PADDING)
}

/// The field of `document`, `field_size` texels across its `viewBox`'s longer side, laid on a canvas reaching
/// `padding` texels past the `viewBox` on every side: what lies outside the canvas is cut away, as an SVG's viewport
/// cuts it, and a texel of the canvas the generated field does not reach is as far outside as a field reads.
///
/// # Errors
///
/// [`MarkRefused::EmptyMark`] for an outline of no contours, and [`MarkRefused::GenerationFailed`] when the outline
/// reaches so far past the `viewBox` that no field is made of it.
pub fn field(document: &Document, field_size: u32, padding: u32) -> Result<Field, MarkRefused> {
    if document.outline.contours.is_empty() {
        return Err(MarkRefused::EmptyMark);
    }
    let Document { outline, view_box, size } = document;
    let scale = pixels_per_unit(*view_box, field_size);
    let generated = msdf::generate(outline, scale, padding);
    if generated.pixels.is_empty() {
        return Err(MarkRefused::GenerationFailed(String::from(
            "its outline reaches too far past its viewBox for a field to be made of it",
        )));
    }
    let (width, height) = canvas(*view_box, scale, padding);

    Ok(Field { width, height, rgba: laid(&generated, (width, height), padding), view_box: *view_box, size: *size })
}

/// How many texels a unit of a `viewBox` of `view_box` is, `field_size` across its longer side.
#[allow(clippy::cast_precision_loss, reason = "a field's size is a few hundred texels, which an f32 holds exactly")]
fn pixels_per_unit(view_box: Vec2, field_size: u32) -> f32 {
    field_size as f32 / view_box.x.max(view_box.y)
}

/// The canvas's width and height in texels: the `viewBox` at `scale` texels to the unit, a part texel counted whole,
/// and `padding` past it on every side.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the viewBox's longer side is a field's size, a few hundred texels, and its shorter positive"
)]
fn canvas(view_box: Vec2, scale: f32, padding: u32) -> (u32, u32) {
    let side = |length: f32| (length * scale).ceil().max(1.0) as u32 + 2 * padding;

    (side(view_box.x), side(view_box.y))
}

/// The texels of `generated` laid on a canvas `width` by `height`, its `viewBox`'s top left `padding` texels in from
/// the canvas's, as RGBA with an opaque alpha. A texel the field does not reach reads 0 in every channel: it is more
/// than the field's range outside the outline, where every distance is clamped to 0.
fn laid(generated: &Msdf, (width, height): (u32, u32), padding: u32) -> Vec<u8> {
    let mut rgba = [0, 0, 0, u8::MAX].repeat(width as usize * height as usize);
    // The field's texel at `column` and `row` has its left edge `left + column` texels right of the viewBox's left,
    // and its top edge `top - row` texels above the viewBox's top.
    let offset_x = i64::from(generated.left) + i64::from(padding);
    let offset_y = i64::from(padding) - i64::from(generated.top);
    let texels = (0..i64::from(generated.height))
        .flat_map(|row| (0..i64::from(generated.width)).map(move |column| (column, row)));
    for (from, (column, row)) in generated.pixels.chunks_exact(3).zip(texels) {
        let canvas_x = u32::try_from(offset_x + column).ok().filter(|&x| x < width);
        let canvas_y = u32::try_from(offset_y + row).ok().filter(|&y| y < height);
        let (Some(x), Some(y)) = (canvas_x, canvas_y) else {
            continue;
        };
        let to = (y as usize * width as usize + x as usize) * 4;
        rgba[to..to + 3].copy_from_slice(from);
    }

    rgba
}

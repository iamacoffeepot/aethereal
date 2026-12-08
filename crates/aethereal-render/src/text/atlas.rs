//! Standalone glyph atlases (ADR-0052): packing any requested character set of a font face into an immutable
//! `Rgba8` texture using the renderer's own glyph generator and shelf packer, with per-character metrics encoded as a
//! bounded blob.

use crate::text::Face;
use crate::texture::TextureId;
use aethereal_actor::{Bytes, Utf8};
use aethereal_data::{Bound, Plain};

/// Size in bytes of one encoded [`GlyphEntry`] in [`GlyphAtlas::entries`].
pub const GLYPH_ENTRY_BYTES: usize = 32;

/// Asks the renderer to pack every character of `chars` in `face` (trying its fallbacks, as text layout does) into a
/// standalone immutable `Rgba8` glyph atlas texture owned by the caller, using the renderer's glyph generator and
/// shelf packer (ADR-0052). Answered with [`GlyphAtlasMade`].
#[derive(Debug, Bound)]
#[kind(name = "aether.render.create_glyph_atlas")]
pub struct CreateGlyphAtlas {
    pub face: Face,
    pub chars: Utf8,
}

/// What the renderer answers [`CreateGlyphAtlas`] with: the packed atlas and its entries, or why it was refused.
#[derive(Debug, Bound)]
#[kind(name = "aether.render.glyph_atlas_made")]
pub enum GlyphAtlasMade {
    Made(GlyphAtlas),
    Refused(GlyphAtlasRefused),
}

/// Why a standalone glyph atlas was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.glyph_atlas_refused")]
pub enum GlyphAtlasRefused {
    /// No font is kept as the one named: never made, or released.
    Font,
    /// `chars` held no characters.
    Empty,
    /// The generated glyphs did not fit within the GPU's longest texture side.
    DoesNotFit,
    /// The atlas's encoded entries or generation images exceeded the blob budget.
    Unstored,
    /// The off-turn glyph generation job did not finish.
    GenerationFailed,
}

/// A standalone glyph atlas packed by the renderer: an immutable `Rgba8` texture, its dimensions and MSDF parameters,
/// and a blob of encoded [`GlyphEntry`] records in the exact order of `CreateGlyphAtlas::chars`, decoded with
/// [`decode_glyph_entries`].
#[derive(Debug, Bound)]
#[kind(name = "aether.render.glyph_atlas")]
pub struct GlyphAtlas {
    pub texture: TextureId,
    pub width: u32,
    pub height: u32,
    /// Font em size in texels used to generate the atlas (`48.0`, matching ADR-0052).
    pub pixels_per_em: f32,
    /// Signed distance field range in texels (`2 * padding`, matching ADR-0052).
    pub range_pixels: f32,
    /// Font ascender above the baseline in texels at `pixels_per_em`.
    pub ascender_pixels: f32,
    /// Font descender below the baseline in texels at `pixels_per_em` (typically negative).
    pub descender_pixels: f32,
    /// Encoded [`GlyphEntry`] records, one per character of `CreateGlyphAtlas::chars`, in request order.
    pub entries: Bytes,
}

/// How one glyph's texels in a [`GlyphAtlas`] are encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.glyph_ink")]
pub enum GlyphInk {
    /// Multi-channel signed distance field in red, green, and blue, opaque alpha.
    Field,
    /// Premultiplied sRGB colour bitmap (such as colour emoji).
    Colour,
}

/// Where one requested character sits inside a [`GlyphAtlas`] texture and how its field aligns with the font baseline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphEntry {
    /// Left edge of the packed field in texels.
    pub x: u32,
    /// Top edge of the packed field in texels.
    pub y: u32,
    /// Width of the packed field in texels (`0` for whitespace or blank glyphs).
    pub width: u32,
    /// Height of the packed field in texels (`0` for whitespace or blank glyphs).
    pub height: u32,
    /// Horizontal offset from glyph origin to the field's left edge, in texels at `pixels_per_em`.
    pub left: i32,
    /// Vertical offset from the baseline to the field's top edge (upward), in texels at `pixels_per_em`.
    pub top: i32,
    /// Horizontal advance of the glyph in texels at `pixels_per_em`.
    pub advance_pixels: f32,
    /// Whether the field stores an MSDF or a colour bitmap.
    pub ink: GlyphInk,
}

/// Why a [`GlyphAtlas::entries`] blob could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphEntriesMalformed {
    /// Byte length was not an exact multiple of [`GLYPH_ENTRY_BYTES`].
    Length(usize),
    /// An entry carried an unrecognized [`GlyphInk`] discriminant.
    Ink(u8),
}

/// Encodes `entries` into a compact little-endian byte blob (`32` bytes per entry).
#[must_use]
pub fn encode_glyph_entries(entries: &[GlyphEntry]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(entries.len() * GLYPH_ENTRY_BYTES);
    for entry in entries {
        let ink = match entry.ink {
            GlyphInk::Field => 0u8,
            GlyphInk::Colour => 1u8,
        };
        bytes.extend_from_slice(&entry.x.to_le_bytes());
        bytes.extend_from_slice(&entry.y.to_le_bytes());
        bytes.extend_from_slice(&entry.width.to_le_bytes());
        bytes.extend_from_slice(&entry.height.to_le_bytes());
        bytes.extend_from_slice(&entry.left.to_le_bytes());
        bytes.extend_from_slice(&entry.top.to_le_bytes());
        bytes.extend_from_slice(&entry.advance_pixels.to_le_bytes());
        bytes.extend_from_slice(&[ink, 0, 0, 0]);
    }

    bytes
}

/// Decodes a [`GlyphAtlas::entries`] blob into its [`GlyphEntry`] records.
///
/// # Errors
///
/// Returns [`GlyphEntriesMalformed`] if `bytes` has a trailing partial record or an unknown ink tag.
pub fn decode_glyph_entries(bytes: &[u8]) -> Result<Vec<GlyphEntry>, GlyphEntriesMalformed> {
    if !bytes.len().is_multiple_of(GLYPH_ENTRY_BYTES) {
        return Err(GlyphEntriesMalformed::Length(bytes.len()));
    }
    let mut entries = Vec::with_capacity(bytes.len() / GLYPH_ENTRY_BYTES);
    for chunk in bytes.chunks_exact(GLYPH_ENTRY_BYTES) {
        let ink = match chunk[28] {
            0 => GlyphInk::Field,
            1 => GlyphInk::Colour,
            other => return Err(GlyphEntriesMalformed::Ink(other)),
        };
        let x = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let y = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let width = u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
        let height = u32::from_le_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]);
        let left = i32::from_le_bytes([chunk[16], chunk[17], chunk[18], chunk[19]]);
        let top = i32::from_le_bytes([chunk[20], chunk[21], chunk[22], chunk[23]]);
        let advance_pixels = f32::from_le_bytes([chunk[24], chunk[25], chunk[26], chunk[27]]);
        entries.push(GlyphEntry { x, y, width, height, left, top, advance_pixels, ink });
    }

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_entries_roundtrip_and_reject_malformed_blobs() {
        // Catches byte-offset drift between encode and decode, dropped colour ink tags, and unvalidated truncated blobs.
        let original = vec![
            GlyphEntry { x: 0, y: 0, width: 0, height: 0, left: 0, top: 0, advance_pixels: 28.8, ink: GlyphInk::Field },
            GlyphEntry {
                x: 12,
                y: 64,
                width: 34,
                height: 46,
                left: -3,
                top: 39,
                advance_pixels: 28.8,
                ink: GlyphInk::Field,
            },
            GlyphEntry {
                x: 48,
                y: 64,
                width: 52,
                height: 48,
                left: 1,
                top: 40,
                advance_pixels: 48.0,
                ink: GlyphInk::Colour,
            },
        ];

        let encoded = encode_glyph_entries(&original);
        assert_eq!(encoded.len(), original.len() * GLYPH_ENTRY_BYTES);
        assert_eq!(decode_glyph_entries(&encoded), Ok(original));

        assert_eq!(
            decode_glyph_entries(&encoded[..encoded.len() - 1]),
            Err(GlyphEntriesMalformed::Length(encoded.len() - 1))
        );

        let mut bad_ink = encoded;
        bad_ink[28] = 9;
        assert_eq!(decode_glyph_entries(&bad_ink), Err(GlyphEntriesMalformed::Ink(9)));
    }
}

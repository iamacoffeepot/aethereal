//! Fonts (ADR-0052): font metrics and error types shared with guests, plus host-side TrueType reading, outlines, and
//! multi-channel signed distance fields.

pub(crate) mod kerning;
pub(crate) mod metrics;
pub mod shape;

use aethereal_data::Plain;
use core::ops::RangeInclusive;
pub use metrics::{Metrics, MetricsMalformed};

#[cfg(feature = "host")]
pub use crate::host::font::{Drawing, Font, bitmap, msdf, outline};

/// A glyph of a font: its number in the font's tables. Glyph 0 is the font's missing glyph, drawn for a character the
/// font lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GlyphId(pub u16);

/// How many font units an em may be: from 16 to 16384, as `head` allows.
pub(crate) const UNITS_PER_EM: RangeInclusive<u16> = 16..=16384;

/// The size the renderer generates every glyph at, in pixels to the em, from which every size is drawn (ADR-0052).
pub const BASE_PIXELS_PER_EM: f32 = 48.0;

/// How far a glyph's field reaches past its outline on every side, in pixels, unless asked otherwise: 4 pixels at the
/// base size is 1 pixel at 12 pixels to the em, room to draw the edge smoothly at every size, and an outline a little
/// wider.
pub const DEFAULT_PADDING: u32 = 4;

impl GlyphId {
    /// The font's missing glyph, drawn for a character the font has no glyph for: usually a box.
    pub const MISSING: Self = Self(0);
}

/// How a font spaces its lines, in font units, the baseline at zero and `y` up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LineMetrics {
    /// How far the font's tallest glyphs rise above the baseline.
    pub ascender: i16,
    /// How far the font's lowest glyphs fall below the baseline, as a negative number.
    pub descender: i16,
    /// The space the font asks for between one line's descender and the next line's ascender.
    pub line_gap: i16,
}

impl LineMetrics {
    /// How far one line's baseline is below the line before it, in font units.
    #[must_use]
    pub fn line_height(self) -> i32 {
        i32::from(self.ascender) - i32::from(self.descender) + i32::from(self.line_gap)
    }
}

/// Why a font was not read. Each names what could not be read, so a refusal says which table was wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.font_refused")]
pub enum FontRefused {
    /// The bytes are not a TrueType font: they are a container this does not open, or not a font at all.
    Container(Container),
    /// The font's outlines are in a `CFF ` or `CFF2` table, cubic curves, where TrueType's are quadratic in `glyf`.
    Cff,
    /// The font is variable (it has an `fvar` table): its outlines move along axes this does not read.
    Variable,
    /// A table the font needs is not in it.
    Missing(Table),
    /// A table is cut short, points past its own end, or holds a value no font may.
    Malformed(Table),
    /// A table is in a form this does not read: a character map with no Unicode subtable of format 4 or 12.
    Unsupported(Table),
}

/// What the bytes of a font that is not TrueType are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.font_container")]
pub enum Container {
    /// A WOFF file: TrueType or CFF tables, each compressed.
    Woff,
    /// A WOFF2 file: tables compressed together, and transformed.
    Woff2,
    /// A TrueType collection: several fonts in one file.
    Collection,
    /// No font this knows of.
    Unknown,
}

/// A table of a TrueType font, as a refusal names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.font_table")]
pub enum Table {
    /// The table directory at the start of the file, which says where every table is.
    Directory,
    /// `head`: units per em, and the form of `loca`'s offsets.
    Head,
    /// `maxp`: how many glyphs the font has.
    Maxp,
    /// `hhea`: line spacing, and how many glyphs have an advance of their own in `hmtx`.
    Hhea,
    /// `hmtx`: each glyph's advance.
    Hmtx,
    /// `CBLC`: where each colour glyph's image is in `CBDT`, at each size.
    Cblc,
    /// `CBDT`: each colour glyph's image, a PNG.
    Cbdt,
    /// `loca`: where each glyph's outline is in `glyf`.
    Loca,
    /// `glyf`: each glyph's outline, of quadratic curves, or of other glyphs placed.
    Glyf,
    /// `cmap`: which glyph draws each character.
    Cmap,
    /// `kern`: the pairs of glyphs kerned, in the older table.
    Kern,
    /// `GPOS`: glyph positioning, of which the pairs a `kern` feature adjusts are read.
    Gpos,
}

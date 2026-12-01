//! Host-side TrueType font reader, outlines, colour emoji bitmaps, and MSDF generation (ADR-0052).

#[cfg(test)]
mod metrics_tests;
#[cfg(test)]
mod shape_tests;
#[cfg(test)]
pub mod tests;

pub mod bitmap;
mod data;
pub mod msdf;
pub mod outline;
mod tables;

use crate::font::LineMetrics;
use crate::font::kerning::{Class, Classes, Kerning, Pair, Pairs};
use crate::font::metrics::cmap::CharacterMap;
use crate::font::{FontRefused, GlyphId, Metrics, Table};
use bitmap::{Bitmap, Bitmaps};
use msdf::Msdf;
use outline::Outline;
use std::collections::{BTreeMap, BTreeSet};
use tables::Directory;

/// A TrueType font, read whole as it is made: its metrics, which are all a text is laid out by, and every glyph's
/// outline or image, which only drawing it needs. Nothing of the bytes it was read from is kept but its images' PNGs.
#[derive(Debug, Clone)]
pub struct Font {
    metrics: Metrics,
    glyphs: Glyphs,
}

/// How a font's glyphs are drawn: each an outline, in `glyf`, or each an image in colour, in `CBDT`. A font that has
/// both is read as its images: its outlines are what draws it where colour cannot be.
#[derive(Debug, Clone)]
enum Glyphs {
    Outlines(Vec<Outline>),
    Bitmaps(Bitmaps),
}

/// How one glyph of a font is drawn.
#[derive(Debug, Clone, Copy)]
pub enum Drawing<'a> {
    /// By its outline, in the text's colour. A glyph that draws nothing, as a space, has an outline of no contours.
    Outline(&'a Outline),
    /// By its image, in its own colours.
    Bitmap(Bitmap<'a>),
    /// Not at all: a glyph of a colour font that has no image, as a space.
    Blank,
}

impl Font {
    /// Reads a TrueType font from the bytes of its file.
    ///
    /// # Errors
    ///
    /// Why the font could not be read, naming the table that was wrong. Bytes that are cut short or garbled are
    /// refused, never a panic.
    pub fn read(bytes: &[u8]) -> Result<Self, FontRefused> {
        let directory = Directory::read(bytes)?;
        let head = tables::head::read(directory.table(*b"head", Table::Head)?)?;
        let glyph_count = tables::maxp::read(directory.table(*b"maxp", Table::Maxp)?)?;
        let horizontal = tables::hhea::read(directory.table(*b"hhea", Table::Hhea)?)?;
        let advances =
            tables::hhea::advances(directory.table(*b"hmtx", Table::Hmtx)?, horizontal.metrics, glyph_count)?;
        let glyphs = match directory.optional(*b"CBLC", Table::Cblc)? {
            Some(cblc) => {
                Glyphs::Bitmaps(tables::cblc::read(cblc, directory.table(*b"CBDT", Table::Cbdt)?, glyph_count)?)
            }
            None => Glyphs::Outlines(tables::glyf::read(
                directory.table(*b"loca", Table::Loca)?,
                directory.table(*b"glyf", Table::Glyf)?,
                head.offsets,
                glyph_count,
            )?),
        };
        let characters = tables::cmap::read(directory.table(*b"cmap", Table::Cmap)?, glyph_count)?;

        let positioned = directory.optional(*b"GPOS", Table::Gpos)?.map(tables::gpos::read).transpose()?;
        let kerned = directory.optional(*b"kern", Table::Kern)?.map(tables::kern::read).transpose()?;
        let kerning = Kerning::from_tables(positioned, kerned);

        let metrics = Metrics::new(head.units_per_em, horizontal.lines, advances, characters, kerning);

        Ok(Self { metrics, glyphs })
    }

    /// Its metrics: what a text is laid out in it by.
    #[must_use]
    pub const fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// How many glyphs the font has.
    #[must_use]
    pub fn glyph_count(&self) -> usize {
        match &self.glyphs {
            Glyphs::Outlines(outlines) => outlines.len(),
            Glyphs::Bitmaps(bitmaps) => bitmaps.glyph_count(),
        }
    }

    /// How `glyph` is drawn, if the font has that glyph.
    #[must_use]
    pub fn drawing(&self, glyph: GlyphId) -> Option<Drawing<'_>> {
        match &self.glyphs {
            Glyphs::Outlines(outlines) => outlines.get(usize::from(glyph.0)).map(Drawing::Outline),
            Glyphs::Bitmaps(bitmaps) => bitmaps.drawing(usize::from(glyph.0)),
        }
    }

    /// The outline of `glyph`, in font units, if the font has that glyph and draws it by its outline. A glyph that
    /// draws nothing, as a space, has an outline of no contours.
    #[must_use]
    pub fn outline(&self, glyph: GlyphId) -> Option<&Outline> {
        match self.drawing(glyph)? {
            Drawing::Outline(outline) => Some(outline),
            Drawing::Bitmap(_) | Drawing::Blank => None,
        }
    }

    /// The multi-channel signed distance field of `glyph` at `pixels_per_em` (the renderer's atlas takes
    /// [`msdf::BASE_PIXELS_PER_EM`]), its field reaching `padding` pixels past the outline on every side, if the font
    /// has that glyph.
    #[must_use]
    pub fn msdf(&self, glyph: GlyphId, pixels_per_em: f32, padding: u32) -> Option<Msdf> {
        let scale = self.metrics.pixels_per_unit(pixels_per_em);
        self.outline(glyph).map(|outline| msdf::generate(outline, scale, padding))
    }
}

impl Metrics {
    /// The metrics of a font read: what its `head`, `hhea`, `hmtx`, `cmap`, and kerning say.
    pub(crate) const fn new(
        units_per_em: u16,
        lines: LineMetrics,
        advances: Vec<u16>,
        characters: CharacterMap,
        kerning: Kerning,
    ) -> Self {
        Self { units_per_em, lines, advances, characters, kerning }
    }
}

impl Kerning {
    /// The kerning of a font from its `GPOS` lookups, if it has them, and else from its `kern` table.
    pub fn from_tables(positioned: Option<Vec<Vec<Pairs>>>, kerned: Option<Pairs>) -> Self {
        let lookups = match (positioned, kerned) {
            (Some(lookups), _) if !lookups.is_empty() => lookups,
            (_, Some(pairs)) => vec![vec![pairs]],
            _ => Vec::new(),
        };
        Self { lookups }
    }
}

impl Pairs {
    /// The subtable of `pairs`, each with its adjustment.
    pub fn listed(pairs: BTreeMap<(u16, u16), i16>) -> Self {
        Self::Listed(pairs.into_iter().map(|((left, right), adjustment)| Pair { left, right, adjustment }).collect())
    }
}

impl Classes {
    /// The subtable that covers `covered`, which kerns by the classes `left` and `right` give glyphs, and by
    /// `adjustments`, rows of `row`, one for each left class.
    pub fn new(
        covered: BTreeSet<u16>,
        left: BTreeMap<u16, u16>,
        right: BTreeMap<u16, u16>,
        row: u16,
        adjustments: Vec<i16>,
    ) -> Self {
        let classes = |map: BTreeMap<u16, u16>| map.into_iter().map(|(glyph, class)| Class { glyph, class }).collect();

        Self { covered: covered.into_iter().collect(), left: classes(left), right: classes(right), row, adjustments }
    }
}

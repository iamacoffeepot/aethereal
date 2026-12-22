//! The palette the overlay draws in, beside the style set Claude's markdown is built with in it: built once as the
//! palette changes, not for each block of each reply at every view, and shared, so a block the view keeps by `memo`
//! compares its style set with the one it was built with at once.

use aethereal_data::{Bare, Boundary, Decode, DecodeError, Encode, EncodeError, Plain, Reader, Schema, Shape, Writer};
use aethereal_lattice::palette::Palette;
use aethereal_lattice::styles::prose;
use aethereal_ui::markdown::Prose;

/// A palette, and the markdown style set the design system builds in it. It is written as its palette alone, and its
/// style set is built again as it is read, so the overlay's state keeps the palette's layout (ADR-0006).
#[derive(Debug, Clone)]
pub struct Themed {
    palette: Palette,
    prose: Prose,
}

impl Themed {
    /// `palette`, and the style set built in it.
    pub fn new(palette: &Palette) -> Self {
        let prose = prose(palette);

        Self { palette: *palette, prose }
    }

    /// The colours it draws in.
    pub const fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The style set Claude's markdown is built with, shared.
    pub fn prose(&self) -> Prose {
        self.prose.clone()
    }
}

impl Default for Themed {
    fn default() -> Self {
        Self::new(&Palette::default())
    }
}

/// Its style set is built from its palette alone, so two compare as their palettes do.
impl PartialEq for Themed {
    fn eq(&self, other: &Self) -> bool {
        self.palette == other.palette
    }
}

impl Schema for Themed {
    const SHAPE: Shape = <Palette as Schema>::SHAPE;
}

impl Plain for Themed where Palette: Encode<Bare> + Decode<Bare> {}

impl<B: Boundary> Encode<B> for Themed
where
    Palette: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.palette.encode(out)
    }
}

impl<B: Boundary> Decode<B> for Themed
where
    Palette: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Palette::decode(input).map(|palette| Self::new(&palette))
    }
}

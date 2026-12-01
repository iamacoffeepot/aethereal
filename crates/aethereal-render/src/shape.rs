//! The shape of what a pass draws into: its colour's format, its samples, and its depth. A program is made against a
//! shape, and fits every pass of that shape in any frame, so a frame replaced by one whose passes keep their shapes
//! keeps every program (ADR-0025).

use aethereal_data::Plain;

/// What a pass draws into, as a program is made against it: the format of its one colour target, how many samples
/// each pixel holds, and the depth it holds beside its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.shape")]
pub struct Shape {
    pub colour: ColourFormat,
    pub samples: Samples,
    pub depth: DepthFormat,
}

impl Shape {
    /// The shape of a pass drawing into `colour` of one sample, with the depth every program tests against.
    #[must_use]
    pub const fn with_depth(colour: ColourFormat) -> Self {
        Self { colour, samples: Samples::One, depth: DepthFormat::Depth32Float }
    }

    /// The shape of a pass drawing into `colour` of one sample, holding no depth: an effect's, or a draw's that uses
    /// none.
    #[must_use]
    pub const fn flat(colour: ColourFormat) -> Self {
        Self { colour, samples: Samples::One, depth: DepthFormat::None }
    }
}

/// The format of a pass's colour target: a window's, or a texture's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.colour_format")]
pub enum ColourFormat {
    /// Red, green, blue, and alpha, a byte each, read as fractions.
    Rgba8,
    /// Red, green, blue, and alpha, a byte each, the colours encoded as sRGB.
    Rgba8Srgb,
    /// Blue, green, red, and alpha, a byte each, as a browser's canvas often prefers.
    Bgra8,
    /// Blue, green, red, and alpha, a byte each, the colours encoded as sRGB.
    Bgra8Srgb,
    /// Red, green, blue, and alpha, a 16-bit float each: a frame's target of floats.
    Rgba16Float,
    /// One 32-bit whole number: a frame's target of whole numbers, which no program blends into.
    R32Uint,
    /// One byte, read as a fraction: a frame's end in [`TextureFormat::R8`](crate::texture::TextureFormat::R8).
    R8,
}

/// How many samples a target holds of each pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.samples")]
pub enum Samples {
    /// One: nothing is multisampled.
    One,
    /// Four, as WebGPU multisamples: resolved to one as each pass that draws into a target of them ends (ADR-0025).
    Four,
}

impl Samples {
    /// How many samples, as wgpu counts them.
    #[must_use]
    pub const fn count(self) -> u32 {
        match self {
            Self::One => 1,
            Self::Four => 4,
        }
    }
}

/// The depth a pass holds beside its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.depth_format")]
pub enum DepthFormat {
    /// None: a program drawing there neither tests nor writes depth.
    None,
    /// A 32-bit float for each pixel.
    Depth32Float,
}

//! The shape of what a pass draws into: its colour target (or none for a depth-only pass), its samples, and its
//! depth. A program is made against a shape, and fits every pass of that shape in any frame, so a frame replaced by
//! one whose passes keep their shapes keeps every program (ADR-0025).

use aethereal_data::Plain;

/// What a pass draws into, as a program is made against it: its colour target (or [`ColourTarget::None`] for a
/// depth-only pass), how many samples each pixel holds, and the depth it holds beside its colour or alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.shape")]
pub struct Shape {
    pub colour: ColourTarget,
    pub samples: Samples,
    pub depth: DepthFormat,
}

impl Shape {
    /// The shape of a pass drawing into `colour` of one sample, with 32-bit float depth.
    #[must_use]
    pub const fn with_depth(colour: ColourFormat) -> Self {
        Self { colour: ColourTarget::Format(colour), samples: Samples::One, depth: DepthFormat::Depth32Float }
    }

    /// The shape of a pass drawing into `colour` of one sample, holding no depth: an effect's, or a draw's that uses
    /// none.
    #[must_use]
    pub const fn flat(colour: ColourFormat) -> Self {
        Self { colour: ColourTarget::Format(colour), samples: Samples::One, depth: DepthFormat::None }
    }

    /// The shape of a depth-only pass of one sample writing into `depth` with no colour target: shadow maps and depth
    /// prepasses (ADR-0025).
    #[must_use]
    pub const fn depth_only(depth: DepthFormat) -> Self {
        Self { colour: ColourTarget::None, samples: Samples::One, depth }
    }

    /// Whether this shape has no colour target (depth-only).
    #[must_use]
    pub const fn is_depth_only(self) -> bool {
        self.colour.is_none()
    }
}

/// The colour target of a pass, if any: one format drawn into, or none for a depth-only pass (ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.colour_target")]
pub enum ColourTarget {
    /// No colour target: a depth-only pass writes depth alone (shadow maps, depth prepasses).
    None,
    /// One colour target of this format.
    Format(ColourFormat),
}

impl ColourTarget {
    /// The colour format when one is drawn into, or `None` for a depth-only pass.
    #[must_use]
    pub const fn format(self) -> Option<ColourFormat> {
        match self {
            Self::None => None,
            Self::Format(format) => Some(format),
        }
    }

    /// Whether no colour target is drawn into.
    #[must_use]
    pub const fn is_none(self) -> bool {
        matches!(self, Self::None)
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

/// The depth a pass holds beside its colour, or alone in a depth-only pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.depth_format")]
pub enum DepthFormat {
    /// None: a program drawing there neither tests nor writes depth.
    None,
    /// A 16-bit normalised depth value for each pixel: half the bandwidth of [`Self::Depth32Float`], suited to shadow
    /// maps.
    Depth16Unorm,
    /// A 32-bit float for each pixel.
    Depth32Float,
}

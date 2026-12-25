//! The shape of what a pass draws into: its colour targets (zero for a depth-only pass, or one to
//! [`MAX_COLOUR_TARGETS`] for MRT), its samples, and its depth. A program is made against a shape, and fits every pass
//! of that shape in any frame, so a frame replaced by one whose passes keep their shapes keeps every program
//! (ADR-0025).

use aethereal_data::Plain;
use core::slice;

/// The most colour targets a single draw pass may write (WebGPU portable baseline, ADR-0025).
pub const MAX_COLOUR_TARGETS: usize = 4;

/// What a pass draws into, as a program is made against it: its colour targets ([`Colours::None`] for a depth-only
/// pass, or one to [`MAX_COLOUR_TARGETS`] colour formats), how many samples each pixel holds, and the depth it holds
/// beside its colour or alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.shape")]
pub struct Shape {
    pub colours: Colours,
    pub samples: Samples,
    pub depth: DepthFormat,
}

impl Shape {
    /// The shape of a pass drawing into one `colour` target of one sample, with 32-bit float depth.
    #[must_use]
    pub const fn with_depth(colour: ColourFormat) -> Self {
        Self { colours: Colours::One(colour), samples: Samples::One, depth: DepthFormat::Depth32Float }
    }

    /// The shape of a pass drawing into one `colour` target of one sample, holding no depth: an effect's, or a draw's
    /// that uses none.
    #[must_use]
    pub const fn flat(colour: ColourFormat) -> Self {
        Self { colours: Colours::One(colour), samples: Samples::One, depth: DepthFormat::None }
    }

    /// The shape of a depth-only pass of one sample writing into `depth` with no colour target: shadow maps and depth
    /// prepasses (ADR-0025).
    #[must_use]
    pub const fn depth_only(depth: DepthFormat) -> Self {
        Self { colours: Colours::None, samples: Samples::One, depth }
    }

    /// The shape of a pass drawing into multiple `colours` targets of one sample, with `depth`.
    #[must_use]
    pub const fn mrt(colours: Colours, depth: DepthFormat) -> Self {
        Self { colours, samples: Samples::One, depth }
    }

    /// This shape with `samples` samples per pixel.
    #[must_use]
    pub const fn with_samples(mut self, samples: Samples) -> Self {
        self.samples = samples;
        self
    }

    /// Whether this shape has no colour target (depth-only).
    #[must_use]
    pub const fn is_depth_only(self) -> bool {
        self.colours.is_empty()
    }

    /// The colour target formats in location order (`@location(0)` first), empty for a depth-only shape.
    #[must_use]
    pub const fn colours(&self) -> &[ColourFormat] {
        self.colours.as_slice()
    }

    /// The primary colour target format (`@location(0)`), or `None` for a depth-only shape.
    #[must_use]
    pub const fn colour(self) -> Option<ColourFormat> {
        self.colours.first()
    }

    /// The colour target format when this shape has exactly one target, or `None` for depth-only or multi-target
    /// shapes.
    #[must_use]
    pub const fn single_colour(self) -> Option<ColourFormat> {
        match self.colours {
            Colours::One(colour) => Some(colour),
            Colours::None | Colours::Two(_) | Colours::Three(_) | Colours::Four(_) => None,
        }
    }
}

/// The colour target formats a pass draws into: none (depth-only), one (the common case), or up to
/// [`MAX_COLOUR_TARGETS`] for MRT (ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.colours")]
pub enum Colours {
    /// No colour target: a depth-only pass writes depth alone (shadow maps, depth prepasses).
    None,
    One(ColourFormat),
    Two([ColourFormat; 2]),
    Three([ColourFormat; 3]),
    Four([ColourFormat; 4]),
}

impl Colours {
    /// The colour formats in location order (`@location(0)` first), empty for [`Self::None`].
    #[must_use]
    pub const fn as_slice(&self) -> &[ColourFormat] {
        match self {
            Self::None => &[],
            Self::One(one) => slice::from_ref(one),
            Self::Two(two) => two.as_slice(),
            Self::Three(three) => three.as_slice(),
            Self::Four(four) => four.as_slice(),
        }
    }

    /// Builds colour targets from a slice of 0..=[`MAX_COLOUR_TARGETS`] formats, returning `None` if over the limit.
    #[must_use]
    pub const fn from_slice(formats: &[ColourFormat]) -> Option<Self> {
        match formats {
            [] => Some(Self::None),
            [a] => Some(Self::One(*a)),
            [a, b] => Some(Self::Two([*a, *b])),
            [a, b, c] => Some(Self::Three([*a, *b, *c])),
            [a, b, c, d] => Some(Self::Four([*a, *b, *c, *d])),
            _ => None,
        }
    }

    /// The first colour format (`@location(0)`), or `None` for [`Self::None`].
    #[must_use]
    pub const fn first(self) -> Option<ColourFormat> {
        match self {
            Self::None => None,
            Self::One(first) | Self::Two([first, ..]) | Self::Three([first, ..]) | Self::Four([first, ..]) => {
                Some(first)
            }
        }
    }

    /// How many colour targets this pass draws into (`0..=4`).
    #[must_use]
    pub const fn len(self) -> usize {
        self.as_slice().len()
    }

    /// Whether this pass draws into no colour targets (depth-only).
    #[must_use]
    pub const fn is_empty(self) -> bool {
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

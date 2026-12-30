//! Textures: images and volumes a program samples or compute writes, asked for by any actor and checked as they are
//! made (ADR-0021, ADR-0026).

#[cfg(test)]
mod tests;

use crate::shape::ColourFormat;
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain};

/// The maximum byte size permitted for a single 3D texture volume (256 MiB), also capped by the GPU's
/// `max_buffer_size` limit.
pub const MAX_TEXTURE_3D_BYTES: u64 = 256 * 1024 * 1024;

/// Asks the renderer for a texture `width` by `height` of `format`, from `pixels`, row by row from the top. Answered
/// with [`Textured`].
#[derive(Bound)]
#[kind(name = "aether.render.create_texture")]
pub struct CreateTexture {
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
    pub pixels: Bytes,
}

/// Asks the renderer for a 3D texture `width` by `height` by `depth` of `format`, from `pixels` (slice by slice, row
/// by row from the top). When `writable` is `true`, the texture is created with `STORAGE_BINDING` so compute shaders
/// may write it through `texture_storage_3d<..., write>`, and `pixels` may be empty to allocate a zero-initialized
/// GPU volume without uploading zeros. Answered with [`Textured3d`].
#[derive(Bound)]
#[kind(name = "aether.render.create_texture_3d")]
pub struct CreateTexture3d {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub format: TextureFormat,
    pub writable: bool,
    pub pixels: Bytes,
}

/// Writes `pixels` over the whole volume of `texture`, slice by slice, row by row from the top. Only its maker may
/// write it, and nothing is answered: a write whose byte length does not match the volume is logged, and the texels
/// are left as they were.
#[derive(Bound)]
#[kind(name = "aether.render.write_texture_3d")]
pub struct WriteTexture3d {
    pub texture: Texture3dId,
    pub pixels: Bytes,
}

/// The format of a texture's pixels. Every one is read by a program as filtered floats (`texture_2d<f32>` or
/// `texture_3d<f32>`), and every one is drawn into by a frame that ends on a 2D texture of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.texture_format")]
pub enum TextureFormat {
    /// Red, green, blue, and alpha, a byte each, read as they are.
    Rgba8,
    /// Red, green, blue, and alpha, a byte each, the colours encoded as sRGB and read back to linear.
    Rgba8Srgb,
    /// One byte, read as a fraction from zero to one.
    R8,
    /// Red, green, blue, and alpha, a 16-bit float each, little-endian: values past one are kept, as a glow kept
    /// between frames needs.
    Rgba16Float,
}

/// The texel format of a compute-writable 3D storage texture (`texture_storage_3d<..., write>`). Only formats
/// guaranteed writable on every WebGPU device are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.storage_texture_3d_format")]
pub enum StorageTexture3dFormat {
    /// Four 8-bit normalized channels (`rgba8unorm`).
    Rgba8,
    /// Four 16-bit floating-point channels (`rgba16float`).
    Rgba16Float,
}

impl TextureFormat {
    /// How many bytes a pixel of this format takes.
    #[must_use]
    pub const fn bytes(self) -> u32 {
        match self {
            Self::Rgba8 | Self::Rgba8Srgb => 4,
            Self::R8 => 1,
            Self::Rgba16Float => 8,
        }
    }

    /// The colour format a pass draws a texture of this format in, as a frame that ends on one does.
    #[must_use]
    pub const fn colour(self) -> ColourFormat {
        match self {
            Self::Rgba8 => ColourFormat::Rgba8,
            Self::Rgba8Srgb => ColourFormat::Rgba8Srgb,
            Self::R8 => ColourFormat::R8,
            Self::Rgba16Float => ColourFormat::Rgba16Float,
        }
    }

    /// The WebGPU-portable 3D storage-texture format this format maps to when `writable` is requested, or `None` when
    /// WebGPU does not allow storage writes to this format (`Rgba8Srgb`, `R8`).
    #[must_use]
    pub const fn storage_3d(self) -> Option<StorageTexture3dFormat> {
        match self {
            Self::Rgba8 => Some(StorageTexture3dFormat::Rgba8),
            Self::Rgba16Float => Some(StorageTexture3dFormat::Rgba16Float),
            Self::Rgba8Srgb | Self::R8 => None,
        }
    }
}

/// A texture the renderer made, which any actor handed it may draw with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.texture_id")]
pub struct TextureId {
    pub(crate) id: u64,
}

#[cfg(feature = "testing")]
impl TextureId {
    /// Constructs a synthetic identifier for unit tests outside `aethereal-render`.
    #[must_use]
    pub const fn for_test(id: u64) -> Self {
        Self { id }
    }
}

/// A 3D texture the renderer made, which any actor handed it may sample, and whose maker may write when writable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.texture_3d_id")]
pub struct Texture3dId {
    id: u64,
}

impl Texture3dId {
    /// The numeric identifier assigned by the renderer.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.id
    }
}

#[cfg(any(feature = "host", test))]
impl Texture3dId {
    /// Constructs a 3D texture identifier for host-side renderer internals.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self { id }
    }
}

#[cfg(feature = "testing")]
impl Texture3dId {
    /// Constructs a synthetic identifier for unit tests outside `aethereal-render`.
    #[must_use]
    pub const fn for_test(id: u64) -> Self {
        Self { id }
    }
}

/// What the renderer answers [`CreateTexture`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.textured")]
pub enum Textured {
    Made(TextureId),
    Refused(TextureRefused),
}

/// What the renderer answers [`CreateTexture3d`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.textured_3d")]
pub enum Textured3d {
    Made(Texture3dId),
    Refused(Texture3dRefused),
}

/// Why a texture was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.texture_refused")]
pub enum TextureRefused {
    /// A side is zero, or longer than the GPU's longest.
    Size { width: u32, height: u32, most: u32 },
    /// The pixels are not the bytes the size and format take.
    Pixels { bytes: u64, expected: u64 },
}

/// Why a 3D texture was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.texture_3d_refused")]
pub enum Texture3dRefused {
    /// A side is zero, or longer than the GPU's longest 3D side (`max_texture_dimension_3d`).
    Size { width: u32, height: u32, depth: u32, most: u32 },
    /// The volume's byte size exceeds the maximum allowed (`most_bytes`).
    Volume { bytes: u64, most_bytes: u64 },
    /// `writable` was requested with a format that WebGPU does not permit as a storage texture.
    Format { format: TextureFormat },
    /// The pixels are not the bytes the volume and format take.
    Pixels { bytes: u64, expected: u64 },
}

/// The byte size of a 3D volume of `(width, height, depth)` texels in `format`, saturating on overflow.
#[must_use]
pub const fn volume_bytes((width, height, depth): (u32, u32, u32), format: TextureFormat) -> u64 {
    let slice = (width as u64).saturating_mul(height as u64);
    let voxels = slice.saturating_mul(depth as u64);

    voxels.saturating_mul(format.bytes() as u64)
}

/// Checks a texture before it is made: each side is at least one pixel and at most `most`, the GPU's longest, and
/// `pixels` are the bytes its size and format take.
///
/// # Errors
///
/// Why it would not be made as asked.
pub fn check(width: u32, height: u32, format: TextureFormat, pixels: &[u8], most: u32) -> Result<(), TextureRefused> {
    let fits = (1..=most).contains(&width) && (1..=most).contains(&height);
    if !fits {
        return Err(TextureRefused::Size { width, height, most });
    }
    let expected = u64::from(width) * u64::from(height) * u64::from(format.bytes());
    let bytes = pixels.len() as u64;
    if bytes != expected {
        return Err(TextureRefused::Pixels { bytes, expected });
    }

    Ok(())
}

/// Checks a 3D texture before it is made: each side is at least one texel and at most `most`
/// (`max_texture_dimension_3d`), a writable volume uses a WebGPU-portable storage format, the volume fits within
/// `most_bytes`, and `pixels` is either the exact volume byte size or empty when `writable` is `true`.
///
/// # Errors
///
/// Why it would not be made as asked.
pub fn check_3d(
    (width, height, depth): (u32, u32, u32),
    format: TextureFormat,
    writable: bool,
    pixels: &[u8],
    (most, most_bytes): (u32, u64),
) -> Result<(), Texture3dRefused> {
    let fits = (1..=most).contains(&width) && (1..=most).contains(&height) && (1..=most).contains(&depth);
    if !fits {
        return Err(Texture3dRefused::Size { width, height, depth, most });
    }
    let unsupported_storage = writable && format.storage_3d().is_none();
    if unsupported_storage {
        return Err(Texture3dRefused::Format { format });
    }
    let expected = volume_bytes((width, height, depth), format);
    if expected > most_bytes {
        return Err(Texture3dRefused::Volume { bytes: expected, most_bytes });
    }
    let bytes = pixels.len() as u64;
    let zeroed = writable && bytes == 0;
    if !zeroed && bytes != expected {
        return Err(Texture3dRefused::Pixels { bytes, expected });
    }

    Ok(())
}

//! Host-side `wgpu::TextureFormat` conversions for [`ColourFormat`] and [`DepthFormat`] (ADR-0021).

use crate::shape::{ColourFormat, DepthFormat};

impl DepthFormat {
    /// The format, as wgpu names it: none when the pass holds no depth.
    #[must_use]
    pub const fn wgpu(self) -> Option<wgpu::TextureFormat> {
        match self {
            Self::None => None,
            Self::Depth16Unorm => Some(wgpu::TextureFormat::Depth16Unorm),
            Self::Depth32Float => Some(wgpu::TextureFormat::Depth32Float),
        }
    }
}

impl ColourFormat {
    /// The format, as wgpu names it.
    #[must_use]
    pub const fn wgpu(self) -> wgpu::TextureFormat {
        match self {
            Self::Rgba8 => wgpu::TextureFormat::Rgba8Unorm,
            Self::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::Bgra8 => wgpu::TextureFormat::Bgra8Unorm,
            Self::Bgra8Srgb => wgpu::TextureFormat::Bgra8UnormSrgb,
            Self::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
            Self::R32Uint => wgpu::TextureFormat::R32Uint,
            Self::R8 => wgpu::TextureFormat::R8Unorm,
        }
    }

    /// Whether it holds whole numbers, which a fragment stage writes as `u32` and nothing blends.
    #[must_use]
    pub const fn is_whole(self) -> bool {
        matches!(self, Self::R32Uint)
    }

    /// Bytes per sample counted against WebGPU `max_color_attachment_bytes_per_sample`.
    #[must_use]
    pub const fn target_bytes_per_sample(self) -> u32 {
        match self {
            Self::R8 => 1,
            Self::Rgba8 | Self::Rgba8Srgb | Self::Bgra8 | Self::Bgra8Srgb | Self::R32Uint => 4,
            Self::Rgba16Float => 8,
        }
    }

    /// Component alignment in bytes counted against WebGPU `max_color_attachment_bytes_per_sample`.
    #[must_use]
    pub const fn target_alignment_bytes(self) -> u32 {
        match self {
            Self::R8 | Self::Rgba8 | Self::Rgba8Srgb | Self::Bgra8 | Self::Bgra8Srgb => 1,
            Self::Rgba16Float => 2,
            Self::R32Uint => 4,
        }
    }

    /// The format wgpu names `format`: none for one no pass draws into.
    #[must_use]
    pub const fn of(format: wgpu::TextureFormat) -> Option<Self> {
        match format {
            wgpu::TextureFormat::Rgba8Unorm => Some(Self::Rgba8),
            wgpu::TextureFormat::Rgba8UnormSrgb => Some(Self::Rgba8Srgb),
            wgpu::TextureFormat::Bgra8Unorm => Some(Self::Bgra8),
            wgpu::TextureFormat::Bgra8UnormSrgb => Some(Self::Bgra8Srgb),
            wgpu::TextureFormat::Rgba16Float => Some(Self::Rgba16Float),
            wgpu::TextureFormat::R32Uint => Some(Self::R32Uint),
            wgpu::TextureFormat::R8Unorm => Some(Self::R8),
            _ => None,
        }
    }
}

/// Total colour attachment bytes per sample across `formats` as WebGPU computes it against
/// `limits.max_color_attachment_bytes_per_sample`.
#[must_use]
pub fn colour_attachment_bytes_per_sample(formats: &[ColourFormat]) -> u32 {
    let mut total = 0_u32;
    for format in formats {
        let alignment = format.target_alignment_bytes();
        let aligned = total.next_multiple_of(alignment);
        total = aligned.saturating_add(format.target_bytes_per_sample());
    }

    total
}

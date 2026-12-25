//! Host-side `wgpu::TextureFormat` conversions for [`ColourFormat`], [`ColourTarget`], and [`DepthFormat`] (ADR-0021).

use crate::shape::{ColourFormat, ColourTarget, DepthFormat};

impl ColourTarget {
    /// Whether this colour target holds whole numbers, which a fragment stage writes as `u32` and nothing blends.
    #[must_use]
    pub const fn is_whole(self) -> bool {
        match self {
            Self::None => false,
            Self::Format(format) => format.is_whole(),
        }
    }
}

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

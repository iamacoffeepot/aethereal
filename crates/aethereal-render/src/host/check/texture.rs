//! Host-side `wgpu::TextureFormat` conversion for [`TextureFormat`] (ADR-0021).

use crate::texture::TextureFormat;

impl TextureFormat {
    /// The format, as wgpu names it.
    #[must_use]
    pub const fn wgpu(self) -> wgpu::TextureFormat {
        match self {
            Self::Rgba8 => wgpu::TextureFormat::Rgba8Unorm,
            Self::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::R8 => wgpu::TextureFormat::R8Unorm,
            Self::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
        }
    }
}

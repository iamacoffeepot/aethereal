//! Host-side `wgpu::TextureFormat` and `naga::StorageFormat` conversions for texture formats (ADR-0021, ADR-0026).

use crate::texture::{StorageTexture3dFormat, TextureFormat};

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

impl StorageTexture3dFormat {
    /// The format, as wgpu names it for a `STORAGE_BINDING` 3D texture.
    #[must_use]
    pub const fn wgpu(self) -> wgpu::TextureFormat {
        match self {
            Self::Rgba8 => wgpu::TextureFormat::Rgba8Unorm,
            Self::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
        }
    }

    /// The format, as naga names it in `TypeInner::Image { class: ImageClass::Storage { format, .. }, .. }`.
    #[must_use]
    pub const fn naga(self) -> naga::StorageFormat {
        match self {
            Self::Rgba8 => naga::StorageFormat::Rgba8Unorm,
            Self::Rgba16Float => naga::StorageFormat::Rgba16Float,
        }
    }
}

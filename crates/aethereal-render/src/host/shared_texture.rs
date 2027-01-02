//! Host-only zero-copy shared GPU texture adoption messages on [`Renderer`](crate::Renderer) (ADR-0077 Phase C).
//!
//! Only host actors running in the same process on the same `wgpu::Device` send these messages; textures are passed
//! directly via typed [`Given<SharedTexture>`] host-resource mail with zero side-tables or locks, gated behind the
//! `host` feature so WASM guests incur zero wire bloat (ADR-0006, ADR-0010).

use crate::texture::{TextureFormat, TextureId};
use aethereal_actor::{Given, Resource};
use aethereal_data::{Bound, Plain};

/// Same-device `wgpu::Texture` transferred directly between host actors via [`Given<SharedTexture>`] (ADR-0010,
/// ADR-0077 Phase C).
#[derive(Debug, Clone)]
pub struct SharedTexture(pub wgpu::Texture);

impl Resource for SharedTexture {}

/// Host-only request asking [`Renderer`](crate::Renderer) to adopt a same-device `wgpu::Texture` handed directly via
/// [`Given<SharedTexture>`] as a first-class [`TextureId`] with zero CPU copies.
///
/// The adopting actor owns the returned [`TextureId`] and releases it via [`Release::Texture`](crate::Release::Texture)
/// (or automatically when the adopting actor ends). Answered with [`SharedTextureAdopted`].
#[derive(Debug, Bound)]
#[kind(name = "aether.render.adopt_shared_texture")]
pub struct AdoptSharedTexture {
    pub texture: Given<SharedTexture>,
}

/// Host-only request asking [`Renderer`](crate::Renderer) to rebind an existing adopted [`TextureId`] in-place to a
/// new same-device `wgpu::Texture` handed via [`Given<SharedTexture>`] (for example after an offscreen viewport resize
/// or reset), updating all existing placements and bind groups referencing `id`. Answered with
/// [`SharedTextureRebound`].
#[derive(Debug, Bound)]
#[kind(name = "aether.render.rebind_shared_texture")]
pub struct RebindSharedTexture {
    pub id: TextureId,
    pub texture: Given<SharedTexture>,
}

/// Host-only notification telling [`Renderer`](crate::Renderer) that an adopted shared texture's GPU contents were
/// updated by another pass on the shared `wgpu::Device` so the next parent frame redraws it even when idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.mark_shared_texture_dirty")]
pub struct MarkSharedTextureDirty {
    pub texture: TextureId,
}

/// Why a shared GPU texture adoption or rebind request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.shared_texture_refused")]
pub enum SharedTextureRefused {
    /// The `wgpu::Texture` was not created with `wgpu::TextureUsages::TEXTURE_BINDING`.
    MissingTextureBinding,
    /// The `wgpu::Texture` uses a format not supported for sampled 2D colour textures.
    UnsupportedFormat,
    /// The target [`TextureId`] does not exist in the renderer.
    UnknownTexture,
    /// The caller does not own the target [`TextureId`], or it is not an adopted shared texture.
    NotOwner,
}

/// Answer to [`AdoptSharedTexture`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.shared_texture_adopted")]
pub enum SharedTextureAdopted {
    /// Texture was adopted zero-copy under this [`TextureId`].
    Adopted(TextureId),
    /// Adoption was refused.
    Refused(SharedTextureRefused),
}

/// Answer to [`RebindSharedTexture`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.shared_texture_rebound")]
pub enum SharedTextureRebound {
    /// Existing [`TextureId`] and all placements binding it now sample the updated `wgpu::Texture`.
    Rebound,
    /// Rebinding was refused.
    Refused(SharedTextureRefused),
}

/// Maps a `wgpu::TextureFormat` of an external same-device 2D colour texture to its sampled [`TextureFormat`].
#[must_use]
pub(crate) const fn shared_texture_format(format: wgpu::TextureFormat) -> Option<TextureFormat> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm => Some(TextureFormat::Rgba8),
        wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb => Some(TextureFormat::Rgba8Srgb),
        wgpu::TextureFormat::R8Unorm => Some(TextureFormat::R8),
        wgpu::TextureFormat::Rgba16Float => Some(TextureFormat::Rgba16Float),
        _ => None,
    }
}

//! The host/GPU side of the renderer (ADR-0021): device ownership, resource tables, window surfaces,
//! TrueType reading & MSDF generation, marks read from SVG (ADR-0061), validation, and the host `Renderer` actor
//! implementation.

#[cfg(test)]
pub mod asked;
pub mod check;
pub mod font;
pub mod gpu;
pub mod image;
pub mod made;
pub mod mapping;
pub mod mark;
pub mod picking;
pub mod renderer;
pub mod shared_texture;
pub mod surface;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub mod test_gpu;
pub mod text;

pub use gpu::{Gpu, SharedGpuHandle};
pub use renderer::RendererConfig;
pub use shared_texture::{
    AdoptSharedTexture, MarkSharedTextureDirty, RebindSharedTexture, SharedTexture, SharedTextureAdopted,
    SharedTextureRebound, SharedTextureRefused,
};

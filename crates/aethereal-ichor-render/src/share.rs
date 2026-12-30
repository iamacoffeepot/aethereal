use aethereal_data::Plain;
use aethereal_render::frame::Frame;
use aethereal_render::storage::StorageId;
use aethereal_render::texture::TextureId;
use aethereal_render::uniforms::UniformsId;

/// Asks [`Stage`](crate::Stage) what a program of the world's own binds to be lit as the stage is. Answered with
/// [`Shared`] once the stage's frames are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.share")]
pub struct Share;

/// What [`Share`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.shared")]
pub enum Shared {
    /// What to bind.
    Shared(SceneBindings),
    /// The renderer refused the stage its frames.
    Renderer,
}

/// What the shader package's `scene` binds in group 2, in this order. The ids stand for as long as the
/// stage does, but a texture's frame, which is another after a [`Resize`](crate::Resize).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct SceneBindings {
    /// The frame it joins, in the passes [`Census`](crate::Census), [`Surfaces`](crate::Surfaces), and
    /// [`Veils`](crate::Veils). A window's draws whoever joins it, and a texture's the stage's own performers alone.
    pub frame: Frame,
    /// The camera, the mood, the key light and its shadow's projection.
    pub scene: UniformsId,
    /// The glows and the soles chosen for this frame.
    pub lights: StorageId,
    /// The key light's shadow.
    pub casts: TextureId,
    /// The moving air, which `air` of the package reads: its wind, its gusts, and its wakes.
    pub air: UniformsId,
}

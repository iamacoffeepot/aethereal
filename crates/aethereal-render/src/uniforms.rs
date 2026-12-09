//! Uniforms: the bytes a program's uniform block is bound to, made and written by one actor, as a camera writes its
//! view each frame (ADR-0023).

use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain};

/// Asks the renderer for uniforms holding `bytes`, whose size is fixed from then. Answered with [`Uniformed`].
#[derive(Bound)]
#[kind(name = "aether.render.create_uniforms")]
pub struct CreateUniforms {
    pub bytes: Bytes,
}

/// Writes `bytes` over the bytes of `uniforms` from the byte `first`. Only their maker may write them, and nothing is
/// answered: a write that does not fit is logged, and the bytes are left as they were.
#[derive(Bound)]
#[kind(name = "aether.render.write_uniforms")]
pub struct WriteUniforms {
    pub uniforms: UniformsId,
    pub first: u32,
    pub bytes: Bytes,
}

/// Uniforms the renderer made, which any actor handed them may bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.uniforms_id")]
pub struct UniformsId {
    pub(crate) id: u64,
}

#[cfg(feature = "testing")]
impl UniformsId {
    /// Constructs a synthetic identifier for unit tests outside `aethereal-render`.
    #[must_use]
    pub const fn for_test(id: u64) -> Self {
        Self { id }
    }
}

/// What the renderer answers [`CreateUniforms`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.uniformed")]
pub enum Uniformed {
    Made(UniformsId),
    Refused(UniformsRefused),
}

/// Why uniforms were not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.uniforms_refused")]
pub enum UniformsRefused {
    /// There are no bytes, or they are no whole number of four, or more than the `most` the GPU binds as a uniform
    /// block.
    Size { bytes: u64, most: u64 },
}

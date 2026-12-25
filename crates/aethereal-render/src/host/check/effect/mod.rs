//! Host-side validation of post-process effects and shared fullscreen cover shader (ADR-0021).

#[cfg(test)]
mod tests;

use crate::effect::{CreateEffect, Read};
use crate::host::check::program::{
    check_bindings, check_fixed, check_outputs, check_reads_only, check_stages, check_uses, entry, parsed, used,
};
use crate::program::{ProgramRefused, Stage, TargetStates};
use crate::shape::DepthFormat;
use naga::{ImageClass, ScalarKind};

impl Read {
    /// How a shader declares a texture read so, as naga names it.
    pub(crate) const fn class(self) -> ImageClass {
        match self {
            Self::Float => ImageClass::Sampled { kind: ScalarKind::Float, multi: false },
            Self::Uint => ImageClass::Sampled { kind: ScalarKind::Uint, multi: false },
            Self::Depth => ImageClass::Depth { multi: false },
        }
    }
}

/// The renderer's vertex stage of every effect: one triangle over the whole target, writing where each pixel is across
/// it from its top left at location 0.
pub const COVER: &str = "
struct Covered {
    @builtin(position) at: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn cover(@builtin(vertex_index) corner: u32) -> Covered {
    let uv = vec2(f32((corner << 1u) & 2u), f32(corner & 2u));
    return Covered(vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}
";

/// The entry point of [`COVER`].
pub const COVER_ENTRY: &str = "cover";

/// Checks an effect before it is made, with `wgsl` the WGSL its blob holds: that its shape holds no depth, targets
/// one colour attachment, and takes its blend, that it binds nothing in group 0 and what it binds after within
/// `limits`, storage only to read, and that the WGSL is a valid module whose fragment stage reads what the renderer's
/// vertex stage writes, writes the colour its shape draws, reads each target in group 0 as `reads` says, and binds only
/// what `bindings` lists.
///
/// # Errors
///
/// Why it would not be made as asked.
pub fn check(create: &CreateEffect, wgsl: &str, limits: &wgpu::Limits) -> Result<(), ProgramRefused> {
    if create.shape.depth != DepthFormat::None {
        return Err(ProgramRefused::EffectDepth);
    }
    if create.shape.is_depth_only() {
        return Err(ProgramRefused::Output);
    }
    if create.shape.single_colour().is_none() {
        return Err(ProgramRefused::Targets);
    }
    let states = check_fixed(TargetStates::uniform(create.blend), create.shape)?;
    let reserved = create.bindings.iter().find(|listed| listed.group == 0);
    if let Some(listed) = reserved {
        return Err(ProgramRefused::Reserved { binding: listed.binding });
    }
    // An effect reads a handful of targets, far below what a `u32` counts.
    let reads = u32::try_from(create.reads.len()).unwrap_or(u32::MAX);
    check_bindings(&create.bindings, reads, limits)?;
    check_reads_only(&create.bindings)?;

    let (cover, _) = parsed(COVER)?;
    let (module, info) = parsed(wgsl)?;
    let vertex = entry(&cover, Stage::Vertex, COVER_ENTRY)?;
    let fragment = entry(&module, Stage::Fragment, &create.fragment)?;
    check_stages((&cover, vertex), (&module, fragment), limits)?;
    check_outputs(&module, fragment, create.shape, &states)?;
    // Group 0 is its reads' whatever their count, and it lists nothing there, so one that reads none binds nothing
    // there.
    check_uses(&module, &info, fragment, |group, binding| used(&create.bindings, &create.reads, group, binding))
}

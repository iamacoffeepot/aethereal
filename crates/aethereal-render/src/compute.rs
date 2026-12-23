//! Compute programs: WGSL a compute pipeline is made from, with what it binds, asked for by any actor and checked as
//! they are made, as programs are, so a dispatch with one cannot fail (ADR-0026).

use crate::effect::Read;
use crate::program::{Binding, ProgramRefused};
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain, Str};

/// Asks the renderer for a compute program: the compute stage `entry` of the WGSL the blob `wgsl` holds as UTF-8,
/// binding what `bindings` lists, storage to read or to write. Answered with [`Computed`].
///
/// Its workgroup size is read from the stage's `@workgroup_size`, which is constant, as a module that declares a
/// constant a pipeline overrides is refused. The WGSL travels as a blob, as a program's does.
///
/// It reads the targets `reads` names of the pass it is dispatched in, the first at `@group(0) @binding(0)`, the next
/// at binding 1, as a draw program does: one that reads any lists nothing in group 0, and one that reads none keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.render.create_compute")]
pub struct CreateCompute {
    pub wgsl: Bytes,
    pub entry: Str,
    pub bindings: Vec<Binding>,
    pub reads: Vec<Read>,
}

/// A compute program the renderer made, which any actor handed it may dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.compute_id")]
pub struct ComputeId {
    pub(crate) id: u64,
}

/// What the renderer answers [`CreateCompute`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.computed")]
pub enum Computed {
    Made(ComputeId),
    Refused(ProgramRefused),
}

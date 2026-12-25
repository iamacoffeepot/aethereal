//! Placements: one thing drawn, a mesh for each of a count of instances, joining passes of frames each with a program
//! and what the program binds, asked for by any actor and checked as it is made, so drawing it cannot fail (ADR-0023,
//! ADR-0025).

use crate::frame::Frame;
use crate::instances::InstancesId;
use crate::mesh::MeshId;
use crate::pass::{Pass, PassName};
use crate::program::ProgramId;
use crate::storage::StorageId;
use crate::texture::{Texture3dId, TextureId};
use crate::uniforms::UniformsId;
use aethereal_data::Plain;

/// Asks the renderer to draw `mesh` for each of `instances` in every pass `joins` names, once in each, wherever its
/// maker's last [`DrawList`](crate::draw_list::DrawList) holds it, in the order the lists are walked, until it is
/// released (ADR-0055). Answered with [`Placed`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.place")]
pub struct Place {
    pub mesh: MeshId,
    pub instances: Drawn,
    pub joins: Vec<Join>,
}

/// One pass a placement draws in: the pass `pass` of `frame`, drawn with `program`, binding what `bindings` names at
/// each place the program binds, where its maker's list holds it (ADR-0055).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.join")]
pub struct Join {
    pub frame: Frame,
    pub pass: PassName,
    pub program: ProgramId,
    pub bindings: Vec<Bind>,
}

impl Join {
    /// The pass `P` of `frame`, drawn with `program`, binding `bindings`: the pass named by its type.
    #[must_use]
    pub const fn to<P: Pass>(frame: Frame, program: ProgramId, bindings: Vec<Bind>) -> Self {
        Self { frame, pass: PassName::of::<P>(), program, bindings }
    }
}

/// How many times a placement is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.drawn")]
pub enum Drawn {
    /// This many times, for a program that reads nothing per instance.
    Count(u32),
    /// Once for each record these instances hold at each frame, for a program that reads records of their layout.
    Records(InstancesId),
    /// As the five words of `storage` from the byte `at` hold at each frame, for a program that reads nothing per
    /// instance: its index count, instance count, first index, base vertex, and first instance, as compute or the
    /// storage's maker wrote them (ADR-0026).
    Indirect { storage: StorageId, at: u64 },
}

/// What a placement binds at one place its program binds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bind")]
pub struct Bind {
    pub group: u32,
    pub binding: u32,
    pub to: Resource,
}

/// What is bound: uniforms to a uniform block, storage to a storage buffer, a 2D or 3D texture to a texture or
/// storage-texture slot, a way of sampling to a filtering sampler, or a way of comparing and filtering depth to a
/// comparison sampler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.resource")]
pub enum Resource {
    Uniforms(UniformsId),
    Storage(StorageId),
    Texture(TextureId),
    Texture3d(Texture3dId),
    Sampler(Sampling),
    ComparisonSampler(ComparisonSampling),
}

/// How a comparison sampler tests and filters a depth texture, such as 2x2 hardware PCF for shadow maps. The renderer
/// keeps one sampler for each way, so none is made explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.comparison_sampling")]
pub struct ComparisonSampling {
    pub filter: Filter,
    pub wrap: Wrap,
    pub compare: Compare,
}

impl ComparisonSampling {
    /// Standard 2x2 hardware PCF shadow-map sampling: linear filtering, clamped to edge, `<=` depth compare.
    pub const SHADOW_PCF: Self = Self { filter: Filter::Linear, wrap: Wrap::Clamp, compare: Compare::LessEqual };
}

/// How a comparison sampler compares a reference depth against a sampled depth texel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.compare")]
pub enum Compare {
    /// Passes when the reference is strictly less than the sampled depth (`<`).
    Less,
    /// Passes when the reference is less than or equal to the sampled depth (`<=`), standard for shadow maps.
    LessEqual,
    /// Passes when the reference is greater than the sampled depth (`>`), for reversed-Z shadow maps.
    Greater,
    /// Passes when the reference is greater than or equal to the sampled depth (`>=`), for reversed-Z shadow maps.
    GreaterEqual,
}

/// How a sampler reads a texture. The renderer keeps one sampler for each way, so none is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.sampling")]
pub struct Sampling {
    pub filter: Filter,
    pub wrap: Wrap,
}

/// How a sampler reads between texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.filter")]
pub enum Filter {
    /// It blends the nearest texels.
    Linear,
    /// It takes the nearest texel.
    Nearest,
}

/// How a sampler reads past a texture's edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.wrap")]
pub enum Wrap {
    /// It reads the edge.
    Clamp,
    /// It reads the texture again.
    Repeat,
}

/// A placement the renderer made, which only its maker may release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.placement_id")]
pub struct PlacementId {
    pub(crate) id: u64,
}

#[cfg(feature = "testing")]
impl PlacementId {
    /// Constructs a synthetic identifier for unit tests outside `aethereal-render`.
    #[must_use]
    pub const fn for_test(id: u64) -> Self {
        Self { id }
    }
}

/// What the renderer answers [`Place`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.placed")]
pub enum Placed {
    Made(PlacementId),
    Refused(PlacementRefused),
}

/// Why a placement was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.placement_refused")]
pub enum PlacementRefused {
    /// No mesh is kept under the id: never made, or released.
    Mesh,
    /// No instances are kept under the id.
    Instances,
    /// No storage is kept under the id it reads its counts from.
    Storage,
    /// Its counts, five words from the byte `at`, lie off a word or past the storage's `bytes`.
    Arguments { at: u64, bytes: u64 },
    /// It joins no pass, and would draw nothing.
    Unjoined,
    /// Its join at `join`, counted from zero, was refused.
    Join { join: u32, why: JoinRefused },
}

/// Why one join of a placement was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.join_refused")]
pub enum JoinRefused {
    /// No frame is kept as the one named.
    Frame,
    /// The frame has no pass of the name that draws: none of the name, or a compute pass.
    Pass,
    /// An earlier join of the placement joins the same pass of the same frame.
    Twice,
    /// It binds the texture of the frame it joins, or of a frame that reads that frame, through frames between or at
    /// once, or storage such a frame writes: frames would read each other round, each what the other drew a `Render`
    /// before.
    Round,
    /// No program is kept under the id: never made, or released.
    Program,
    /// The program is made against another shape than the pass draws into.
    Shape,
    /// The program reads targets of other kinds, or another count of them, than the pass reads (ADR-0025).
    Reads,
    /// The mesh's layout is not the program's vertex layout.
    Layout,
    /// What is drawn is not what the program reads per instance: records for a program that reads none, a count, given
    /// or held by storage, for one that reads records, or records of another layout.
    Drawn,
    /// The program binds a place nothing is bound to.
    Unbound { group: u32, binding: u32 },
    /// Something is bound to a place the program does not bind.
    Unlisted { group: u32, binding: u32 },
    /// Two are bound to one place.
    Repeated { group: u32, binding: u32 },
    /// What is bound names nothing kept: uniforms, storage, or a texture never made, or released.
    Missing { group: u32, binding: u32 },
    /// What is bound is not of the kind the program binds there, or uniforms or storage are smaller than the program
    /// binds there.
    Mismatch { group: u32, binding: u32 },
}

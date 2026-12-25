//! Programs: WGSL a pipeline is made from, with the vertex buffer it reads, what it binds, and its fixed state, asked
//! for by any actor and checked as they are made, so a draw with one cannot fail (ADR-0021).

use crate::effect::Read;
use crate::mesh::{MeshRefused, VertexLayout};
use crate::shape::Shape;
pub use crate::texture::StorageTexture3dFormat;
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain, Str};

/// Asks the renderer for a program: the WGSL the blob `wgsl` holds as UTF-8, drawn from its vertex stage `vertex` and
/// its fragment stage `fragment`, reading vertices laid out as `layout` says and what `instances` says once per
/// instance, binding what `bindings` lists, reading the targets of its frame `reads` names, with the fixed state
/// `state`, drawing into passes of the shape `shape` (ADR-0025). Answered with [`Programmed`].
///
/// A program that reads targets binds them in group 0, the first at `@binding(0)`, its fragment stage loading each at
/// its pixel, and lists nothing there; one that reads none binds what it lists from group 0, as every draw program did
/// before draws read. It joins only a pass that reads targets of those kinds, in that order.
///
/// The WGSL travels as a blob, as a mesh's vertices do, so a shader longer than the engine reads of one piece of mail
/// can still be asked for.
///
/// On colour shapes, the renderer adds the picking step to its fragment stage, in a group of its own after the
/// program's last, with a uniform block and a storage buffer, so a colour program binds one group, one uniform block,
/// and one storage buffer fewer than the GPU has; names beginning `aethereal_pick` and `AetherealPick` are the step's
/// (ADR-0055). Depth-only shapes skip picking injection and allow an empty `fragment` entry point (vertex-only depth
/// pass) or a fragment stage with no `@location(...)` outputs (such as an alpha-discard shadow caster).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.render.create_program")]
pub struct CreateProgram {
    pub wgsl: Bytes,
    pub vertex: Str,
    pub fragment: Str,
    pub layout: VertexLayout,
    pub instances: PerInstance,
    pub bindings: Vec<Binding>,
    pub reads: Vec<Read>,
    pub state: Fixed,
    pub shape: Shape,
}

/// What a program's vertex stage reads once per instance (ADR-0023).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.per_instance")]
pub enum PerInstance {
    /// Nothing: it is drawn a count of times, reading only its vertices.
    None,
    /// A record laid out so, from a second vertex buffer stepped once per instance, at locations the vertex layout
    /// does not read.
    Records(VertexLayout),
}

/// One thing a program binds: where, by its group and its binding in the group, and what.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.binding")]
pub struct Binding {
    pub group: u32,
    pub binding: u32,
    pub kind: BindingKind,
}

/// What a program binds at one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.binding_kind")]
pub enum BindingKind {
    /// A uniform block of `bytes`, at least what the shader reads of it.
    Uniform { bytes: u32 },
    /// A storage buffer the shader reads, or writes, as `access` says, of at least `bytes`: what the shader reads of
    /// it with any array whose length is the buffer's holding one element. Storage bound there is at least as large,
    /// and such an array holds as many elements as fit in the rest (ADR-0023). A draw program or an effect binds it
    /// only to read, from either stage; a compute program binds it either way (ADR-0026).
    Storage { bytes: u32, access: Access },
    /// A two-dimensional texture of floats, as every [`TextureFormat`](crate::texture::TextureFormat) is read.
    Texture,
    /// A three-dimensional texture of floats (`texture_3d<f32>`), sampled from draw, effect, or compute stages.
    Texture3d,
    /// A compute-writable three-dimensional storage texture (`texture_storage_3d<..., write>`), valid only in compute
    /// programs (ADR-0026).
    StorageTexture3d { format: StorageTexture3dFormat },
    /// A sampler that filters (`sampler` in WGSL).
    Sampler,
    /// A hardware comparison sampler for depth textures (`sampler_comparison` in WGSL, used with
    /// `textureSampleCompare`).
    ComparisonSampler,
}

/// How a shader binds a storage buffer: what a program says it does with it is what its shader declares (ADR-0026).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.access")]
pub enum Access {
    /// It only reads it, `var<storage, read>`.
    Read,
    /// It reads and writes it, `var<storage, read_write>`.
    Write,
}

/// What a program fixes as it is made: how it blends, how it tests depth, which faces it culls, and whether its alpha
/// is its coverage. It draws triangles, counter-clockwise in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.fixed")]
pub struct Fixed {
    pub blend: Blend,
    pub depth: Depth,
    pub cull: Cull,
    pub coverage: Coverage,
}

/// What share of a pixel's samples a program's fragment covers (ADR-0021).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.coverage")]
pub enum Coverage {
    /// The samples its triangle covers.
    Off,
    /// As many of the samples its triangle covers as its alpha is a share of, so a soft edge is drawn in one pass, in
    /// any order, with no blend: only on a shape of four samples.
    Alpha,
}

/// How a program's colour is laid over what is drawn already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.blend")]
pub enum Blend {
    /// It replaces it.
    Opaque,
    /// It is laid over it by its alpha.
    Alpha,
    /// It is added to it.
    Additive,
    /// It multiplies it, channel by channel, darkening it as a tint or a shadow does; the alpha drawn already is kept.
    Multiply,
}

/// Hardware polygon depth bias applied when rasterising into a depth target, such as a shadow map to avoid shadow
/// acne.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.depth_bias")]
pub struct DepthBias {
    /// Constant depth offset added to each fragment in units of the depth format's minimum resolvable difference.
    pub constant: i32,
    /// Slope-scaled depth offset in thousandths (for example `2000` for `2.0`), multiplied by the maximum depth slope
    /// of the polygon.
    pub slope_scale_thousandths: i32,
}

impl DepthBias {
    /// No depth bias.
    pub const NONE: Self = Self { constant: 0, slope_scale_thousandths: 0 };

    /// A standard shadow-map polygon offset (`constant: 2`, `slope_scale: 2.0`).
    pub const SHADOW: Self = Self { constant: 2, slope_scale_thousandths: 2000 };

    /// Constructs a depth bias from a constant offset and a `slope_scale` factor rounded to thousandths.
    #[must_use]
    pub fn new(constant: i32, slope_scale: f32) -> Self {
        let clamped = if slope_scale.is_finite() {
            slope_scale.clamp(-1_000_000.0, 1_000_000.0)
        } else {
            0.0
        };
        #[allow(clippy::cast_possible_truncation)]
        let slope_scale_thousandths = (clamped * 1000.0).round() as i32;

        Self { constant, slope_scale_thousandths }
    }

    /// The slope scale factor as a float for GPU rasterisation.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub const fn slope_scale(self) -> f32 {
        self.slope_scale_thousandths as f32 / 1000.0
    }
}

/// How a program tests and writes depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.depth")]
pub enum Depth {
    /// It neither tests nor writes it.
    Off,
    /// It draws only what is nearer than what is drawn, and writes nothing.
    Test,
    /// It draws only what is nearer, and writes its own depth.
    TestWrite,
    /// It draws only what is nearer, writes its own depth, and applies hardware polygon depth bias.
    TestWriteBiased(DepthBias),
}

/// Which faces of its triangles a program does not draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.cull")]
pub enum Cull {
    None,
    Back,
    Front,
}

/// A program the renderer made, which any actor handed it may draw with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.program_id")]
pub struct ProgramId {
    pub(crate) id: u64,
}

#[cfg(feature = "testing")]
impl ProgramId {
    /// Constructs a synthetic identifier for unit tests outside `aethereal-render`.
    #[must_use]
    pub const fn for_test(id: u64) -> Self {
        Self { id }
    }
}

/// What the renderer answers [`CreateProgram`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.programmed")]
pub enum Programmed {
    Made(ProgramId),
    Refused(ProgramRefused),
}

/// One of a program's two stages, or a compute program's one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.stage")]
pub enum Stage {
    Vertex,
    Fragment,
    Compute,
}

/// Why a program was not made.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.program_refused")]
pub enum ProgramRefused {
    /// The WGSL's bytes are not UTF-8: the first `valid` of them are.
    Utf8 { valid: u64 },
    /// The WGSL does not parse; `message` says where and why.
    Parse { message: Str },
    /// The WGSL parses, and is not a valid module; `message` says where and why.
    Invalid { message: Str },
    /// The module declares a constant that a pipeline overrides, which a program does not set.
    Overrides,
    /// The vertex layout is one no mesh could have.
    Layout { why: MeshRefused },
    /// The instance layout is one no instances could have.
    InstanceLayout { why: MeshRefused },
    /// The vertex and instance layouts both read `location`.
    Shared { location: u32 },
    /// The module has no entry point `name` of the stage.
    Entry { stage: Stage, name: Str },
    /// The vertex stage reads a location neither layout gives an attribute at.
    Input { location: u32 },
    /// The vertex stage reads an attribute as another kind of number than its format is.
    InputFormat { location: u32 },
    /// The fragment stage reads a location the vertex stage does not write, or writes as another type or
    /// interpolation.
    Stages { location: u32 },
    /// The fragment stage does not match the shape's colour target: for a colour shape, it does not write a
    /// `vec4<f32>` (or `u32`/vector for whole numbers) at location 0; for a depth-only shape, it declares a
    /// `@location(...)` colour output.
    Output,
    /// It blends into a shape of whole numbers, which nothing blends.
    Blend,
    /// It tests or writes depth, or has a depth-only shape, and its shape holds no depth target.
    Depthless,
    /// It turns its alpha into coverage on a shape of one sample, which has nothing to cover.
    Coverage,
    /// An effect's shape holds depth: an effect draws over a whole target, and tests none.
    EffectDepth,
    /// An effect, or a draw or compute program that reads targets, lists a binding in group 0, where what it reads is bound.
    Reserved { binding: u32 },
    /// The shader uses a binding `bindings` does not list.
    Unbound { group: u32, binding: u32 },
    /// The shader uses a binding as another kind than `bindings` lists, or reads more of a uniform block or a storage
    /// buffer than its bytes, or declares a storage buffer to be written that is listed to be read, or to be read that
    /// is listed to be written, or declares a storage texture with another format or access mode, or binds an
    /// unsupported texture kind.
    Mismatch { group: u32, binding: u32 },
    /// A draw program or an effect lists writable storage or a storage texture, which only a compute program writes
    /// (ADR-0026).
    Writes { group: u32, binding: u32 },
    /// `bindings` lists two at one place.
    Repeated { group: u32, binding: u32 },
    /// A binding's group is past the last the GPU has: for a draw program, the last is the picking step's.
    Group { group: u32 },
    /// A uniform block or a storage buffer is empty, or larger than the GPU binds.
    Size { group: u32, binding: u32 },
    /// `bindings` lists more of one kind than the GPU binds in a stage.
    Many { kind: BindingKind },
    /// A compute program's workgroup, of `size` invocations along each dimension, is more than the GPU runs: more
    /// along one dimension, or more in all.
    Workgroup { size: [u32; 3] },
    /// A compute program's workgroup memory, `bytes` as WebGPU counts it, is more than the GPU gives a workgroup.
    WorkgroupMemory { bytes: u64 },
}

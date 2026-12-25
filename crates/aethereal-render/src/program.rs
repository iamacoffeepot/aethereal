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

impl CreateProgram {
    /// Starts a draw program from `wgsl`, `vertex`, `fragment`, `layout`, and `shape`, defaulting to opaque blending,
    /// depth off, no culling, no alpha-to-coverage, no per-instance records, and no bindings or pass reads.
    #[must_use]
    pub fn new(wgsl: Bytes, vertex: Str, fragment: Str, layout: VertexLayout, shape: Shape) -> Self {
        Self {
            wgsl,
            vertex,
            fragment,
            layout,
            instances: PerInstance::None,
            bindings: Vec::new(),
            reads: Vec::new(),
            state: Fixed::uniform(Blend::Opaque, Depth::Off, Cull::None, Coverage::Off),
            shape,
        }
    }

    /// Sets per-instance vertex records with `layout`.
    #[must_use]
    pub fn with_instances(mut self, layout: VertexLayout) -> Self {
        self.instances = PerInstance::Records(layout);
        self
    }

    /// Replaces the declared resource bindings with `bindings`.
    #[must_use]
    pub fn with_bindings(mut self, bindings: Vec<Binding>) -> Self {
        self.bindings = bindings;
        self
    }

    /// Appends one resource binding at `@group(group) @binding(binding)`.
    #[must_use]
    pub fn with_binding(mut self, group: u32, binding: u32, kind: BindingKind) -> Self {
        self.bindings.push(Binding { group, binding, kind });
        self
    }

    /// Sets the frame targets read at group 0.
    #[must_use]
    pub fn with_reads(mut self, reads: Vec<Read>) -> Self {
        self.reads = reads;
        self
    }

    /// Replaces the fixed pipeline state.
    #[must_use]
    pub const fn with_state(mut self, state: Fixed) -> Self {
        self.state = state;
        self
    }

    /// Sets uniform blending across all colour targets with all colour channels written.
    #[must_use]
    pub const fn with_blend(mut self, blend: Blend) -> Self {
        self.state.targets = TargetStates::uniform(blend);
        self
    }

    /// Sets explicit per-target blend and write-mask states.
    #[must_use]
    pub const fn with_targets(mut self, targets: TargetStates) -> Self {
        self.state.targets = targets;
        self
    }

    /// Sets fixed depth testing and writing state.
    #[must_use]
    pub const fn with_depth(mut self, depth: Depth) -> Self {
        self.state.depth = depth;
        self
    }

    /// Sets triangle face culling mode.
    #[must_use]
    pub const fn with_cull(mut self, cull: Cull) -> Self {
        self.state.cull = cull;
        self
    }

    /// Sets alpha-to-coverage mode.
    #[must_use]
    pub const fn with_coverage(mut self, coverage: Coverage) -> Self {
        self.state.coverage = coverage;
        self
    }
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

impl Binding {
    /// Declares a binding of `kind` at `@group(group) @binding(binding)`.
    #[must_use]
    pub const fn new(group: u32, binding: u32, kind: BindingKind) -> Self {
        Self { group, binding, kind }
    }

    /// Declares a uniform buffer binding of `bytes` bytes.
    #[must_use]
    pub const fn uniform(group: u32, binding: u32, bytes: u32) -> Self {
        Self { group, binding, kind: BindingKind::Uniform { bytes } }
    }

    /// Declares a read-only storage buffer binding of at least `bytes` bytes.
    #[must_use]
    pub const fn storage_read(group: u32, binding: u32, bytes: u32) -> Self {
        Self { group, binding, kind: BindingKind::Storage { bytes, access: Access::Read } }
    }

    /// Declares a read-write storage buffer binding of at least `bytes` bytes.
    #[must_use]
    pub const fn storage_write(group: u32, binding: u32, bytes: u32) -> Self {
        Self { group, binding, kind: BindingKind::Storage { bytes, access: Access::Write } }
    }

    /// Declares a 2D sampled float texture binding.
    #[must_use]
    pub const fn texture(group: u32, binding: u32) -> Self {
        Self { group, binding, kind: BindingKind::Texture }
    }

    /// Declares a 3D sampled float texture binding.
    #[must_use]
    pub const fn texture_3d(group: u32, binding: u32) -> Self {
        Self { group, binding, kind: BindingKind::Texture3d }
    }

    /// Declares a compute-writable 3D storage texture binding.
    #[must_use]
    pub const fn storage_texture_3d(group: u32, binding: u32, format: StorageTexture3dFormat) -> Self {
        Self { group, binding, kind: BindingKind::StorageTexture3d { format } }
    }

    /// Declares a filtering sampler binding.
    #[must_use]
    pub const fn sampler(group: u32, binding: u32) -> Self {
        Self { group, binding, kind: BindingKind::Sampler }
    }

    /// Declares a hardware comparison sampler binding.
    #[must_use]
    pub const fn comparison_sampler(group: u32, binding: u32) -> Self {
        Self { group, binding, kind: BindingKind::ComparisonSampler }
    }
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
    /// A three-dimensional sampled texture of floats (`texture_3d<f32>`), readable from any stage.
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

/// What a program fixes as it is made: how each colour target blends and writes, how it tests depth, which faces it
/// culls, and whether its alpha is its coverage. It draws triangles, counter-clockwise in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.fixed")]
pub struct Fixed {
    pub targets: TargetStates,
    pub depth: Depth,
    pub cull: Cull,
    pub coverage: Coverage,
}

impl Fixed {
    /// Uniform `blend` across every colour target with all colour channels written.
    #[must_use]
    pub const fn uniform(blend: Blend, depth: Depth, cull: Cull, coverage: Coverage) -> Self {
        Self { targets: TargetStates::uniform(blend), depth, cull, coverage }
    }

    /// Depth pre-pass fixed state: tests and writes depth (`Less`), writes no colour channels across any target.
    #[must_use]
    pub const fn depth_prepass(cull: Cull) -> Self {
        Self {
            targets: TargetStates::Uniform(TargetState::NONE),
            depth: Depth::TestWrite,
            cull,
            coverage: Coverage::Off,
        }
    }
}

/// Which colour channels a fragment stage writes to a colour target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.render.colour_write_mask")]
pub enum ColourWriteMask {
    /// Writes red, green, blue, and alpha (`wgpu::ColorWrites::ALL`).
    #[default]
    All,
    /// Writes no colour channels (`wgpu::ColorWrites::empty()`), as a depth pre-pass does.
    None,
}

/// Blend mode and colour-write mask for one colour target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.target_state")]
pub struct TargetState {
    pub blend: Blend,
    pub write_mask: ColourWriteMask,
}

impl TargetState {
    /// Opaque replacement writing all four colour channels.
    pub const OPAQUE: Self = Self::blend(Blend::Opaque);

    /// Standard alpha blending writing all four colour channels.
    pub const ALPHA: Self = Self::blend(Blend::Alpha);

    /// Additive blending (`One + One` for colour and alpha) writing all four colour channels.
    pub const ADDITIVE: Self = Self::blend(Blend::Additive);

    /// Multiplicative blending writing all four colour channels.
    pub const MULTIPLY: Self = Self::blend(Blend::Multiply);

    /// Weighted-blended OIT revealage (`rgb: One + One`, `a: Zero + OneMinusSrcAlpha`) writing all four channels.
    pub const REVEAL: Self = Self::blend(Blend::Reveal);

    /// No colour writes (`ColourWriteMask::None`), for depth pre-passes.
    pub const NONE: Self = Self { blend: Blend::Opaque, write_mask: ColourWriteMask::None };

    /// Writes all four colour channels using `blend`.
    #[must_use]
    pub const fn blend(blend: Blend) -> Self {
        Self { blend, write_mask: ColourWriteMask::All }
    }
}

/// Per-target blend modes and colour-write masks for a program's colour attachments (ADR-0021, ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.target_states")]
pub enum TargetStates {
    /// Applies one [`TargetState`] uniformly to every colour target in the pass's [`Shape`].
    Uniform(TargetState),
    /// Explicit per-target states for a 2-target pass.
    Two([TargetState; 2]),
    /// Explicit per-target states for a 3-target pass.
    Three([TargetState; 3]),
    /// Explicit per-target states for a 4-target pass.
    Four([TargetState; 4]),
}

impl TargetStates {
    /// Applies `blend` with [`ColourWriteMask::All`] uniformly to every target.
    #[must_use]
    pub const fn uniform(blend: Blend) -> Self {
        Self::Uniform(TargetState::blend(blend))
    }

    /// Builds target states from a slice of 1..=4 states, returning `None` if empty or over the limit.
    #[must_use]
    pub const fn from_slice(states: &[TargetState]) -> Option<Self> {
        match states {
            [a] => Some(Self::Uniform(*a)),
            [a, b] => Some(Self::Two([*a, *b])),
            [a, b, c] => Some(Self::Three([*a, *b, *c])),
            [a, b, c, d] => Some(Self::Four([*a, *b, *c, *d])),
            _ => None,
        }
    }

    /// Resolves per-target states for `count` colour targets, returning `None` if explicit states do not match `count`.
    #[must_use]
    pub fn resolve(self, count: usize) -> Option<Vec<TargetState>> {
        match self {
            Self::Uniform(state) => Some(vec![state; count]),
            Self::Two(states) if count == 2 => Some(states.to_vec()),
            Self::Three(states) if count == 3 => Some(states.to_vec()),
            Self::Four(states) if count == 4 => Some(states.to_vec()),
            Self::Two(_) | Self::Three(_) | Self::Four(_) => None,
        }
    }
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
    /// It is added to it: `One + One` for both colour and alpha.
    Additive,
    /// It multiplies it, channel by channel, darkening it as a tint or a shadow does; the alpha drawn already is kept.
    Multiply,
    /// Weighted-blended OIT revealage: colour adds (`One + One`), while alpha multiplies destination by
    /// `1 - src_alpha` (`Zero + OneMinusSrcAlpha`).
    Reveal,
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

/// How a fragment's depth is compared against what is already in the depth target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.depth_compare")]
pub enum DepthCompare {
    /// Passes when the fragment is strictly nearer (`<`).
    Less,
    /// Passes when the fragment is nearer or equal (`<=`).
    LessEqual,
    /// Passes only when the fragment matches the stored depth (`==`), as a shading pass after a depth pre-pass does.
    Equal,
    /// Passes regardless of stored depth.
    Always,
}

/// How a program tests and writes depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.depth")]
pub enum Depth {
    /// It neither tests nor writes it (`Always`, no write).
    Off,
    /// It draws only what is nearer than what is drawn, and writes nothing (`Less`, no write).
    Test,
    /// It draws only what is nearer, and writes its own depth (`Less`, write).
    TestWrite,
    /// It draws only what is nearer, writes its own depth, and applies hardware polygon depth bias.
    TestWriteBiased(DepthBias),
    /// Explicit depth comparison function and write toggle.
    Custom { compare: DepthCompare, write: bool },
}

impl Depth {
    /// Draws only fragments matching the pre-pass depth (`Equal`), writing nothing.
    pub const EQUAL: Self = Self::Custom { compare: DepthCompare::Equal, write: false };

    /// Draws fragments nearer or equal (`LessEqual`), writing nothing.
    pub const LESS_EQUAL: Self = Self::Custom { compare: DepthCompare::LessEqual, write: false };

    /// Draws fragments nearer or equal (`LessEqual`), writing depth.
    pub const LESS_EQUAL_WRITE: Self = Self::Custom { compare: DepthCompare::LessEqual, write: true };

    /// Draws all fragments (`Always`), writing depth.
    pub const ALWAYS_WRITE: Self = Self::Custom { compare: DepthCompare::Always, write: true };

    /// The depth comparison function for this state.
    #[must_use]
    pub const fn compare(self) -> DepthCompare {
        match self {
            Self::Off => DepthCompare::Always,
            Self::Test | Self::TestWrite | Self::TestWriteBiased(_) => DepthCompare::Less,
            Self::Custom { compare, .. } => compare,
        }
    }

    /// Whether this state writes depth values to the depth target.
    #[must_use]
    pub const fn writes(self) -> bool {
        match self {
            Self::Off | Self::Test => false,
            Self::TestWrite | Self::TestWriteBiased(_) => true,
            Self::Custom { write, .. } => write,
        }
    }

    /// The hardware polygon depth bias applied during rasterisation.
    #[must_use]
    pub const fn bias(self) -> DepthBias {
        match self {
            Self::TestWriteBiased(bias) => bias,
            Self::Off | Self::Test | Self::TestWrite | Self::Custom { .. } => DepthBias::NONE,
        }
    }

    /// Whether this state requires a depth target on its pass [`Shape`].
    #[must_use]
    pub const fn uses_depth(self) -> bool {
        !matches!(self, Self::Off)
    }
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
    /// The fragment stage outputs do not match the pass shape's colour targets: for a colour shape, `@location(0..N)`
    /// is missing a written target, writes past `N`, or writes an incompatible type (`vec4<f32>` for float/normalised
    /// targets, `u32` or vector of `u32` for whole-number targets); for a depth-only shape, it declares a
    /// `@location(...)` colour output.
    Output,
    /// It blends into a target of whole numbers (`R32Uint`) or a depth-only shape, which nothing blends.
    Blend,
    /// Its colour targets exceed the GPU's attachment count or bytes-per-sample limit, or an effect asks for more
    /// than one colour target.
    Targets,
    /// Its explicit per-target blend/write states do not match the number of colour targets in its [`Shape`].
    TargetStates,
    /// It tests or writes depth, or has a depth-only shape, and its shape holds no depth target.
    Depthless,
    /// It turns its alpha into coverage on a shape of one sample, a depth-only shape, or a whole-number primary target.
    Coverage,
    /// An effect's shape holds depth: an effect draws over a whole target, and tests none.
    EffectDepth,
    /// An effect, or a draw or compute program that reads targets, lists a binding in group 0, where what it reads is bound.
    Reserved { binding: u32 },
    /// The shader uses a binding `bindings` does not list.
    Unbound { group: u32, binding: u32 },
    /// The shader uses a binding as another kind than `bindings` lists, or reads more of a uniform block or a storage
    /// buffer than its bytes, or declares a storage buffer to be written that is listed to be read, or to be read that
    /// is listed to be written, or binds what a program cannot: a texture that is not two-dimensional floats.
    Mismatch { group: u32, binding: u32 },
    /// A draw program or an effect lists storage to write, which only a compute program writes (ADR-0026).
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

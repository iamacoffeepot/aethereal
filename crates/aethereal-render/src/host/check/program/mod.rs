//! Host-side WGSL shader validation and picking-group analysis (ADR-0021, ADR-0055).

#[cfg(test)]
mod tests;

use crate::effect::Read;
use crate::host::check::mesh;
use crate::host::check::shape::colour_attachment_bytes_per_sample;
use crate::host::picking;
use crate::mesh::{VertexFormat, VertexLayout};
use crate::program::{
    Access, Binding, BindingKind, Blend, ColourWriteMask, Coverage, CreateProgram, PerInstance, ProgramRefused, Stage,
    StorageTexture3dFormat, TargetState, TargetStates,
};
use crate::shape::{ColourFormat, DepthFormat, MAX_COLOUR_TARGETS, Samples, Shape};
use aethereal_data::Str;
use naga::front::wgsl;
use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};
use naga::{
    AddressSpace, Binding as Bound, ImageClass, ImageDimension, Module, ScalarKind, ShaderStage, StorageAccess,
    TypeInner,
};

/// The WGSL a request's blob holds, `bytes`, as text: refused when they are not UTF-8.
///
/// # Errors
///
/// [`ProgramRefused::Utf8`], with how many of the bytes are.
pub fn source(bytes: &[u8]) -> Result<&str, ProgramRefused> {
    str::from_utf8(bytes)
        .map_err(|error| ProgramRefused::Utf8 { valid: u64::try_from(error.valid_up_to()).unwrap_or(u64::MAX) })
}

/// Checks a program before it is made, with `wgsl` the WGSL its blob holds: that the WGSL is a valid module, whose
/// entry points are a vertex and (unless depth-only with an empty fragment name) a fragment stage, that read what its
/// layouts give, pass between them what each reads, write the colours drawn at `@location(0..N)` (or zero locations on
/// depth-only shapes), and bind only what `bindings` lists, storage only to read, and in its fragment stage the
/// targets `reads` names in group 0, within `limits` (less what the picking step binds on colour shapes): what WebGPU
/// would refuse as the pipeline is made. Answers the WGSL the pipeline is made from, with the picking step added on
/// colour shapes (ADR-0055).
///
/// # Errors
///
/// Why it would not be made as asked.
pub fn check(create: &CreateProgram, wgsl: &str, limits: &wgpu::Limits) -> Result<String, ProgramRefused> {
    mesh::check_layout(&create.layout, limits).map_err(|why| ProgramRefused::Layout { why })?;
    if let PerInstance::Records(instances) = &create.instances {
        mesh::check_layout(instances, limits).map_err(|why| ProgramRefused::InstanceLayout { why })?;
        let shared = instances.attributes.iter().find(|attribute| create.layout.reads(attribute.location));
        if let Some(attribute) = shared {
            return Err(ProgramRefused::Shared { location: attribute.location });
        }
    }
    let reads = !create.reads.is_empty();
    let reserved = create.bindings.iter().find(|listed| listed.group == 0).filter(|_| reads);
    if let Some(listed) = reserved {
        return Err(ProgramRefused::Reserved { binding: listed.binding });
    }
    // A program reads a handful of targets, far below what a `u32` counts.
    let textures = u32::try_from(create.reads.len()).unwrap_or(u32::MAX);
    let depth_only = create.shape.is_depth_only();
    let effective_limits = if depth_only {
        limits.clone()
    } else {
        picking::reserved(limits)
    };
    check_bindings(&create.bindings, textures, &effective_limits)?;
    check_reads_only(&create.bindings)?;
    check_targets(create.shape, limits)?;
    let states = check_fixed(create.state.targets, create.shape)?;
    let needs_depth = create.state.depth.uses_depth() || depth_only;
    let holds_depth = create.shape.depth != DepthFormat::None;
    if needs_depth && !holds_depth {
        return Err(ProgramRefused::Depthless);
    }
    let covers = create.state.coverage == Coverage::Alpha;
    let sampled = create.shape.samples != Samples::One;
    let whole_primary = create.shape.colour().is_some_and(ColourFormat::is_whole);
    if covers && (!sampled || depth_only || whole_primary) {
        return Err(ProgramRefused::Coverage);
    }

    let (module, info) = parsed(wgsl)?;
    let vertex = entry(&module, Stage::Vertex, &create.vertex)?;
    check_inputs(&module, vertex, &create.layout, &create.instances)?;
    // The targets it reads are loaded at the fragment's pixel, so only its fragment stage binds them.
    check_uses(&module, &info, vertex, |group, binding| listed(&create.bindings, group, binding))?;
    if depth_only && create.fragment.is_empty() {
        check_vertex_outputs(&module, vertex, limits)?;
        return Ok(wgsl.to_owned());
    }
    let fragment = entry(&module, Stage::Fragment, &create.fragment)?;
    check_stages((&module, vertex), (&module, fragment), limits)?;
    check_outputs(&module, fragment, create.shape, &states)?;
    check_uses(&module, &info, fragment, |group, binding| used(&create.bindings, &create.reads, group, binding))?;
    if depth_only {
        return Ok(wgsl.to_owned());
    }

    picking::picked(wgsl, (&create.vertex, &create.fragment), picking_group(create))
}

/// Checks that `shape`'s colour attachments fit within `limits.max_color_attachments` and
/// `limits.max_color_attachment_bytes_per_sample`.
pub fn check_targets(shape: Shape, limits: &wgpu::Limits) -> Result<(), ProgramRefused> {
    let colours = shape.colours();
    if colours.len() > limits.max_color_attachments as usize {
        return Err(ProgramRefused::Targets);
    }
    let bytes = colour_attachment_bytes_per_sample(colours);
    if bytes > limits.max_color_attachment_bytes_per_sample {
        return Err(ProgramRefused::Targets);
    }

    Ok(())
}

/// The group a program binds the picking step in: the one after its last, which is its targets' when it reads any and
/// lists nothing beyond them (ADR-0055).
pub fn picking_group(create: &CreateProgram) -> u32 {
    let listed = create.bindings.iter().map(|binding| binding.group + 1).max().unwrap_or(0);
    let reads = u32::from(!create.reads.is_empty());

    listed.max(reads)
}

/// What a program reading `reads` and listing `bindings` binds at `group`, `binding`: a target it reads in group 0, when
/// it reads any, and what it lists.
pub fn used(bindings: &[Binding], reads: &[Read], group: u32, binding: u32) -> Option<Used> {
    let read = group == 0 && !reads.is_empty();
    if read {
        return reads.get(binding as usize).map(|read| Used::Read(read.class()));
    }

    listed(bindings, group, binding).map(Used::Listed)
}

/// The module `wgsl` is, validated, with what its validation found: refused when it does not parse, is not valid, or
/// declares a constant a pipeline overrides.
pub fn parsed(wgsl: &str) -> Result<(Module, ModuleInfo), ProgramRefused> {
    let module = wgsl::parse_str(wgsl)
        .map_err(|error| ProgramRefused::Parse { message: Str::from_owned(error.emit_to_string(wgsl)) })?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|error| ProgramRefused::Invalid { message: Str::from_owned(error.emit_to_string(wgsl)) })?;
    if !module.overrides.is_empty() {
        return Err(ProgramRefused::Overrides);
    }

    Ok((module, info))
}

/// Checks that `targets` matches `shape`'s colour target count and that no target blends into whole numbers (`R32Uint`)
/// or a depth-only shape.
pub fn check_fixed(targets: TargetStates, shape: Shape) -> Result<Vec<TargetState>, ProgramRefused> {
    if shape.is_depth_only() {
        match targets {
            TargetStates::Uniform(state) if state.blend == Blend::Opaque => return Ok(Vec::new()),
            TargetStates::Uniform(_) => return Err(ProgramRefused::Blend),
            TargetStates::Two(_) | TargetStates::Three(_) | TargetStates::Four(_) => {
                return Err(ProgramRefused::TargetStates);
            }
        }
    }
    let colours = shape.colours();
    let Some(states) = targets.resolve(colours.len()) else {
        return Err(ProgramRefused::TargetStates);
    };
    for (state, format) in states.iter().zip(colours) {
        let blends = state.blend != Blend::Opaque;
        if blends && format.is_whole() {
            return Err(ProgramRefused::Blend);
        }
    }

    Ok(states)
}

/// The kind `bindings` lists at `group`, `binding`: none when it lists nothing there.
pub fn listed(bindings: &[Binding], group: u32, binding: u32) -> Option<BindingKind> {
    bindings.iter().find(|listed| listed.group == group && listed.binding == binding).map(|listed| listed.kind)
}

/// Checks that each binding is at a place of its own, in a group the GPU has, a uniform block or a storage buffer of a
/// size it binds, and that there are no more of each kind than a stage binds, `textures` more besides counted with
/// the textures.
pub fn check_bindings(bindings: &[Binding], textures: u32, limits: &wgpu::Limits) -> Result<(), ProgramRefused> {
    for (at, listed) in bindings.iter().enumerate() {
        let (group, binding) = (listed.group, listed.binding);
        if group >= limits.max_bind_groups {
            return Err(ProgramRefused::Group { group });
        }
        let repeated = bindings[..at].iter().any(|before| before.group == group && before.binding == binding);
        if repeated {
            return Err(ProgramRefused::Repeated { group, binding });
        }
        let sized = match listed.kind {
            BindingKind::Uniform { bytes } => Some((bytes, limits.max_uniform_buffer_binding_size)),
            BindingKind::Storage { bytes, .. } => Some((bytes, limits.max_storage_buffer_binding_size)),
            BindingKind::Texture
            | BindingKind::DepthTexture
            | BindingKind::Texture3d
            | BindingKind::StorageTexture3d { .. }
            | BindingKind::Sampler
            | BindingKind::ComparisonSampler => None,
        };
        if let Some((bytes, most)) = sized {
            let bound = bytes > 0 && u64::from(bytes) <= most;
            if !bound {
                return Err(ProgramRefused::Size { group, binding });
            }
        }
    }
    let most = [
        (BindingKind::Uniform { bytes: 0 }, limits.max_uniform_buffers_per_shader_stage),
        (BindingKind::Storage { bytes: 0, access: Access::Read }, limits.max_storage_buffers_per_shader_stage),
        (BindingKind::Texture, limits.max_sampled_textures_per_shader_stage),
        (
            BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba8 },
            limits.max_storage_textures_per_shader_stage,
        ),
        (BindingKind::Sampler, limits.max_samplers_per_shader_stage),
    ];
    for (kind, most) in most {
        let besides = if kind == BindingKind::Texture {
            textures as usize
        } else {
            0
        };
        let count = bindings.iter().filter(|listed| same_kind(listed.kind, kind)).count() + besides;
        if count > most as usize {
            return Err(ProgramRefused::Many { kind });
        }
    }

    Ok(())
}

/// Checks that `bindings` lists no writable storage buffer or writable storage texture: what a draw program or an
/// effect binds, which only reads.
pub fn check_reads_only(bindings: &[Binding]) -> Result<(), ProgramRefused> {
    let writes = bindings.iter().find(|listed| {
        matches!(listed.kind, BindingKind::Storage { access: Access::Write, .. } | BindingKind::StorageTexture3d { .. })
    });
    if let Some(listed) = writes {
        return Err(ProgramRefused::Writes { group: listed.group, binding: listed.binding });
    }

    Ok(())
}

/// Whether two kinds of binding are the same kind, whatever their sizes and access.
const fn same_kind(one: BindingKind, other: BindingKind) -> bool {
    matches!(
        (one, other),
        (BindingKind::Uniform { .. }, BindingKind::Uniform { .. })
            | (BindingKind::Storage { .. }, BindingKind::Storage { .. })
            | (
                BindingKind::Texture | BindingKind::DepthTexture | BindingKind::Texture3d,
                BindingKind::Texture | BindingKind::DepthTexture | BindingKind::Texture3d
            )
            | (BindingKind::StorageTexture3d { .. }, BindingKind::StorageTexture3d { .. })
            | (
                BindingKind::Sampler | BindingKind::ComparisonSampler,
                BindingKind::Sampler | BindingKind::ComparisonSampler
            )
    )
}

/// The index of the entry point `name` of `stage`.
pub fn entry(module: &Module, stage: Stage, name: &str) -> Result<usize, ProgramRefused> {
    let shader = match stage {
        Stage::Vertex => ShaderStage::Vertex,
        Stage::Fragment => ShaderStage::Fragment,
        Stage::Compute => ShaderStage::Compute,
    };
    let found = module.entry_points.iter().position(|entry| entry.stage == shader && entry.name == name);

    found.ok_or_else(|| ProgramRefused::Entry { stage, name: Str::copy_str(name) })
}

/// One value passed into or out of a stage at a location: its location, its type, and how it is interpolated.
#[derive(Debug, PartialEq)]
struct Passed<'m> {
    location: u32,
    ty: &'m TypeInner,
    binding: &'m Bound,
}

/// What is passed at locations through `ty`, bound as `binding`: itself, or each member of a struct.
fn passed<'m>(module: &'m Module, ty: naga::Handle<naga::Type>, binding: Option<&'m Bound>) -> Vec<Passed<'m>> {
    let inner = &module.types[ty].inner;
    match (binding, inner) {
        (Some(binding @ Bound::Location { location, .. }), _) => {
            vec![Passed { location: *location, ty: inner, binding }]
        }
        (None, TypeInner::Struct { members, .. }) => {
            members.iter().flat_map(|member| passed(module, member.ty, member.binding.as_ref())).collect()
        }
        _ => Vec::new(),
    }
}

/// What the entry point `at` reads at locations.
fn inputs(module: &Module, at: usize) -> Vec<Passed<'_>> {
    let function = &module.entry_points[at].function;

    function.arguments.iter().flat_map(|argument| passed(module, argument.ty, argument.binding.as_ref())).collect()
}

/// What the entry point `at` writes at locations.
fn outputs(module: &Module, at: usize) -> Vec<Passed<'_>> {
    let function = &module.entry_points[at].function;

    function.result.iter().flat_map(|result| passed(module, result.ty, result.binding.as_ref())).collect()
}

/// The kind of number a value of `ty` holds, a scalar or each of a vector's.
const fn scalar(ty: &TypeInner) -> Option<naga::Scalar> {
    match ty {
        TypeInner::Scalar(scalar) | TypeInner::Vector { scalar, .. } => Some(*scalar),
        _ => None,
    }
}

/// Checks that the vertex stage reads each of its locations from an attribute of either layout, as the kind of number
/// the attribute's format is: of however many of them, as WebGPU fills what a format lacks.
fn check_inputs(
    module: &Module,
    vertex: usize,
    layout: &VertexLayout,
    instances: &PerInstance,
) -> Result<(), ProgramRefused> {
    let records = match instances {
        PerInstance::None => [].as_slice(),
        PerInstance::Records(records) => records.attributes.as_slice(),
    };
    for input in inputs(module, vertex) {
        let location = input.location;
        let given = layout.attributes.iter().chain(records).find(|attribute| attribute.location == location);
        let Some(attribute) = given else {
            return Err(ProgramRefused::Input { location });
        };
        let read = match attribute.format {
            VertexFormat::Uint32 => naga::Scalar::U32,
            VertexFormat::Float32
            | VertexFormat::Float32x2
            | VertexFormat::Float32x3
            | VertexFormat::Float32x4
            | VertexFormat::Unorm8x4
            | VertexFormat::Snorm8x4
            | VertexFormat::Unorm16x2
            | VertexFormat::Snorm16x2
            | VertexFormat::Float16x2
            | VertexFormat::Float16x4 => naga::Scalar::F32,
        };
        let as_format = scalar(input.ty) == Some(read);
        if !as_format {
            return Err(ProgramRefused::InputFormat { location });
        }
    }

    Ok(())
}

/// Checks that every inter-stage location stays within `limits.max_inter_stage_shader_variables`, and that the
/// fragment stage reads each of its locations as the vertex stage writes it: the same type, and the same
/// interpolation. Each stage is an entry point of a module, which may be another's.
pub fn check_stages(
    (vertex_module, vertex): (&Module, usize),
    (fragment_module, fragment): (&Module, usize),
    limits: &wgpu::Limits,
) -> Result<(), ProgramRefused> {
    let written = outputs(vertex_module, vertex);
    for output in &written {
        if output.location >= limits.max_inter_stage_shader_variables {
            return Err(ProgramRefused::Stages { location: output.location });
        }
    }
    for read in inputs(fragment_module, fragment) {
        let within = read.location < limits.max_inter_stage_shader_variables;
        let matched = within && written.contains(&read);
        if !matched {
            return Err(ProgramRefused::Stages { location: read.location });
        }
    }

    Ok(())
}

/// Checks that every vertex output location stays within `limits.max_inter_stage_shader_variables` for a vertex-only
/// depth pass.
fn check_vertex_outputs(module: &Module, vertex: usize, limits: &wgpu::Limits) -> Result<(), ProgramRefused> {
    for output in outputs(module, vertex) {
        if output.location >= limits.max_inter_stage_shader_variables {
            return Err(ProgramRefused::Stages { location: output.location });
        }
    }

    Ok(())
}

/// Checks that the fragment stage's `@location(0..N)` outputs match `shape`'s colour targets and per-target `states`:
/// on a depth-only shape (`N == 0`), refuses any `@location(...)` output; on a colour shape, refuses outputs past `N`,
/// requires each written output's type to match its target format (`vec4<f32>` for float/normalised targets, `u32` or a
/// vector of `u32` for whole-number targets), and requires every target with [`ColourWriteMask::All`] to be written.
pub fn check_outputs(
    module: &Module,
    fragment: usize,
    shape: Shape,
    states: &[TargetState],
) -> Result<(), ProgramRefused> {
    let colours = shape.colours();
    let colour = TypeInner::Vector { size: naga::VectorSize::Quad, scalar: naga::Scalar::F32 };
    let written = outputs(module, fragment);
    let mut covered = [false; MAX_COLOUR_TARGETS];
    for output in &written {
        let Some(&format) = colours.get(output.location as usize) else {
            return Err(ProgramRefused::Output);
        };
        let fits = if format.is_whole() {
            scalar(output.ty) == Some(naga::Scalar::U32)
        } else {
            *output.ty == colour
        };
        if !fits {
            return Err(ProgramRefused::Output);
        }
        covered[output.location as usize] = true;
    }
    for (at, state) in states.iter().enumerate() {
        let required = state.write_mask == ColourWriteMask::All;
        if required && !covered[at] {
            return Err(ProgramRefused::Output);
        }
    }

    Ok(())
}

/// What a binding is used as, as a program lists it, or as an effect reads a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used {
    /// As a program lists it.
    Listed(BindingKind),
    /// A target an effect reads, of floats, whole numbers, or depth.
    Read(ImageClass),
}

/// Checks that each binding the entry point `at` uses is one `lists` answers for its group and binding, as the kind it
/// is used as, a storage buffer with the access its shader declares. What is read of a block counts an array whose
/// length is its buffer's as one element, as WebGPU's least binding size does.
pub fn check_uses<U: Into<Used>>(
    module: &Module,
    info: &ModuleInfo,
    at: usize,
    lists: impl Fn(u32, u32) -> Option<U>,
) -> Result<(), ProgramRefused> {
    let uses = info.get_entry_point(at);
    for (handle, global) in module.global_variables.iter() {
        let (Some(place), false) = (&global.binding, uses[handle].is_empty()) else {
            continue;
        };
        let (group, binding) = (place.group, place.binding);
        let Some(listed) = lists(group, binding) else {
            return Err(ProgramRefused::Unbound { group, binding });
        };
        let inner = &module.types[global.ty].inner;
        let float_texture = ImageClass::Sampled { kind: ScalarKind::Float, multi: false };
        let fits = match (global.space, inner, listed.into()) {
            (AddressSpace::Uniform, _, Used::Listed(BindingKind::Uniform { bytes })) => {
                inner.size(module.to_ctx()) <= bytes
            }
            (AddressSpace::Storage { access: declared }, _, Used::Listed(BindingKind::Storage { bytes, access })) => {
                let declared = if declared.contains(StorageAccess::STORE) {
                    Access::Write
                } else {
                    Access::Read
                };
                declared == access && inner.size(module.to_ctx()) <= bytes
            }
            (AddressSpace::Handle, TypeInner::Image { dim, arrayed, class }, Used::Listed(BindingKind::Texture)) => {
                *dim == ImageDimension::D2 && !*arrayed && *class == float_texture
            }
            (
                AddressSpace::Handle,
                TypeInner::Image { dim, arrayed, class },
                Used::Listed(BindingKind::DepthTexture),
            ) => *dim == ImageDimension::D2 && !*arrayed && *class == ImageClass::Depth { multi: false },
            (AddressSpace::Handle, TypeInner::Image { dim, arrayed, class }, Used::Listed(BindingKind::Texture3d)) => {
                *dim == ImageDimension::D3 && !*arrayed && *class == float_texture
            }
            (
                AddressSpace::Handle,
                TypeInner::Image { dim, arrayed, class },
                Used::Listed(BindingKind::StorageTexture3d { format }),
            ) => {
                let expected = ImageClass::Storage { format: format.naga(), access: StorageAccess::STORE };
                *dim == ImageDimension::D3 && !*arrayed && *class == expected
            }
            (AddressSpace::Handle, TypeInner::Image { dim, arrayed, class }, Used::Read(read)) => {
                *dim == ImageDimension::D2 && !*arrayed && *class == read
            }
            (AddressSpace::Handle, TypeInner::Sampler { comparison }, Used::Listed(BindingKind::Sampler)) => {
                !*comparison
            }
            (AddressSpace::Handle, TypeInner::Sampler { comparison }, Used::Listed(BindingKind::ComparisonSampler)) => {
                *comparison
            }
            _ => false,
        };
        if !fits {
            return Err(ProgramRefused::Mismatch { group, binding });
        }
    }

    Ok(())
}

impl From<BindingKind> for Used {
    fn from(kind: BindingKind) -> Self {
        Self::Listed(kind)
    }
}

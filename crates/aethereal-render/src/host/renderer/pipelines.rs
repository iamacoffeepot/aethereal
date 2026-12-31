//! GPU pipeline, bind-group layout, buffer upload, and validation helpers.

use super::resources::{Compute, PickingGroup, Program, Stages};
use crate::Gpu;
use crate::compute::CreateCompute;
use crate::host::check::compute;

use crate::effect::{CreateEffect, Read};
use crate::host::check::effect::{COVER, COVER_ENTRY};
use crate::host::check::program;
use crate::mesh::VertexLayout;
use crate::program::{
    Access, Binding, BindingKind, Blend, ColourWriteMask, Coverage, CreateProgram, Cull, Depth, DepthCompare,
    PerInstance, TargetState, TargetStates,
};
use crate::shape::{ColourFormat, DepthFormat, Shape};
#[cfg(not(target_arch = "wasm32"))]
use core::future::Future;
#[cfg(not(target_arch = "wasm32"))]
use core::pin::pin;
#[cfg(not(target_arch = "wasm32"))]
use core::task::{Context, Poll, Waker};

/// What storage is used for besides being bound: copied from as it is read back, and read as a draw's or a dispatch's
/// arguments by any that asks to.
pub(super) const STORAGE_USAGE: wgpu::BufferUsages =
    wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::INDIRECT).union(wgpu::BufferUsages::COPY_SRC);

/// A buffer of `usage` on the GPU, holding `bytes`.
pub(super) fn upload(gpu: &Gpu, bytes: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes.len() as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    gpu.queue().write_buffer(&buffer, 0, bytes);

    buffer
}

/// Runs `make` inside a wgpu validation error scope when the backend pops scopes synchronously (native `wgpu-core`),
/// turning any missed validation error into `Err(message)` instead of triggering the uncaptured error handler.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn validated<T>(device: &wgpu::Device, make: impl FnOnce() -> T) -> Result<T, String> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = make();
    immediate(scope.pop()).flatten().map_or_else(|| Ok(value), |error| Err(error.to_string()))
}

/// On browser WebGPU, `ErrorScopeGuard::pop` resolves asynchronously on the page's event loop, so uncaptured errors
/// are handled by the device's `on_uncaptured_error` sink installed in [`Gpu::new`].
#[cfg(target_arch = "wasm32")]
#[allow(clippy::unnecessary_wraps)] // Matches the native signature where validation scopes return errors.
pub(super) fn validated<T>(_device: &wgpu::Device, make: impl FnOnce() -> T) -> Result<T, String> {
    Ok(make())
}

/// Polls `future` once with a no-op waker, returning its output when immediately ready.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn immediate<T>(future: impl Future<Output = T>) -> Option<T> {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    }
}

/// The pipeline `create` asks for, of `wgsl`, the WGSL its blob holds with the picking step added, drawing into passes
/// of its shape, binding the step's group through `picking` after its own, made from what its check let through.
#[cfg(test)]
pub(super) fn pipeline(gpu: &Gpu, create: &CreateProgram, wgsl: &str, picking: &wgpu::BindGroupLayout) -> Program {
    pipeline_with_module(gpu, create, wgsl, None, picking).0
}

/// Builds a draw [`Program`] reusing `cached_module` when provided, returning any newly compiled [`wgpu::ShaderModule`]
/// so the caller can cache it only after GPU validation succeeds.
pub(super) fn pipeline_with_module(
    gpu: &Gpu,
    create: &CreateProgram,
    wgsl: &str,
    cached_module: Option<wgpu::ShaderModule>,
    picking: &wgpu::BindGroupLayout,
) -> (Program, Option<wgpu::ShaderModule>) {
    let device = gpu.device();
    let (module, compiled_module) = match cached_module {
        Some(module) => (module, None),
        None => {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(wgsl.into()),
            });
            (module.clone(), Some(module))
        }
    };
    let mut groups = groups(device, &create.bindings, wgpu::ShaderStages::VERTEX_FRAGMENT);
    // One that reads targets binds them in its first group, where it lists nothing; one that reads none keeps it.
    if !create.reads.is_empty() {
        first_reads(&mut groups, read_layout(device, &create.reads, wgpu::ShaderStages::FRAGMENT));
    }
    let depth_only = create.shape.is_depth_only();
    let mut bound: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(Some).collect();
    if !depth_only {
        bound.push(Some(picking));
    }
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &bound,
        immediate_size: 0,
    });
    let attributes = attributes_of(&create.layout);
    let vertices = wgpu::VertexBufferLayout {
        array_stride: u64::from(create.layout.stride),
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &attributes,
    };
    let per_instance = match &create.instances {
        PerInstance::None => Vec::new(),
        PerInstance::Records(records) => attributes_of(records),
    };
    // A second buffer only for a program that reads one: wgpu takes the buffers a pipeline reads as a list.
    let instances = match &create.instances {
        PerInstance::None => None,
        PerInstance::Records(records) => Some(wgpu::VertexBufferLayout {
            array_stride: u64::from(records.stride),
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &per_instance,
        }),
    };
    let targets = colour_targets(create.shape, create.state.targets);
    let depth_stencil = depth_stencil_state(create.shape.depth, create.state.depth);
    let cull = cull_mode(create.state.cull);
    let fragment = fragment_state(&module, create, &targets);
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(&create.vertex),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(vertices), instances],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: cull,
            ..Default::default()
        },
        depth_stencil,
        multisample: wgpu::MultisampleState {
            count: create.shape.samples.count(),
            alpha_to_coverage_enabled: create.state.coverage == Coverage::Alpha,
            ..Default::default()
        },
        fragment,
        multiview_mask: None,
        cache: None,
    });
    let picking_group = if depth_only {
        PickingGroup::None
    } else {
        PickingGroup::Bound(program::picking_group(create))
    };

    let made = Program {
        pipeline,
        stages: Stages::Draws {
            layout: create.layout.clone(),
            instances: create.instances.clone(),
            reads: create.reads.clone(),
            picking: picking_group,
        },
        bindings: create.bindings.clone(),
        groups,
        shape: create.shape,
    };

    (made, compiled_module)
}

/// The fragment stage for `create`, writing `targets`: none for a vertex-only depth pass whose fragment entry is empty.
fn fragment_state<'a>(
    module: &'a wgpu::ShaderModule,
    create: &'a CreateProgram,
    targets: &'a [Option<wgpu::ColorTargetState>],
) -> Option<wgpu::FragmentState<'a>> {
    let omit = create.shape.is_depth_only() && create.fragment.is_empty();
    if omit {
        return None;
    }

    Some(wgpu::FragmentState {
        module,
        entry_point: Some(&create.fragment),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        targets,
    })
}

/// The depth-stencil state for a pass of `format` with fixed depth behaviour `depth`.
fn depth_stencil_state(format: DepthFormat, depth: Depth) -> Option<wgpu::DepthStencilState> {
    let format = format.wgpu()?;
    let compare = depth_compare(depth.compare());
    let writes = depth.writes();
    let offset = depth.bias();
    let bias = wgpu::DepthBiasState { constant: offset.constant, slope_scale: offset.slope_scale(), clamp: 0.0 };

    Some(wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(writes),
        depth_compare: Some(compare),
        stencil: wgpu::StencilState::default(),
        bias,
    })
}

/// Which triangle faces `cull` discards, as wgpu names it.
const fn cull_mode(cull: Cull) -> Option<wgpu::Face> {
    match cull {
        Cull::None => None,
        Cull::Back => Some(wgpu::Face::Back),
        Cull::Front => Some(wgpu::Face::Front),
    }
}

/// The pipeline of the effect `create` asks for: the renderer's vertex stage, one triangle over the whole target, and
/// its fragment stage, drawing into targets of its shape, reading its targets in its first group, empty when it reads
/// none, and binding what it lists in the groups after, of the WGSL `wgsl` its blob holds; made from what its check
/// let through.
#[cfg(test)]
pub(super) fn effect_pipeline(device: &wgpu::Device, create: &CreateEffect, wgsl: &str) -> Program {
    effect_pipeline_with_modules(device, create, wgsl, None, None).0
}

/// Builds a full-screen effect [`Program`] reusing `cached_cover` and `cached_module` when provided, returning any
/// newly compiled cover or fragment [`wgpu::ShaderModule`] so the caller caches them only after validation succeeds.
pub(super) fn effect_pipeline_with_modules(
    device: &wgpu::Device,
    create: &CreateEffect,
    wgsl: &str,
    cached_cover: Option<wgpu::ShaderModule>,
    cached_module: Option<wgpu::ShaderModule>,
) -> (Program, Option<wgpu::ShaderModule>, Option<wgpu::ShaderModule>) {
    let (cover, compiled_cover) = match cached_cover {
        Some(module) => (module, None),
        None => {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(COVER.into()),
            });
            (module.clone(), Some(module))
        }
    };
    let (module, compiled_module) = match cached_module {
        Some(module) => (module, None),
        None => {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(wgsl.into()),
            });
            (module.clone(), Some(module))
        }
    };
    let mut groups = groups(device, &create.bindings, wgpu::ShaderStages::VERTEX_FRAGMENT);
    first_reads(&mut groups, read_layout(device, &create.reads, wgpu::ShaderStages::FRAGMENT));
    let bound: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(Some).collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &bound,
        immediate_size: 0,
    });
    let colour_format = create.shape.colour().unwrap_or(ColourFormat::Rgba8);
    let target = wgpu::ColorTargetState {
        format: colour_format.wgpu(),
        blend: blending(create.blend),
        write_mask: wgpu::ColorWrites::ALL,
    };
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &cover,
            entry_point: Some(COVER_ENTRY),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState { count: create.shape.samples.count(), ..Default::default() },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(&create.fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(target)],
        }),
        multiview_mask: None,
        cache: None,
    });

    let made = Program {
        pipeline,
        stages: Stages::Effect { reads: create.reads.clone() },
        bindings: create.bindings.clone(),
        groups,
        shape: create.shape,
    };

    (made, compiled_cover, compiled_module)
}

/// The pipeline of the compute program `create` asks for, of the WGSL `wgsl` its blob holds, with what its check read
/// of its shader, made from what its check let through.
#[cfg(test)]
pub(super) fn compute_pipeline(
    device: &wgpu::Device,
    create: &CreateCompute,
    wgsl: &str,
    checked: compute::Checked,
) -> Compute {
    compute_pipeline_with_module(device, create, wgsl, checked, None).0
}

/// Builds a [`Compute`] pipeline reusing `cached_module` when provided, returning any newly compiled
/// [`wgpu::ShaderModule`] so the caller caches it only after validation succeeds.
pub(super) fn compute_pipeline_with_module(
    device: &wgpu::Device,
    create: &CreateCompute,
    wgsl: &str,
    checked: compute::Checked,
    cached_module: Option<wgpu::ShaderModule>,
) -> (Compute, Option<wgpu::ShaderModule>) {
    let (module, compiled_module) = match cached_module {
        Some(module) => (module, None),
        None => {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(wgsl.into()),
            });
            (module.clone(), Some(module))
        }
    };
    let mut groups = groups(device, &create.bindings, wgpu::ShaderStages::COMPUTE);
    // One that reads targets binds them in its first group, as a draw program does.
    if !create.reads.is_empty() {
        first_reads(&mut groups, read_layout(device, &create.reads, wgpu::ShaderStages::COMPUTE));
    }
    let bound: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(Some).collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &bound,
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: Some(&layout),
        module: &module,
        entry_point: Some(&create.entry),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });

    let made = Compute {
        pipeline,
        bindings: create.bindings.clone(),
        reads: create.reads.clone(),
        groups,
        workgroup: checked.workgroup,
        arrays: checked.arrays,
    };

    (made, compiled_module)
}

/// The layout of the group a pass's targets are read in, as `reads` says, the first at binding 0, by the stage
/// `visibility` names, the fragment stage of an effect or a draw program or the compute stage of a compute program: one
/// layout for what a program reads and for the group the pass binds it in, so each is bound through another made alike
/// (ADR-0025, ADR-0026).
pub(super) fn read_layout(
    device: &wgpu::Device,
    reads: &[Read],
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayout {
    let entries: Vec<wgpu::BindGroupLayoutEntry> = (0..)
        .zip(reads)
        .map(|(binding, read)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type: sample_type(*read),
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        })
        .collect();

    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries })
}

/// Puts `reads`, the layout of what a program reads, as the first of `groups`, the layouts of what it lists from group
/// 1, whose first is empty as it lists nothing there, or the only one when it lists nothing.
pub(super) fn first_reads(groups: &mut Vec<wgpu::BindGroupLayout>, reads: wgpu::BindGroupLayout) {
    match groups.first_mut() {
        Some(first) => *first = reads,
        None => groups.push(reads),
    }
}

/// How a target read so is sampled, as wgpu names it.
pub(super) const fn sample_type(read: Read) -> wgpu::TextureSampleType {
    match read {
        Read::Float => wgpu::TextureSampleType::Float { filterable: true },
        Read::Uint => wgpu::TextureSampleType::Uint,
        Read::Depth => wgpu::TextureSampleType::Depth,
    }
}

/// How a program of `blend` lays its colour over what is drawn, as wgpu names it: no blending for one that replaces it.
pub(super) fn blending(blend: Blend) -> Option<wgpu::BlendState> {
    match blend {
        Blend::Opaque => None,
        Blend::Alpha => Some(wgpu::BlendState::ALPHA_BLENDING),
        Blend::Additive => {
            let add = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            Some(wgpu::BlendState { color: add, alpha: add })
        }
        Blend::Multiply => {
            let multiply = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            };
            let kept = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            Some(wgpu::BlendState { color: multiply, alpha: kept })
        }
        Blend::Reveal => {
            let add = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            let reveal = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            };
            Some(wgpu::BlendState { color: add, alpha: reveal })
        }
    }
}

/// Per-target `wgpu::ColorTargetState` entries for `shape` and `target_states`.
fn colour_targets(shape: Shape, target_states: TargetStates) -> Vec<Option<wgpu::ColorTargetState>> {
    let colours = shape.colours();
    let states = target_states.resolve(colours.len()).unwrap_or_else(|| vec![TargetState::OPAQUE; colours.len()]);

    colours
        .iter()
        .zip(&states)
        .map(|(format, state)| {
            Some(wgpu::ColorTargetState {
                format: format.wgpu(),
                blend: blending(state.blend),
                write_mask: colour_writes(state.write_mask),
            })
        })
        .collect()
}

/// Colour channels written for `mask`, as wgpu names them.
const fn colour_writes(mask: ColourWriteMask) -> wgpu::ColorWrites {
    match mask {
        ColourWriteMask::All => wgpu::ColorWrites::ALL,
        ColourWriteMask::None => wgpu::ColorWrites::empty(),
    }
}

/// Depth comparison function for `compare`, as wgpu names it.
const fn depth_compare(compare: DepthCompare) -> wgpu::CompareFunction {
    match compare {
        DepthCompare::Less => wgpu::CompareFunction::Less,
        DepthCompare::LessEqual => wgpu::CompareFunction::LessEqual,
        DepthCompare::Equal => wgpu::CompareFunction::Equal,
        DepthCompare::Always => wgpu::CompareFunction::Always,
    }
}

/// The attributes of `layout`, as wgpu names them.
pub(super) fn attributes_of(layout: &VertexLayout) -> Vec<wgpu::VertexAttribute> {
    layout
        .attributes
        .iter()
        .map(|attribute| wgpu::VertexAttribute {
            format: attribute.format.wgpu(),
            offset: u64::from(attribute.offset),
            shader_location: attribute.location,
        })
        .collect()
}

/// The layout of each group `bindings` binds in, from the first to the last of them, an empty one for a group they
/// skip; each binding is seen by the stages `visibility` names.
pub(super) fn groups(
    device: &wgpu::Device,
    bindings: &[Binding],
    visibility: wgpu::ShaderStages,
) -> Vec<wgpu::BindGroupLayout> {
    let count = bindings.iter().map(|binding| binding.group + 1).max().unwrap_or(0);

    (0..count)
        .map(|group| {
            let entries: Vec<wgpu::BindGroupLayoutEntry> = bindings
                .iter()
                .filter(|binding| binding.group == group)
                .map(|binding| wgpu::BindGroupLayoutEntry {
                    binding: binding.binding,
                    visibility,
                    ty: binding_type(binding.kind),
                    count: None,
                })
                .collect();
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries })
        })
        .collect()
}

/// What a binding of `kind` is, as wgpu names it.
pub(super) fn binding_type(kind: BindingKind) -> wgpu::BindingType {
    match kind {
        BindingKind::Uniform { bytes } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(u64::from(bytes)),
        },
        BindingKind::Storage { bytes, access } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: access == Access::Read },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(u64::from(bytes)),
        },
        BindingKind::Texture => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        BindingKind::DepthTexture => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        BindingKind::Texture3d => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        },
        BindingKind::StorageTexture3d { format } => wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: format.wgpu(),
            view_dimension: wgpu::TextureViewDimension::D3,
        },
        BindingKind::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        BindingKind::ComparisonSampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
    }
}

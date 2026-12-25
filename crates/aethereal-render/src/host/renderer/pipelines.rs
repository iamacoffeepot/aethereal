//! GPU pipeline, bind-group layout, buffer upload, and validation helpers.

use super::resources::{Compute, Program, Stages};
use crate::Gpu;
use crate::compute::CreateCompute;
use crate::host::check::compute;

use crate::effect::{CreateEffect, Read};
use crate::host::check::effect::{COVER, COVER_ENTRY};
use crate::host::check::program;
use crate::mesh::VertexLayout;
use crate::program::{Access, Binding, BindingKind, Blend, Coverage, CreateProgram, Cull, Depth, PerInstance};
use crate::shape::DepthFormat;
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
pub(super) fn pipeline(gpu: &Gpu, create: &CreateProgram, wgsl: &str, picking: &wgpu::BindGroupLayout) -> Program {
    let device = gpu.device();
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let mut groups = groups(device, &create.bindings, wgpu::ShaderStages::VERTEX_FRAGMENT);
    // One that reads targets binds them in its first group, where it lists nothing; one that reads none keeps it.
    if !create.reads.is_empty() {
        first_reads(&mut groups, read_layout(device, &create.reads, wgpu::ShaderStages::FRAGMENT));
    }
    let bound: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().chain([picking]).map(Some).collect();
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
    let blend = blending(create.state.blend);
    let (compare, writes) = match create.state.depth {
        Depth::Off => (wgpu::CompareFunction::Always, false),
        Depth::Test => (wgpu::CompareFunction::Less, false),
        Depth::TestWrite => (wgpu::CompareFunction::Less, true),
    };
    let cull = match create.state.cull {
        Cull::None => None,
        Cull::Back => Some(wgpu::Face::Back),
        Cull::Front => Some(wgpu::Face::Front),
    };
    let target =
        wgpu::ColorTargetState { format: create.shape.colour.wgpu(), blend, write_mask: wgpu::ColorWrites::ALL };
    let depth_stencil = match create.shape.depth {
        DepthFormat::None => None,
        DepthFormat::Depth32Float => Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(writes),
            depth_compare: Some(compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
    };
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
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(&create.fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(target)],
        }),
        multiview_mask: None,
        cache: None,
    });

    Program {
        pipeline,
        stages: Stages::Draws {
            layout: create.layout.clone(),
            instances: create.instances.clone(),
            reads: create.reads.clone(),
            picking: program::picking_group(create),
        },
        bindings: create.bindings.clone(),
        groups,
        shape: create.shape,
    }
}

/// The depth a pass holds beside its colour, when its shape holds any.
pub(super) const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The pipeline of the effect `create` asks for: the renderer's vertex stage, one triangle over the whole target, and
/// its fragment stage, drawing into targets of its shape, reading its targets in its first group, empty when it reads
/// none, and binding what it lists in the groups after, of the WGSL `wgsl` its blob holds; made from what its check
/// let through.
pub(super) fn effect_pipeline(device: &wgpu::Device, create: &CreateEffect, wgsl: &str) -> Program {
    let cover = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(COVER.into()),
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let mut groups = groups(device, &create.bindings, wgpu::ShaderStages::VERTEX_FRAGMENT);
    first_reads(&mut groups, read_layout(device, &create.reads, wgpu::ShaderStages::FRAGMENT));
    let bound: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(Some).collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &bound,
        immediate_size: 0,
    });
    let target = wgpu::ColorTargetState {
        format: create.shape.colour.wgpu(),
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

    Program {
        pipeline,
        stages: Stages::Effect { reads: create.reads.clone() },
        bindings: create.bindings.clone(),
        groups,
        shape: create.shape,
    }
}

/// The pipeline of the compute program `create` asks for, of the WGSL `wgsl` its blob holds, with what its check read
/// of its shader, made from what its check let through.
pub(super) fn compute_pipeline(
    device: &wgpu::Device,
    create: &CreateCompute,
    wgsl: &str,
    checked: compute::Checked,
) -> Compute {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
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

    Compute {
        pipeline,
        bindings: create.bindings.clone(),
        reads: create.reads.clone(),
        groups,
        workgroup: checked.workgroup,
        arrays: checked.arrays,
    }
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
    }
}

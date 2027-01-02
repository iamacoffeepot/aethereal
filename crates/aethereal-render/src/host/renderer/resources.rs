//! Creating, updating, and releasing GPU resources (meshes, textures, programs, buffers).

use super::cache::{ComputePipelineKey, DrawPipelineKey, EffectPipelineKey};
use super::pipelines::{
    STORAGE_USAGE, compute_pipeline_with_module, effect_pipeline_with_modules, pipeline_with_module, upload, validated,
};
use super::placing::{Drawing, Length};
use super::render::log_held;
use super::text::Opened;
use super::{Kept, Release, Renderer};
use crate::compute::{ComputeId, Computed, CreateCompute};
use crate::effect::{CreateEffect, Effected, MadeEffect, Read};
use crate::host::check::compute::{self, Array};
use crate::host::check::effect::{self, COVER};
use crate::host::check::instances;
use crate::instances::{CreateInstances, Instanced, InstancesId, WriteInstances};

use crate::host::check::mesh::{self, Counted};
use crate::host::check::program;
use crate::host::made::Owned;
use crate::mesh::{CreateMesh, MeshId, Meshed, VertexLayout};
use crate::program::{Binding, CreateProgram, PerInstance, ProgramId, ProgramRefused, Programmed};

use crate::host::check::storage;
use crate::shape::{DepthFormat, Shape};
use crate::storage::{CreateStorage, CreateZeroedStorage, Stored, WriteStorage};

use crate::host::check::uniforms;
use crate::host::shared_texture::{
    AdoptSharedTexture, MarkSharedTextureDirty, RebindSharedTexture, SharedTextureAdopted, SharedTextureRebound,
    SharedTextureRefused, shared_texture_format,
};
use crate::texture::{
    self, CreateTexture, CreateTexture3d, Texture3dId, TextureFormat, TextureId, Textured, Textured3d, WriteTexture3d,
};
use crate::uniforms::{CreateUniforms, Uniformed, UniformsId, WriteUniforms};
use aethereal_actor::{Fault, Level, Turn};
use aethereal_data::{ActorId, Str};

/// A mesh on the GPU.
pub(super) struct Mesh {
    pub(super) vertices: wgpu::Buffer,
    pub(super) indices: wgpu::Buffer,
    pub(super) counted: Counted,
    pub(super) layout: VertexLayout,
}

/// Whether a kept 2D texture holds colour pixels (sampled as `texture_2d<f32>` and read back) or depth samples
/// (sampled as `texture_depth_2d`, produced by an `Ends::Depth` frame).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureKind {
    Colour(TextureFormat),
    Depth(DepthFormat),
}

/// A texture on the GPU, the view a program samples it through, and whether it holds colour or depth.
pub(super) struct Texture {
    pub(super) made: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    pub(super) kind: TextureKind,
    pub(super) origin: Origin,
}

/// A 3D texture on the GPU, the view a program samples or compute writes through, its dimensions and format, and
/// whether it was created with `STORAGE_BINDING`.
pub struct Texture3d {
    pub made: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub format: TextureFormat,
    pub writable: bool,
}

/// What a texture holds: the pixels it was made of, what the frame of this id draws into it at each `Render`, or an
/// external same-device shared texture adopted zero-copy via [`AdoptSharedTexture`](crate::AdoptSharedTexture).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    Pixels,
    Frame(u64),
    Shared,
}

/// A program on the GPU: its pipeline, with what its stages read, what it binds, the layout of each group it binds in,
/// and the shape it draws into.
#[derive(Clone)]
pub(super) struct Program {
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) stages: Stages,
    pub(super) bindings: Vec<Binding>,
    pub(super) groups: Vec<wgpu::BindGroupLayout>,
    pub(super) shape: Shape,
}

/// A compute program on the GPU: its pipeline, what it binds, how it reads the targets of the pass it joins, bound in its
/// first group when it reads any, the layout of each group it binds in, the size of its
/// workgroups, which a dispatch counts the workgroups it runs by, and the storage it binds that ends in an array whose
/// length is its buffer's, which a dispatch for each element counts the elements of (ADR-0026).
#[derive(Clone)]
pub(super) struct Compute {
    pub(super) pipeline: wgpu::ComputePipeline,
    pub(super) bindings: Vec<Binding>,
    pub reads: Vec<Read>,
    pub(super) groups: Vec<wgpu::BindGroupLayout>,
    pub(super) workgroup: [u32; 3],
    pub(super) arrays: Vec<Array>,
}

/// Whether a draw program binds the renderer's picking step, and at which group index (ADR-0055).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickingGroup {
    /// Colour draw programs bind the picking step at this bind group index.
    Bound(u32),
    /// Depth-only draw programs skip picking injection and bind no picking group.
    None,
}

/// What a program's stages read.
#[derive(Clone)]
pub(super) enum Stages {
    /// It draws placements: vertices laid out as `layout`, what `instances` says once per instance, and the targets of
    /// the pass it joins as `reads` says, bound in its first group when it reads any, binding the picking step as
    /// `picking` says (ADR-0055).
    Draws { layout: VertexLayout, instances: PerInstance, reads: Vec<Read>, picking: PickingGroup },
    /// It is an effect, drawn over a whole target, reading targets as `reads` says, bound in its first group, which is
    /// empty when it reads none.
    Effect { reads: Vec<Read> },
}

/// Instances on the GPU: a buffer with room for their capacity, how they stand, and how a record is laid out.
pub(super) struct Instances {
    pub(super) buffer: wgpu::Buffer,
    pub(super) held: instances::Held,
    pub(super) layout: VertexLayout,
}

/// Uniforms on the GPU, and their size in bytes.
pub(super) struct Uniforms {
    pub(super) buffer: wgpu::Buffer,
    pub(super) size: u32,
}

/// Storage on the GPU, and its size in bytes.
pub(super) struct Storage {
    pub(super) buffer: wgpu::Buffer,
    pub(super) size: u64,
}

/// A texture made on `device` and written through `queue` of `pixels`, `width` by `height` of `format`, checked before:
/// sampled, written, and read back.
pub(super) fn uploaded(
    (device, queue): Opened<'_>,
    (width, height): (u32, u32),
    format: TextureFormat,
    pixels: &[u8],
) -> Texture {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let made = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: format.wgpu(),
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(width * format.bytes()),
        rows_per_image: Some(height),
    };
    queue.write_texture(made.as_image_copy(), pixels, layout, size);
    let view = made.create_view(&wgpu::TextureViewDescriptor::default());

    Texture { made, view, kind: TextureKind::Colour(format), origin: Origin::Pixels }
}

/// A 3D texture made on `device` and optionally written through `queue` when `pixels` is non-empty, checked before:
/// sampled, writable by compute when `writable` is `true`, and updatable by its maker.
pub fn uploaded_3d(
    (device, queue): Opened<'_>,
    (width, height, depth): (u32, u32, u32),
    format: TextureFormat,
    writable: bool,
    pixels: &[u8],
) -> Texture3d {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: depth };
    let mut usage =
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC;
    if writable {
        usage |= wgpu::TextureUsages::STORAGE_BINDING;
    }
    let made = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: format.wgpu(),
        usage,
        view_formats: &[],
    });
    if !pixels.is_empty() {
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * format.bytes()),
            rows_per_image: Some(height),
        };
        queue.write_texture(made.as_image_copy(), pixels, layout, size);
    }
    let view = made.create_view(&wgpu::TextureViewDescriptor::default());

    Texture3d { made, view, width, height, depth, format, writable }
}

// The renderer is a root, made by the chassis that opened the GPU (ADR-0021, ADR-0022).

impl Renderer {
    pub(crate) fn handle_create_mesh(
        &mut self,
        create: CreateMesh,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Meshed, Fault> {
        // Copied out of the store: the bytes are read through the turn, as the GPU is opened through it.
        let vertices = turn.read(&create.vertices).to_vec();
        let indices = turn.read(&create.indices).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let counted = match mesh::check(&create.layout, &vertices, &indices, &limits) {
            Ok(counted) => counted,
            Err(why) => return Ok(Meshed::Refused(why)),
        };

        self.watch.uploaded(vertices.len() + indices.len());
        let gpu = turn.open(&mut self.gpu)?;
        let mesh = Mesh {
            vertices: upload(gpu, &vertices, wgpu::BufferUsages::VERTEX),
            indices: upload(gpu, &indices, wgpu::BufferUsages::INDEX),
            counted,
            layout: create.layout,
        };
        let id = self.made(turn, |kept, id, maker| {
            kept.mark_queue_write();
            kept.meshes.keep(id, maker, mesh);
        })?;

        Ok(Meshed::Made(MeshId { id }))
    }

    pub(crate) fn handle_create_texture(
        &mut self,
        create: CreateTexture,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Textured, Fault> {
        let CreateTexture { width, height, format, pixels } = create;
        let pixels = turn.read(&pixels).to_vec();
        let most = turn.open(&mut self.gpu)?.device().limits().max_texture_dimension_2d;
        if let Err(why) = texture::check(width, height, format, &pixels, most) {
            return Ok(Textured::Refused(why));
        }

        let gpu = turn.open(&mut self.gpu)?;
        let texture = uploaded((gpu.device(), gpu.queue()), (width, height), format, &pixels);
        self.watch.uploaded(pixels.len());
        let id = self.made(turn, |kept, id, maker| {
            kept.mark_queue_write();
            kept.textures.keep(id, maker, texture);
        })?;

        Ok(Textured::Made(TextureId { id }))
    }

    pub(crate) fn handle_adopt_shared_texture(
        &mut self,
        request: AdoptSharedTexture,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SharedTextureAdopted, Fault> {
        let handle = turn.take(request.texture)?;
        let made = turn.resource(&handle)?.0.clone();
        let _ = turn.give(handle)?;

        if !made.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
            return Ok(SharedTextureAdopted::Refused(SharedTextureRefused::MissingTextureBinding));
        }
        let Some(format) = shared_texture_format(made.format()) else {
            return Ok(SharedTextureAdopted::Refused(SharedTextureRefused::UnsupportedFormat));
        };

        let view = made.create_view(&wgpu::TextureViewDescriptor::default());
        let texture = Texture { made, view, kind: TextureKind::Colour(format), origin: Origin::Shared };
        let id = self.made(turn, |kept, id, maker| {
            kept.textures.keep(id, maker, texture);
        })?;

        Ok(SharedTextureAdopted::Adopted(TextureId { id }))
    }

    pub(crate) fn handle_rebind_shared_texture(
        &mut self,
        request: RebindSharedTexture,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SharedTextureRebound, Fault> {
        let by = turn.sender().id();
        let handle = turn.take(request.texture)?;
        let made = turn.resource(&handle)?.0.clone();
        let _ = turn.give(handle)?;

        if !made.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
            return Ok(SharedTextureRebound::Refused(SharedTextureRefused::MissingTextureBinding));
        }
        let Some(format) = shared_texture_format(made.format()) else {
            return Ok(SharedTextureRebound::Refused(SharedTextureRefused::UnsupportedFormat));
        };

        let device = turn.open(&mut self.gpu)?.device().clone();
        let kept = turn.open(&mut self.kept)?;
        match kept.textures.maker(request.id.id) {
            None => return Ok(SharedTextureRebound::Refused(SharedTextureRefused::UnknownTexture)),
            Some(owner) if owner != by => return Ok(SharedTextureRebound::Refused(SharedTextureRefused::NotOwner)),
            Some(_) => {}
        }
        if kept.textures.get(request.id.id).is_none_or(|tex| tex.origin != Origin::Shared) {
            return Ok(SharedTextureRebound::Refused(SharedTextureRefused::NotOwner));
        }

        let view = made.create_view(&wgpu::TextureViewDescriptor::default());
        let _ = kept.textures.change(request.id.id, |tex| {
            tex.made = made;
            tex.view = view.clone();
            tex.kind = TextureKind::Colour(format);
        });
        kept.rebind(&device, request.id.id, &view);
        kept.mark_dirty();

        Ok(SharedTextureRebound::Rebound)
    }

    pub(crate) fn handle_mark_shared_texture_dirty(
        &mut self,
        mail: MarkSharedTextureDirty,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let by = turn.sender().id();
        let kept = turn.open(&mut self.kept)?;
        let is_owned_shared = kept.textures.maker(mail.texture.id) == Some(by)
            && kept.textures.get(mail.texture.id).is_some_and(|tex| tex.origin == Origin::Shared);
        if is_owned_shared {
            kept.mark_dirty();
        }

        Ok(())
    }

    pub fn handle_create_texture_3d(
        &mut self,
        create: CreateTexture3d,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Textured3d, Fault> {
        let CreateTexture3d { width, height, depth, format, writable, pixels } = create;
        let pixels = turn.read(&pixels).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let most = limits.max_texture_dimension_3d;
        let most_bytes = texture::MAX_TEXTURE_3D_BYTES.min(limits.max_buffer_size);
        if let Err(why) = texture::check_3d((width, height, depth), format, writable, &pixels, (most, most_bytes)) {
            return Ok(Textured3d::Refused(why));
        }

        let gpu = turn.open(&mut self.gpu)?;
        let made = uploaded_3d((gpu.device(), gpu.queue()), (width, height, depth), format, writable, &pixels);
        if !pixels.is_empty() {
            self.watch.uploaded(pixels.len());
        }
        let wrote_pixels = !pixels.is_empty();
        let id = self.made(turn, |kept, id, maker| {
            if wrote_pixels {
                kept.mark_queue_write();
            }
            kept.textures_3d.keep(id, maker, made);
        })?;

        Ok(Textured3d::Made(Texture3dId::new(id)))
    }

    pub fn handle_write_texture_3d(&mut self, write: &WriteTexture3d, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let pixels = turn.read(&write.pixels).to_vec();
        let kept = turn.open(&mut self.kept)?;
        let written = kept.textures_3d.owned(write.texture.raw(), by, |texture| {
            let expected = texture::volume_bytes((texture.width, texture.height, texture.depth), texture.format);
            let fits = pixels.len() as u64 == expected;
            let desc = (texture.made.clone(), (texture.width, texture.height, texture.depth), texture.format);
            (fits, desc)
        });
        let (made, (width, height, depth), format) = match written {
            Owned::Mine((true, desc)) => {
                kept.mark_dirty();
                desc
            }
            Owned::Mine((false, _)) => {
                turn.log(
                    Level::Warn,
                    format_args!("{:?} was not written: pixel bytes do not match volume", write.texture),
                );
                return Ok(());
            }
            Owned::NotOwner => {
                turn.log(Level::Warn, format_args!("{:?} was not written: another made it", write.texture));
                return Ok(());
            }
            Owned::Unknown => {
                turn.log(Level::Warn, format_args!("{:?} was not written: no such thing", write.texture));
                return Ok(());
            }
        };

        let size = wgpu::Extent3d { width, height, depth_or_array_layers: depth };
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * format.bytes()),
            rows_per_image: Some(height),
        };
        turn.open(&mut self.gpu)?.queue().write_texture(made.as_image_copy(), &pixels, layout, size);
        turn.open(&mut self.kept)?.mark_queue_write();
        self.watch.uploaded(pixels.len());

        Ok(())
    }

    /// Resolves a draw [`Program`] through [`Kept::pipelines`](super::Kept), returning `(program, compiled_shader)`
    /// where `compiled_shader` is `false` on a full pipeline cache hit.
    pub(super) fn build_program(
        &mut self,
        create: &CreateProgram,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Result<(Program, bool), ProgramRefused>, Fault> {
        // Copied out of the store, as a mesh's bytes are: the GPU is opened through the turn.
        let bytes = turn.read(&create.wgsl).to_vec();
        let key = DrawPipelineKey::new(bytes.clone(), create);
        if let Some(cached) = turn.open(&mut self.kept)?.pipelines.get_draw(&key) {
            return Ok(Ok((cached, false)));
        }

        let limits = turn.open(&mut self.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| program::check(create, wgsl, &limits));
        let wgsl = match checked {
            Ok(wgsl) => wgsl,
            Err(why) => return Ok(Err(why)),
        };

        let (picking, cached_module) = {
            let kept = turn.open(&mut self.kept)?;
            (kept.picker.layout().clone(), kept.pipelines.get_shader(&wgsl))
        };
        let gpu = turn.open(&mut self.gpu)?;
        let built = validated(gpu.device(), || pipeline_with_module(gpu, create, &wgsl, cached_module, &picking));
        let (made, compiled_module) = match built {
            Ok(built) => built,
            Err(message) => return Ok(Err(ProgramRefused::Invalid { message: Str::from_owned(message) })),
        };

        let kept = turn.open(&mut self.kept)?;
        if let Some(module) = compiled_module {
            kept.pipelines.insert_shader(wgsl, module);
        }
        kept.pipelines.insert_draw(key, made.clone());

        Ok(Ok((made, true)))
    }

    /// Resolves a full-screen effect [`Program`] through [`Kept::pipelines`](super::Kept), caching both the shared
    /// cover vertex shader and the fragment shader/pipeline.
    pub(super) fn build_effect(
        &mut self,
        create: &CreateEffect,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Result<(Program, bool), ProgramRefused>, Fault> {
        let bytes = turn.read(&create.wgsl).to_vec();
        let key = EffectPipelineKey::new(bytes.clone(), create);
        if let Some(cached) = turn.open(&mut self.kept)?.pipelines.get_effect(&key) {
            return Ok(Ok((cached, false)));
        }

        let limits = turn.open(&mut self.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| effect::check(create, wgsl, &limits).map(|()| wgsl));
        let wgsl = match checked {
            Ok(wgsl) => wgsl,
            Err(why) => return Ok(Err(why)),
        };

        let (cached_cover, cached_module) = {
            let kept = turn.open(&mut self.kept)?;
            (kept.pipelines.get_shader(COVER), kept.pipelines.get_shader(wgsl))
        };
        let gpu = turn.open(&mut self.gpu)?;
        let built = validated(gpu.device(), || {
            effect_pipeline_with_modules(gpu.device(), create, wgsl, cached_cover, cached_module)
        });
        let (made, compiled_cover, compiled_module) = match built {
            Ok(built) => built,
            Err(message) => return Ok(Err(ProgramRefused::Invalid { message: Str::from_owned(message) })),
        };

        let kept = turn.open(&mut self.kept)?;
        if let Some(cover) = compiled_cover {
            kept.pipelines.insert_shader(String::from(COVER), cover);
        }
        if let Some(module) = compiled_module {
            kept.pipelines.insert_shader(String::from(wgsl), module);
        }
        kept.pipelines.insert_effect(key, made.clone());

        Ok(Ok((made, true)))
    }

    /// Resolves a [`Compute`] pipeline through [`Kept::pipelines`](super::Kept), returning `(compute, compiled_shader)`
    /// where `compiled_shader` is `false` on a full pipeline cache hit.
    pub(super) fn build_compute(
        &mut self,
        create: &CreateCompute,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Result<(Compute, bool), ProgramRefused>, Fault> {
        let bytes = turn.read(&create.wgsl).to_vec();
        let key = ComputePipelineKey::new(bytes.clone(), create);
        if let Some(cached) = turn.open(&mut self.kept)?.pipelines.get_compute(&key) {
            return Ok(Ok((cached, false)));
        }

        let limits = turn.open(&mut self.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| Ok((wgsl, compute::check(create, wgsl, &limits)?)));
        let (wgsl, checked) = match checked {
            Ok(checked) => checked,
            Err(why) => return Ok(Err(why)),
        };

        let cached_module = turn.open(&mut self.kept)?.pipelines.get_shader(wgsl);
        let gpu = turn.open(&mut self.gpu)?;
        let built = validated(gpu.device(), || {
            compute_pipeline_with_module(gpu.device(), create, wgsl, checked, cached_module)
        });
        let (made, compiled_module) = match built {
            Ok(built) => built,
            Err(message) => return Ok(Err(ProgramRefused::Invalid { message: Str::from_owned(message) })),
        };

        let kept = turn.open(&mut self.kept)?;
        if let Some(module) = compiled_module {
            kept.pipelines.insert_shader(String::from(wgsl), module);
        }
        kept.pipelines.insert_compute(key, made.clone());

        Ok(Ok((made, true)))
    }

    pub(crate) fn handle_create_program(
        &mut self,
        create: &CreateProgram,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Programmed, Fault> {
        let (made, compiled_shader) = match self.build_program(create, turn)? {
            Ok(built) => built,
            Err(why) => return Ok(Programmed::Refused(why)),
        };
        let id = self.made(turn, |kept, id, maker| kept.programs.keep(id, maker, made))?;
        if compiled_shader {
            self.log_gpu_errors(turn)?;
        }

        Ok(Programmed::Made(ProgramId { id }))
    }

    pub(crate) fn handle_create_compute(
        &mut self,
        create: &CreateCompute,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Computed, Fault> {
        let (made, compiled_shader) = match self.build_compute(create, turn)? {
            Ok(built) => built,
            Err(why) => return Ok(Computed::Refused(why)),
        };
        let id = self.made(turn, |kept, id, maker| kept.computes.keep(id, maker, made))?;
        if compiled_shader {
            self.log_gpu_errors(turn)?;
        }

        Ok(Computed::Made(ComputeId { id }))
    }

    pub(crate) fn handle_create_instances(
        &mut self,
        create: CreateInstances,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Instanced, Fault> {
        let CreateInstances { layout, capacity, records } = create;
        let records = turn.read(&records).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let length = match instances::check(&layout, capacity, &records, &limits) {
            Ok(length) => length,
            Err(why) => return Ok(Instanced::Refused(why)),
        };

        let gpu = turn.open(&mut self.gpu)?;
        let room = u64::from(capacity) * u64::from(layout.stride);
        let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: room,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue().write_buffer(&buffer, 0, &records);
        self.watch.uploaded(records.len());
        let held = instances::Held { stride: layout.stride, capacity, length };
        let made = Instances { buffer, held, layout };
        let id = self.made(turn, |kept, id, maker| {
            kept.mark_queue_write();
            kept.instances.keep(id, maker, made);
        })?;

        Ok(Instanced::Made(InstancesId { id }))
    }

    pub(crate) fn handle_write_instances(
        &mut self,
        write: &WriteInstances,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let by = turn.sender().id();
        let records = turn.read(&write.records).to_vec();
        let kept = turn.open(&mut self.kept)?;
        let written = kept.instances.owned(write.instances.id, by, |instances| {
            let length = instances.held.write(write.first, records.len() as u64);
            if let Ok(length) = length {
                instances.held.length = length;
            }
            length.map(|_| (instances.buffer.clone(), instances.held.stride))
        });
        let (buffer, stride) = match written {
            Owned::Mine(Ok(written)) => {
                kept.mark_dirty();
                written
            }
            Owned::Mine(Err(why)) => {
                turn.log(Level::Warn, format_args!("{:?} was not written: {why:?}", write.instances));
                return Ok(());
            }
            Owned::NotOwner => {
                turn.log(Level::Warn, format_args!("{:?} was not written: another made it", write.instances));
                return Ok(());
            }
            Owned::Unknown => {
                turn.log(Level::Warn, format_args!("{:?} was not written: no such thing", write.instances));
                return Ok(());
            }
        };

        let at = u64::from(write.first) * u64::from(stride);
        turn.open(&mut self.gpu)?.queue().write_buffer(&buffer, at, &records);
        turn.open(&mut self.kept)?.mark_queue_write();
        self.watch.uploaded(records.len());

        Ok(())
    }

    pub(crate) fn handle_create_uniforms(
        &mut self,
        create: &CreateUniforms,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Uniformed, Fault> {
        let bytes = turn.read(&create.bytes).to_vec();
        let most = turn.open(&mut self.gpu)?.device().limits().max_uniform_buffer_binding_size;
        let size = match uniforms::check(&bytes, most) {
            Ok(size) => size,
            Err(why) => return Ok(Uniformed::Refused(why)),
        };

        self.watch.uploaded(bytes.len());
        let gpu = turn.open(&mut self.gpu)?;
        let buffer = upload(gpu, &bytes, wgpu::BufferUsages::UNIFORM);
        let made = Uniforms { buffer, size };
        let id = self.made(turn, |kept, id, maker| {
            kept.mark_queue_write();
            kept.uniforms.keep(id, maker, made);
        })?;

        Ok(Uniformed::Made(UniformsId { id }))
    }

    pub(crate) fn handle_write_uniforms(
        &mut self,
        write: &WriteUniforms,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let by = turn.sender().id();
        let bytes = turn.read(&write.bytes).to_vec();
        let kept = turn.open(&mut self.kept)?;
        let written = kept.uniforms.owned(write.uniforms.id, by, |uniforms| {
            let fits = uniforms::writes(uniforms.size, write.first, bytes.len() as u64);
            (fits, uniforms.buffer.clone())
        });
        let buffer = match written {
            Owned::Mine((true, buffer)) => {
                kept.mark_uniform_dirty(write.uniforms.id);
                buffer
            }
            Owned::Mine((false, _)) => {
                turn.log(Level::Warn, format_args!("{:?} was not written: it lies outside them", write.uniforms));
                return Ok(());
            }
            Owned::NotOwner => {
                turn.log(Level::Warn, format_args!("{:?} was not written: another made them", write.uniforms));
                return Ok(());
            }
            Owned::Unknown => {
                turn.log(Level::Warn, format_args!("{:?} was not written: no such thing", write.uniforms));
                return Ok(());
            }
        };

        turn.open(&mut self.gpu)?.queue().write_buffer(&buffer, u64::from(write.first), &bytes);
        turn.open(&mut self.kept)?.mark_queue_write();
        self.watch.uploaded(bytes.len());

        Ok(())
    }

    pub(crate) fn handle_create_storage(
        &mut self,
        create: &CreateStorage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Stored, Fault> {
        let bytes = turn.read(&create.bytes).to_vec();
        self.watch.uploaded(bytes.len());
        let stored = self.store(turn, bytes.len() as u64, |gpu| upload(gpu, &bytes, STORAGE_USAGE))?;
        if matches!(stored, Stored::Made(_)) {
            turn.open(&mut self.kept)?.mark_queue_write();
        }
        Ok(stored)
    }

    pub(crate) fn handle_create_zeroed_storage(
        &mut self,
        create: CreateZeroedStorage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Stored, Fault> {
        // WebGPU makes a buffer with every byte zero.
        self.store(turn, create.bytes, |gpu| {
            gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: create.bytes,
                usage: STORAGE_USAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
    }

    pub(crate) fn handle_write_storage(
        &mut self,
        write: &WriteStorage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let by = turn.sender().id();
        let bytes = turn.read(&write.bytes).to_vec();
        let kept = turn.open(&mut self.kept)?;
        let written = kept.storage.owned(write.storage.id, by, |storage| {
            let fits = storage::fits(storage.size, write.first, bytes.len() as u64);
            (fits, storage.buffer.clone())
        });
        let buffer = match written {
            Owned::Mine((true, buffer)) => {
                kept.mark_dirty();
                buffer
            }
            Owned::Mine((false, _)) => {
                turn.log(Level::Warn, format_args!("{:?} was not written: it lies outside it", write.storage));
                return Ok(());
            }
            Owned::NotOwner => {
                turn.log(Level::Warn, format_args!("{:?} was not written: another made it", write.storage));
                return Ok(());
            }
            Owned::Unknown => {
                turn.log(Level::Warn, format_args!("{:?} was not written: no such thing", write.storage));
                return Ok(());
            }
        };

        turn.open(&mut self.gpu)?.queue().write_buffer(&buffer, write.first, &bytes);
        turn.open(&mut self.kept)?.mark_queue_write();
        self.watch.uploaded(bytes.len());

        Ok(())
    }

    pub(crate) fn handle_create_effect(
        &mut self,
        create: CreateEffect,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Effected, Fault> {
        let (made, compiled_shader) = match self.build_effect(&create, turn)? {
            Ok(built) => built,
            Err(why) => return Ok(Effected::Refused(why)),
        };
        let id = self.made(turn, |kept, id, maker| kept.programs.keep(id, maker, made))?;
        if compiled_shader {
            self.log_gpu_errors(turn)?;
        }

        Ok(Effected::Made(MadeEffect { program: ProgramId { id }, reads: create.reads }))
    }

    /// Releases what the sender made, as it asks. A dispatch that runs once, released before it ran, never runs, and
    /// its maker, which released it, is not told.
    pub(crate) fn handle_release(&mut self, release: Release, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let kept = turn.open(&mut self.kept)?;
        let released = kept.release(release, by);
        if matches!(released, Owned::Mine(())) {
            kept.mark_queue_release();
            kept.mark_dirty();
        }
        let held = kept.reorder_after_release();
        log_held(turn, &held);
        match released {
            Owned::Mine(()) => {}
            Owned::NotOwner => turn.log(Level::Warn, format_args!("{release:?} was not released: another made it")),
            Owned::Unknown => turn.log(Level::Warn, format_args!("{release:?} was not released: no such thing")),
        }
        self.untell_gone(turn)?;
        self.refuse_gone_pending_targets(turn)?;

        self.tell_unjoined(turn)
    }
}

impl Kept {
    /// Releases what `release` names, when `by` made it, with what goes with it: a frame's texture and its lists, and
    /// the records placements of released instances draw from then.
    pub(super) fn release(&mut self, release: Release, by: ActorId) -> Owned<()> {
        match release {
            Release::Mesh(mesh) => self.meshes.release(mesh.id, by).map(drop),
            Release::Texture(texture) => self.textures.release(texture.id, by).map(drop),
            Release::Texture3d(texture) => self.textures_3d.release(texture.raw(), by).map(drop),
            Release::Program(program) => self.programs.release(program.id, by).map(drop),
            Release::Compute(compute) => self.computes.release(compute.id, by).map(drop),
            Release::Instances(instances) => {
                let released = self.instances.release(instances.id, by);
                if let Owned::Mine(made) = &released {
                    self.last_drawn(instances.id, made.held.length);
                }
                released.map(drop)
            }
            Release::Uniforms(uniforms) => self.uniforms.release(uniforms.id, by).map(drop),
            Release::Storage(storage) => self.storage.release(storage.id, by).map(drop),
            Release::Placement(placement) => self.release_placement(placement.id, by),
            Release::Dispatch(dispatch) => {
                let released = self.dispatches.release(dispatch.id, by);
                if let Owned::Mine(_) = &released {
                    self.lists.released(dispatch.id, by);
                }
                released.map(drop)
            }
            Release::Font(font) => self.text.faces.made.release(font.id, by).map(drop),
            Release::Text(text) => self.text.release_text(text.id, by, &mut self.lists),
            Release::Frame(frame) => {
                let released = self.frames.release(frame.id, by);
                if let Owned::Mine(walk) = &released {
                    self.unframed([(frame.id, walk.texture())]);
                }
                released.map(drop)
            }
        }
    }

    /// Releases the placement `placement`, of a mesh or of a text, when `by` made it, taking it out of `by`'s lists in
    /// this turn (ADR-0031).
    pub(super) fn release_placement(&mut self, placement: u64, by: ActorId) -> Owned<()> {
        let released = self.placements.release(placement, by);
        if let Owned::Mine(_) = &released {
            self.lists.released(placement, by);
        }
        let unknown = matches!(released, Owned::Unknown);
        if unknown {
            return self.text.release_placement(placement, by, &mut self.lists);
        }

        released.map(drop)
    }

    /// Releases everything `maker`, which ended, made, with its lists, and answers each dispatch that ran before and
    /// is held now.
    pub(super) fn ended(&mut self, maker: ActorId) -> Vec<u64> {
        self.mark_queue_release();
        self.meshes.release_all(maker);
        self.textures.release_all(maker);
        self.textures_3d.release_all(maker);
        self.programs.release_all(maker);
        self.computes.release_all(maker);
        for (id, made) in self.instances.release_all(maker) {
            self.last_drawn(id, made.held.length);
        }
        self.uniforms.release_all(maker);
        self.storage.release_all(maker);
        self.placements.release_all(maker);
        self.text.ended(maker, &mut self.lists);
        self.lists.ended(maker);
        self.dispatches.release_all(maker);
        let frames: Vec<(u64, Option<u64>)> =
            self.frames.release_all(maker).into_iter().map(|(id, walk)| (id, walk.texture())).collect();
        self.unframed(frames);

        self.reorder_after_release()
    }

    /// Notes that the instances `instances` were released holding `length` records: what is placed of them draws
    /// that many from then.
    pub(super) fn last_drawn(&mut self, instances: u64, length: u32) {
        for placement in self.placements.values_mut() {
            if let Drawing::Records { instances: drawn, length: drawing, .. } = &mut placement.drawing
                && *drawn == instances
            {
                *drawing = Length::Last(length);
            }
        }
    }
}

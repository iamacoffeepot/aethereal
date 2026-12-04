//! Creating, updating, and releasing GPU resources (meshes, textures, programs, buffers).

use super::pipelines::{STORAGE_USAGE, compute_pipeline, effect_pipeline, pipeline, upload, validated};
use super::placing::{Drawing, Length};
use super::render::log_held;
use super::text::Opened;
use super::{Kept, Release, Renderer};
use crate::compute::{ComputeId, Computed, CreateCompute};
use crate::effect::{CreateEffect, Effected, MadeEffect, Read};
use crate::host::check::compute::{self, Array};
use crate::host::check::effect;
use crate::host::check::instances;
use crate::instances::{CreateInstances, Instanced, InstancesId, WriteInstances};

use crate::host::check::mesh::{self, Counted};
use crate::host::check::program;
use crate::host::made::Owned;
use crate::mesh::{CreateMesh, MeshId, Meshed, VertexLayout};
use crate::program::{Binding, CreateProgram, PerInstance, ProgramId, ProgramRefused, Programmed};

use crate::host::check::storage;
use crate::shape::Shape;
use crate::storage::{CreateStorage, CreateZeroedStorage, Stored, WriteStorage};

use crate::host::check::uniforms;
use crate::texture::{self, CreateTexture, TextureFormat, TextureId, Textured};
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

/// A texture on the GPU, the view a program samples it through, and its format, which it is read back in.
pub(super) struct Texture {
    pub(super) made: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    pub(super) format: TextureFormat,
    pub(super) origin: Origin,
}

/// What a texture holds: the pixels it was made of, or what the frame of this id draws into it at each `Render`.
#[derive(Clone, Copy)]
pub(super) enum Origin {
    Pixels,
    Frame(u64),
}

/// A program on the GPU: its pipeline, with what its stages read, what it binds, the layout of each group it binds in,
/// and the shape it draws into.
pub(super) struct Program {
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) stages: Stages,
    pub(super) bindings: Vec<Binding>,
    pub(super) groups: Vec<wgpu::BindGroupLayout>,
    pub(super) shape: Shape,
}

/// A compute program on the GPU: its pipeline, what it binds, the layout of each group it binds in, the size of its
/// workgroups, which a dispatch counts the workgroups it runs by, and the storage it binds that ends in an array whose
/// length is its buffer's, which a dispatch for each element counts the elements of (ADR-0026).
pub(super) struct Compute {
    pub(super) pipeline: wgpu::ComputePipeline,
    pub(super) bindings: Vec<Binding>,
    pub(super) groups: Vec<wgpu::BindGroupLayout>,
    pub(super) workgroup: [u32; 3],
    pub(super) arrays: Vec<Array>,
}

/// What a program's stages read.
pub(super) enum Stages {
    /// It draws placements: vertices laid out as `layout`, what `instances` says once per instance, and the targets of
    /// the pass it joins as `reads` says, bound in its first group when it reads any, binding the picking step in the
    /// group `picking`, after its own (ADR-0055).
    Draws { layout: VertexLayout, instances: PerInstance, reads: Vec<Read>, picking: u32 },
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

    Texture { made, view, format, origin: Origin::Pixels }
}

// The renderer is a root, made by the chassis that opened the GPU (ADR-0021, ADR-0022).

impl Renderer {
    pub(super) fn handle_create_mesh(
        &mut self,
        create: CreateMesh,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Meshed, Fault> {
        // Copied out of the store: the bytes are read through the turn, as the GPU is opened through it.
        let vertices = turn.read(&create.vertices).to_vec();
        let indices = turn.read(&create.indices).to_vec();
        let limits = turn.open(&mut self.state.gpu)?.device().limits();
        let counted = match mesh::check(&create.layout, &vertices, &indices, &limits) {
            Ok(counted) => counted,
            Err(why) => return Ok(Meshed::Refused(why)),
        };

        self.state.watch.uploaded(vertices.len() + indices.len());
        let gpu = turn.open(&mut self.state.gpu)?;
        let mesh = Mesh {
            vertices: upload(gpu, &vertices, wgpu::BufferUsages::VERTEX),
            indices: upload(gpu, &indices, wgpu::BufferUsages::INDEX),
            counted,
            layout: create.layout,
        };
        let id = self.made(turn, |kept, id, maker| kept.meshes.keep(id, maker, mesh))?;

        Ok(Meshed::Made(MeshId { id }))
    }

    pub(super) fn handle_create_texture(
        &mut self,
        create: CreateTexture,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Textured, Fault> {
        let CreateTexture { width, height, format, pixels } = create;
        let pixels = turn.read(&pixels).to_vec();
        let most = turn.open(&mut self.state.gpu)?.device().limits().max_texture_dimension_2d;
        if let Err(why) = texture::check(width, height, format, &pixels, most) {
            return Ok(Textured::Refused(why));
        }

        let gpu = turn.open(&mut self.state.gpu)?;
        let texture = uploaded((gpu.device(), gpu.queue()), (width, height), format, &pixels);
        self.state.watch.uploaded(pixels.len());
        let id = self.made(turn, |kept, id, maker| kept.textures.keep(id, maker, texture))?;

        Ok(Textured::Made(TextureId { id }))
    }

    pub(super) fn handle_create_program(
        &mut self,
        create: &CreateProgram,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Programmed, Fault> {
        // Copied out of the store, as a mesh's bytes are: the GPU is opened through the turn.
        let bytes = turn.read(&create.wgsl).to_vec();
        let limits = turn.open(&mut self.state.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| program::check(create, wgsl, &limits));
        let wgsl = match checked {
            Ok(wgsl) => wgsl,
            Err(why) => return Ok(Programmed::Refused(why)),
        };

        let picking = turn.open(&mut self.state.kept)?.picker.layout().clone();
        let gpu = turn.open(&mut self.state.gpu)?;
        let made = match validated(gpu.device(), || pipeline(gpu, create, &wgsl, &picking)) {
            Ok(made) => made,
            Err(message) => {
                return Ok(Programmed::Refused(ProgramRefused::Invalid { message: Str::from_owned(message) }));
            }
        };
        let id = self.made(turn, |kept, id, maker| kept.programs.keep(id, maker, made))?;
        self.log_gpu_errors(turn)?;

        Ok(Programmed::Made(ProgramId { id }))
    }

    pub(super) fn handle_create_compute(
        &mut self,
        create: &CreateCompute,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Computed, Fault> {
        let bytes = turn.read(&create.wgsl).to_vec();
        let limits = turn.open(&mut self.state.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| Ok((wgsl, compute::check(create, wgsl, &limits)?)));
        let (wgsl, checked) = match checked {
            Ok(checked) => checked,
            Err(why) => return Ok(Computed::Refused(why)),
        };

        let gpu = turn.open(&mut self.state.gpu)?;
        let made = match validated(gpu.device(), || compute_pipeline(gpu.device(), create, wgsl, checked)) {
            Ok(made) => made,
            Err(message) => {
                return Ok(Computed::Refused(ProgramRefused::Invalid { message: Str::from_owned(message) }));
            }
        };
        let id = self.made(turn, |kept, id, maker| kept.computes.keep(id, maker, made))?;
        self.log_gpu_errors(turn)?;

        Ok(Computed::Made(ComputeId { id }))
    }

    pub(super) fn handle_create_instances(
        &mut self,
        create: CreateInstances,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Instanced, Fault> {
        let CreateInstances { layout, capacity, records } = create;
        let records = turn.read(&records).to_vec();
        let limits = turn.open(&mut self.state.gpu)?.device().limits();
        let length = match instances::check(&layout, capacity, &records, &limits) {
            Ok(length) => length,
            Err(why) => return Ok(Instanced::Refused(why)),
        };

        let gpu = turn.open(&mut self.state.gpu)?;
        let room = u64::from(capacity) * u64::from(layout.stride);
        let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: room,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue().write_buffer(&buffer, 0, &records);
        self.state.watch.uploaded(records.len());
        let held = instances::Held { stride: layout.stride, capacity, length };
        let made = Instances { buffer, held, layout };
        let id = self.made(turn, |kept, id, maker| kept.instances.keep(id, maker, made))?;

        Ok(Instanced::Made(InstancesId { id }))
    }

    pub(super) fn handle_write_instances(
        &mut self,
        write: &WriteInstances,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let by = turn.sender().id();
        let records = turn.read(&write.records).to_vec();
        let kept = turn.open(&mut self.state.kept)?;
        let written = kept.instances.owned(write.instances.id, by, |instances| {
            let length = instances.held.write(write.first, records.len() as u64);
            if let Ok(length) = length {
                instances.held.length = length;
            }
            length.map(|_| (instances.buffer.clone(), instances.held.stride))
        });
        let (buffer, stride) = match written {
            Owned::Mine(Ok(written)) => written,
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
        turn.open(&mut self.state.gpu)?.queue().write_buffer(&buffer, at, &records);
        self.state.watch.uploaded(records.len());

        Ok(())
    }

    pub(super) fn handle_create_uniforms(
        &mut self,
        create: &CreateUniforms,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Uniformed, Fault> {
        let bytes = turn.read(&create.bytes).to_vec();
        let most = turn.open(&mut self.state.gpu)?.device().limits().max_uniform_buffer_binding_size;
        let size = match uniforms::check(&bytes, most) {
            Ok(size) => size,
            Err(why) => return Ok(Uniformed::Refused(why)),
        };

        self.state.watch.uploaded(bytes.len());
        let gpu = turn.open(&mut self.state.gpu)?;
        let buffer = upload(gpu, &bytes, wgpu::BufferUsages::UNIFORM);
        let made = Uniforms { buffer, size };
        let id = self.made(turn, |kept, id, maker| kept.uniforms.keep(id, maker, made))?;

        Ok(Uniformed::Made(UniformsId { id }))
    }

    pub(super) fn handle_write_uniforms(
        &mut self,
        write: &WriteUniforms,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let by = turn.sender().id();
        let bytes = turn.read(&write.bytes).to_vec();
        let kept = turn.open(&mut self.state.kept)?;
        let written = kept.uniforms.owned(write.uniforms.id, by, |uniforms| {
            let fits = uniforms::writes(uniforms.size, write.first, bytes.len() as u64);
            (fits, uniforms.buffer.clone())
        });
        let buffer = match written {
            Owned::Mine((true, buffer)) => buffer,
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

        turn.open(&mut self.state.gpu)?.queue().write_buffer(&buffer, u64::from(write.first), &bytes);
        self.state.watch.uploaded(bytes.len());

        Ok(())
    }

    pub(super) fn handle_create_storage(
        &mut self,
        create: &CreateStorage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Stored, Fault> {
        let bytes = turn.read(&create.bytes).to_vec();
        self.state.watch.uploaded(bytes.len());
        self.store(turn, bytes.len() as u64, |gpu| upload(gpu, &bytes, STORAGE_USAGE))
    }

    pub(super) fn handle_create_zeroed_storage(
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

    pub(super) fn handle_write_storage(
        &mut self,
        write: &WriteStorage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let by = turn.sender().id();
        let bytes = turn.read(&write.bytes).to_vec();
        let kept = turn.open(&mut self.state.kept)?;
        let written = kept.storage.owned(write.storage.id, by, |storage| {
            let fits = storage::fits(storage.size, write.first, bytes.len() as u64);
            (fits, storage.buffer.clone())
        });
        let buffer = match written {
            Owned::Mine((true, buffer)) => buffer,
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

        turn.open(&mut self.state.gpu)?.queue().write_buffer(&buffer, write.first, &bytes);
        self.state.watch.uploaded(bytes.len());

        Ok(())
    }

    pub(super) fn handle_create_effect(
        &mut self,
        create: CreateEffect,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Effected, Fault> {
        let bytes = turn.read(&create.wgsl).to_vec();
        let limits = turn.open(&mut self.state.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| effect::check(&create, wgsl, &limits).map(|()| wgsl));
        let wgsl = match checked {
            Ok(wgsl) => wgsl,
            Err(why) => return Ok(Effected::Refused(why)),
        };

        let gpu = turn.open(&mut self.state.gpu)?;
        let made = match validated(gpu.device(), || effect_pipeline(gpu.device(), &create, wgsl)) {
            Ok(made) => made,
            Err(message) => {
                return Ok(Effected::Refused(ProgramRefused::Invalid { message: Str::from_owned(message) }));
            }
        };
        let id = self.made(turn, |kept, id, maker| kept.programs.keep(id, maker, made))?;
        self.log_gpu_errors(turn)?;

        Ok(Effected::Made(MadeEffect { program: ProgramId { id }, reads: create.reads }))
    }

    /// Releases what the sender made, as it asks. A dispatch that runs once, released before it ran, never runs, and
    /// its maker, which released it, is not told.
    pub(super) fn handle_release(&mut self, release: Release, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let kept = turn.open(&mut self.state.kept)?;
        let released = kept.release(release, by);
        let held = kept.reorder_after_release();
        log_held(turn, &held);
        match released {
            Owned::Mine(()) => {}
            Owned::NotOwner => turn.log(Level::Warn, format_args!("{release:?} was not released: another made it")),
            Owned::Unknown => turn.log(Level::Warn, format_args!("{release:?} was not released: no such thing")),
        }
        self.untell_gone(turn)?;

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
        self.meshes.release_all(maker);
        self.textures.release_all(maker);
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

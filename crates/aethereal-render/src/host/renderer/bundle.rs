//! Atomic [`CreateBundle`] execution and rollback inside the host [`Renderer`] (ADR-0021, ADR-0025).

use super::frames::ReplacedMain;
use super::pipelines::{STORAGE_USAGE, compute_pipeline, effect_pipeline, pipeline, upload, validated};
use super::render::Told;
use super::resources::{Instances, Mesh, Uniforms, uploaded, uploaded_3d};
use super::{Release, Renderer};
use crate::bundle::{
    BundleBind, BundleDispatch, BundleDispatchTarget, BundleDoes, BundleDrawn, BundleFrame, BundleFrameRef,
    BundleHandles, BundleInvocations, BundleJoin, BundleOutput, BundlePassSpec, BundlePlace, BundleRef, BundleRefused,
    BundleResource, BundleStep, Bundled, CreateBundle, SlotKind,
};
use crate::compute::{ComputeId, CreateCompute};
use crate::dispatch::{CreateDispatch, Dispatch, DispatchId, DispatchRan, DispatchRefused, Invocations, Runs};
use crate::effect::{CreateEffect, MadeEffect};
use crate::frame::{CreateFrame, Does, Frame, FrameId, Framed, PassSpec};
use crate::host::check::{compute, effect, frame, instances, mesh, placement, program, storage, uniforms};
use crate::instances::{CreateInstances, InstancesId};
use crate::mesh::{CreateMesh, MeshId};
use crate::placement::{Bind, Drawn, Join, Place, PlacementId, Resource};
use crate::program::{CreateProgram, ProgramId, ProgramRefused};
use crate::storage::{CreateStorage, CreateZeroedStorage, StorageId};
use crate::texture::{self, CreateTexture, CreateTexture3d, Texture3dId, TextureId};
use crate::uniforms::{CreateUniforms, UniformsId};
use aethereal_actor::{Fault, Level, Turn};
use aethereal_data::{ActorId, Str};

/// One rollback action recorded as each bundle step succeeds.
enum UndoStep {
    Release(Release),
    Frame { frame: FrameId, replaced: Option<ReplacedMain> },
}

/// Accumulated state while executing a [`CreateBundle`] turn.
struct Execution {
    outputs: Vec<BundleOutput>,
    undo: Vec<UndoStep>,
    uploaded_bytes: usize,
    compiled_shader: bool,
    created_frame: bool,
}

impl Execution {
    fn with_capacity(steps: usize) -> Self {
        Self {
            outputs: Vec::with_capacity(steps),
            undo: Vec::with_capacity(steps),
            uploaded_bytes: 0,
            compiled_shader: false,
            created_frame: false,
        }
    }

    fn record_release(&mut self, output: BundleOutput, release: Release) {
        self.outputs.push(output);
        self.undo.push(UndoStep::Release(release));
    }
}

impl Renderer {
    /// Executes every step in `create` atomically in order, rolling back all earlier allocations on any refusal so
    /// zero GPU resources or slots leak.
    pub fn handle_create_bundle(&mut self, create: CreateBundle, turn: &mut Turn<'_, Self>) -> Result<Bundled, Fault> {
        let sender = turn.sender();
        let maker = sender.id();
        let initial_owed_dispatches = self.owed.dispatches.len();
        let mut execution = Execution::with_capacity(create.steps.len());

        for (index, step) in create.steps.into_iter().enumerate() {
            let step_index = u32::try_from(index).unwrap_or(u32::MAX);
            if let Err(reason) = self.run_bundle_step(step, maker, turn, &mut execution)? {
                self.rollback_bundle(maker, initial_owed_dispatches, execution, turn)?;
                return Ok(Bundled::Refused { step: step_index, reason });
            }
        }

        drop(execution.undo);
        if !execution.outputs.is_empty() {
            self.watch.uploaded(execution.uploaded_bytes);
            let first = turn.open(&mut self.kept)?.makers.made(maker);
            if first {
                turn.watch(sender);
            }
        }
        if execution.compiled_shader {
            self.log_gpu_errors(turn)?;
        }
        if execution.created_frame {
            self.log_frame_warnings(turn)?;
        }
        turn.open(&mut self.kept)?.mark_dirty();

        Ok(Bundled::Made(BundleHandles::new(execution.outputs)))
    }

    /// Executes one `step`, pushing its output and undo entry into `execution` on success, or returning the step's
    /// refusal reason.
    fn run_bundle_step(
        &mut self,
        step: BundleStep,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        match step {
            BundleStep::Uniforms(create) => self.bundle_uniforms(&create, maker, turn, execution),
            BundleStep::Storage(create) => self.bundle_storage(&create, maker, turn, execution),
            BundleStep::ZeroedStorage(create) => self.bundle_zeroed_storage(create, maker, turn, execution),
            BundleStep::Mesh(create) => self.bundle_mesh(create, maker, turn, execution),
            BundleStep::Instances(create) => self.bundle_instances(create, maker, turn, execution),
            BundleStep::Texture(create) => self.bundle_texture(create, maker, turn, execution),
            BundleStep::Texture3d(create) => self.bundle_texture_3d(create, maker, turn, execution),
            BundleStep::Program(create) => self.bundle_program(&create, maker, turn, execution),
            BundleStep::Effect(create) => self.bundle_effect(create, maker, turn, execution),
            BundleStep::Compute(create) => self.bundle_compute(&create, maker, turn, execution),
            BundleStep::Frame(create) => self.bundle_frame(create, maker, turn, execution),
            BundleStep::Place(create) => self.bundle_place(create, maker, turn, execution),
            BundleStep::Dispatch(create) => self.bundle_dispatch(create, maker, turn, execution),
        }
    }

    /// Rolls back every created resource in reverse order and restores any displaced window main frames or owed
    /// dispatches.
    fn rollback_bundle(
        &mut self,
        maker: ActorId,
        initial_owed_dispatches: usize,
        execution: Execution,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.owed.dispatches.truncate(initial_owed_dispatches);
        let kept = turn.open(&mut self.kept)?;
        for step in execution.undo.into_iter().rev() {
            match step {
                UndoStep::Release(release) => {
                    kept.release(release, maker);
                }
                UndoStep::Frame { frame, replaced } => {
                    kept.release(Release::Frame(frame), maker);
                    if let Some(replaced) = replaced {
                        kept.restore_main(replaced);
                    }
                }
            }
        }
        kept.reorder();
        if execution.compiled_shader {
            self.log_gpu_errors(turn)?;
        }

        Ok(())
    }

    /// Logs warnings for any existing placements or dispatches orphaned by a replaced window main frame.
    fn log_frame_warnings(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let kept = turn.open(&mut self.kept)?;
        let (undrawn, unrun) = (kept.undrawn(), kept.unrun());
        for (placement, window, pass) in undrawn {
            turn.log(
                Level::Warn,
                format_args!(
                    "placement {placement} is not drawn: the main frame of window {window:?} has no pass {pass:?} of \
                     its shape"
                ),
            );
        }
        for (dispatch, window, pass) in unrun {
            turn.log(
                Level::Warn,
                format_args!(
                    "dispatch {dispatch} is not run: the main frame of window {window:?} has no compute pass {pass:?} \
                     reading what it reads"
                ),
            );
        }

        Ok(())
    }

    fn bundle_uniforms(
        &mut self,
        create: &CreateUniforms,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let bytes = turn.read(&create.bytes).to_vec();
        let most = turn.open(&mut self.gpu)?.device().limits().max_uniform_buffer_binding_size;
        let size = match uniforms::check(&bytes, most) {
            Ok(size) => size,
            Err(why) => return Ok(Err(BundleRefused::Uniforms(why))),
        };

        let gpu = turn.open(&mut self.gpu)?;
        let buffer = upload(gpu, &bytes, wgpu::BufferUsages::UNIFORM);
        let made = Uniforms { buffer, size };
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.mark_queue_write();
        kept.uniforms.keep(id, maker, made);

        let handle = UniformsId { id };
        execution.uploaded_bytes = execution.uploaded_bytes.saturating_add(bytes.len());
        execution.record_release(BundleOutput::Uniforms(handle), Release::Uniforms(handle));

        Ok(Ok(()))
    }

    fn bundle_storage(
        &mut self,
        create: &CreateStorage,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let bytes = turn.read(&create.bytes).to_vec();
        let most = turn.open(&mut self.gpu)?.device().limits().max_storage_buffer_binding_size;
        let size = match storage::check(bytes.len() as u64, most) {
            Ok(size) => size,
            Err(why) => return Ok(Err(BundleRefused::Storage(why))),
        };

        let gpu = turn.open(&mut self.gpu)?;
        let buffer = upload(gpu, &bytes, STORAGE_USAGE);
        let made = super::resources::Storage { buffer, size };
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.mark_queue_write();
        kept.storage.keep(id, maker, made);

        let handle = StorageId { id };
        execution.uploaded_bytes = execution.uploaded_bytes.saturating_add(bytes.len());
        execution.record_release(BundleOutput::Storage(handle), Release::Storage(handle));

        Ok(Ok(()))
    }

    fn bundle_zeroed_storage(
        &mut self,
        create: CreateZeroedStorage,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let most = turn.open(&mut self.gpu)?.device().limits().max_storage_buffer_binding_size;
        let size = match storage::check(create.bytes, most) {
            Ok(size) => size,
            Err(why) => return Ok(Err(BundleRefused::Storage(why))),
        };

        let gpu = turn.open(&mut self.gpu)?;
        let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: STORAGE_USAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let made = super::resources::Storage { buffer, size };
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.storage.keep(id, maker, made);

        let handle = StorageId { id };
        execution.record_release(BundleOutput::Storage(handle), Release::Storage(handle));

        Ok(Ok(()))
    }

    fn bundle_mesh(
        &mut self,
        create: CreateMesh,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let vertices = turn.read(&create.vertices).to_vec();
        let indices = turn.read(&create.indices).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let counted = match mesh::check(&create.layout, &vertices, &indices, &limits) {
            Ok(counted) => counted,
            Err(why) => return Ok(Err(BundleRefused::Mesh(why))),
        };

        let gpu = turn.open(&mut self.gpu)?;
        let made = Mesh {
            vertices: upload(gpu, &vertices, wgpu::BufferUsages::VERTEX),
            indices: upload(gpu, &indices, wgpu::BufferUsages::INDEX),
            counted,
            layout: create.layout,
        };
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.mark_queue_write();
        kept.meshes.keep(id, maker, made);

        let handle = MeshId { id };
        let uploaded_bytes = vertices.len().saturating_add(indices.len());
        execution.uploaded_bytes = execution.uploaded_bytes.saturating_add(uploaded_bytes);
        execution.record_release(BundleOutput::Mesh(handle), Release::Mesh(handle));

        Ok(Ok(()))
    }

    fn bundle_instances(
        &mut self,
        create: CreateInstances,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let CreateInstances { layout, capacity, records } = create;
        let records = turn.read(&records).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let length = match instances::check(&layout, capacity, &records, &limits) {
            Ok(length) => length,
            Err(why) => return Ok(Err(BundleRefused::Instances(why))),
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
        let held = instances::Held { stride: layout.stride, capacity, length };
        let made = Instances { buffer, held, layout };
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.mark_queue_write();
        kept.instances.keep(id, maker, made);

        let handle = InstancesId { id };
        execution.uploaded_bytes = execution.uploaded_bytes.saturating_add(records.len());
        execution.record_release(BundleOutput::Instances(handle), Release::Instances(handle));

        Ok(Ok(()))
    }

    fn bundle_texture(
        &mut self,
        create: CreateTexture,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let CreateTexture { width, height, format, pixels } = create;
        let pixels = turn.read(&pixels).to_vec();
        let most = turn.open(&mut self.gpu)?.device().limits().max_texture_dimension_2d;
        if let Err(why) = texture::check(width, height, format, &pixels, most) {
            return Ok(Err(BundleRefused::Texture(why)));
        }

        let gpu = turn.open(&mut self.gpu)?;
        let made = uploaded((gpu.device(), gpu.queue()), (width, height), format, &pixels);
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.mark_queue_write();
        kept.textures.keep(id, maker, made);

        let handle = TextureId { id };
        execution.uploaded_bytes = execution.uploaded_bytes.saturating_add(pixels.len());
        execution.record_release(BundleOutput::Texture(handle), Release::Texture(handle));

        Ok(Ok(()))
    }

    fn bundle_texture_3d(
        &mut self,
        create: CreateTexture3d,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let CreateTexture3d { width, height, depth, format, writable, pixels } = create;
        let pixels = turn.read(&pixels).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let most = limits.max_texture_dimension_3d;
        let most_bytes = texture::MAX_TEXTURE_3D_BYTES.min(limits.max_buffer_size);
        if let Err(why) = texture::check_3d((width, height, depth), format, writable, &pixels, (most, most_bytes)) {
            return Ok(Err(BundleRefused::Texture3d(why)));
        }

        let gpu = turn.open(&mut self.gpu)?;
        let made = uploaded_3d((gpu.device(), gpu.queue()), (width, height, depth), format, writable, &pixels);
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        if !pixels.is_empty() {
            kept.mark_queue_write();
        }
        kept.textures_3d.keep(id, maker, made);

        let handle = Texture3dId::new(id);
        if !pixels.is_empty() {
            execution.uploaded_bytes = execution.uploaded_bytes.saturating_add(pixels.len());
        }
        execution.record_release(BundleOutput::Texture3d(handle), Release::Texture3d(handle));

        Ok(Ok(()))
    }

    fn bundle_program(
        &mut self,
        create: &CreateProgram,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let bytes = turn.read(&create.wgsl).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| program::check(create, wgsl, &limits));
        let wgsl = match checked {
            Ok(wgsl) => wgsl,
            Err(why) => return Ok(Err(BundleRefused::Program(why))),
        };

        let picking = turn.open(&mut self.kept)?.picker.layout().clone();
        let gpu = turn.open(&mut self.gpu)?;
        let made = match validated(gpu.device(), || pipeline(gpu, create, &wgsl, &picking)) {
            Ok(made) => made,
            Err(message) => {
                let refused = ProgramRefused::Invalid { message: Str::from_owned(message) };
                return Ok(Err(BundleRefused::Program(refused)));
            }
        };
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.programs.keep(id, maker, made);

        let handle = ProgramId { id };
        execution.compiled_shader = true;
        execution.record_release(BundleOutput::Program(handle), Release::Program(handle));

        Ok(Ok(()))
    }

    fn bundle_effect(
        &mut self,
        create: CreateEffect,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let bytes = turn.read(&create.wgsl).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| effect::check(&create, wgsl, &limits).map(|()| wgsl));
        let wgsl = match checked {
            Ok(wgsl) => wgsl,
            Err(why) => return Ok(Err(BundleRefused::Program(why))),
        };

        let gpu = turn.open(&mut self.gpu)?;
        let made = match validated(gpu.device(), || effect_pipeline(gpu.device(), &create, wgsl)) {
            Ok(made) => made,
            Err(message) => {
                let refused = ProgramRefused::Invalid { message: Str::from_owned(message) };
                return Ok(Err(BundleRefused::Program(refused)));
            }
        };
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.programs.keep(id, maker, made);

        let program_id = ProgramId { id };
        let effect = MadeEffect { program: program_id, reads: create.reads };
        execution.compiled_shader = true;
        execution.record_release(BundleOutput::Effect(effect), Release::Program(program_id));

        Ok(Ok(()))
    }

    fn bundle_compute(
        &mut self,
        create: &CreateCompute,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let bytes = turn.read(&create.wgsl).to_vec();
        let limits = turn.open(&mut self.gpu)?.device().limits();
        let checked = program::source(&bytes).and_then(|wgsl| Ok((wgsl, compute::check(create, wgsl, &limits)?)));
        let (wgsl, checked) = match checked {
            Ok(checked) => checked,
            Err(why) => return Ok(Err(BundleRefused::Program(why))),
        };

        let gpu = turn.open(&mut self.gpu)?;
        let made = match validated(gpu.device(), || compute_pipeline(gpu.device(), create, wgsl, checked)) {
            Ok(made) => made,
            Err(message) => {
                let refused = ProgramRefused::Invalid { message: Str::from_owned(message) };
                return Ok(Err(BundleRefused::Program(refused)));
            }
        };
        let kept = turn.open(&mut self.kept)?;
        let id = kept.ids.next();
        kept.computes.keep(id, maker, made);

        let handle = ComputeId { id };
        execution.compiled_shader = true;
        execution.record_release(BundleOutput::Compute(handle), Release::Compute(handle));

        Ok(Ok(()))
    }

    fn bundle_frame(
        &mut self,
        bundle_frame: BundleFrame,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let create = match resolve_frame(&execution.outputs, bundle_frame) {
            Ok(create) => create,
            Err(why) => return Ok(Err(why)),
        };

        let device = turn.open(&mut self.gpu)?.device().clone();
        let kept = turn.open(&mut self.kept)?;
        let checked = kept.may_make(create.ends, maker).and_then(|()| frame::check(&create, &*kept));
        if let Err(why) = checked {
            return Ok(Err(BundleRefused::Frame(why)));
        }

        let (framed, replaced) = match kept.frame_replacing(&device, create, maker) {
            Ok(made) => made,
            Err(why) => return Ok(Err(BundleRefused::Frame(why))),
        };

        match framed {
            Framed::Made(frame_id) => {
                execution.outputs.push(BundleOutput::Frame(frame_id));
                execution.undo.push(UndoStep::Frame { frame: frame_id, replaced });
            }
            Framed::Texture { frame: frame_id, texture } => {
                execution.outputs.push(BundleOutput::TextureFrame { frame: frame_id, texture });
                execution.undo.push(UndoStep::Frame { frame: frame_id, replaced });
            }
            Framed::Refused(why) => return Ok(Err(BundleRefused::Frame(why))),
        }
        execution.created_frame = true;

        Ok(Ok(()))
    }

    fn bundle_place(
        &mut self,
        bundle_place: BundlePlace,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let place = match resolve_place(&execution.outputs, bundle_place) {
            Ok(place) => place,
            Err(why) => return Ok(Err(why)),
        };

        let device = turn.open(&mut self.gpu)?.device().clone();
        let kept = turn.open(&mut self.kept)?;
        let placed = placement::check(&place, &*kept).and_then(|()| kept.placement(&device, &place));
        let made = match placed {
            Ok(made) => made,
            Err(why) => return Ok(Err(BundleRefused::Place(why))),
        };
        let id = kept.ids.next();
        kept.placements.keep(id, maker, made);
        kept.reorder();

        let handle = PlacementId { id };
        execution.record_release(BundleOutput::Placement(handle), Release::Placement(handle));

        Ok(Ok(()))
    }

    fn bundle_dispatch(
        &mut self,
        bundle_dispatch: BundleDispatch,
        maker: ActorId,
        turn: &mut Turn<'_, Self>,
        execution: &mut Execution,
    ) -> Result<Result<(), BundleRefused>, Fault> {
        let create = match resolve_dispatch(&execution.outputs, bundle_dispatch) {
            Ok(create) => create,
            Err(why) => return Ok(Err(why)),
        };

        let sender = turn.sender();
        let told = match create.runs {
            Runs::UntilReleased => Told::Untold,
            Runs::Once => {
                let Some(cast) = turn.cast::<(DispatchRan,)>(sender) else {
                    return Ok(Err(BundleRefused::Dispatch(DispatchRefused::Untold)));
                };
                Told::Told(cast)
            }
        };

        let device = turn.open(&mut self.gpu)?.device().clone();
        let kept = turn.open(&mut self.kept)?;
        let made = match kept.checked_dispatch(&device, &create, maker) {
            Ok(made) => made,
            Err(why) => return Ok(Err(BundleRefused::Dispatch(why))),
        };
        let id = kept.ids.next();
        kept.dispatches.keep(id, maker, made);
        kept.reorder();
        if let Told::Told(cast) = told {
            self.owed.dispatches.push((id, cast));
        }

        let handle = DispatchId { id };
        execution.record_release(BundleOutput::Dispatch(handle), Release::Dispatch(handle));

        Ok(Ok(()))
    }
}

fn resolve_uniforms(outputs: &[BundleOutput], reference: BundleRef<UniformsId>) -> Result<UniformsId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Uniforms(id)) => Ok(*id),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Uniforms }),
        },
    }
}

fn resolve_storage(outputs: &[BundleOutput], reference: BundleRef<StorageId>) -> Result<StorageId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Storage(id)) => Ok(*id),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Storage }),
        },
    }
}

fn resolve_mesh(outputs: &[BundleOutput], reference: BundleRef<MeshId>) -> Result<MeshId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Mesh(id)) => Ok(*id),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Mesh }),
        },
    }
}

fn resolve_instances(
    outputs: &[BundleOutput],
    reference: BundleRef<InstancesId>,
) -> Result<InstancesId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Instances(id)) => Ok(*id),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Instances }),
        },
    }
}

fn resolve_texture(outputs: &[BundleOutput], reference: BundleRef<TextureId>) -> Result<TextureId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Texture(id) | BundleOutput::TextureFrame { texture: id, .. }) => Ok(*id),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Texture }),
        },
    }
}

fn resolve_texture_3d(
    outputs: &[BundleOutput],
    reference: BundleRef<Texture3dId>,
) -> Result<Texture3dId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Texture3d(id)) => Ok(*id),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Texture3d }),
        },
    }
}

fn resolve_program(outputs: &[BundleOutput], reference: BundleRef<ProgramId>) -> Result<ProgramId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Program(id)) => Ok(*id),
            Some(BundleOutput::Effect(made)) => Ok(made.program()),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Program }),
        },
    }
}

fn resolve_compute(outputs: &[BundleOutput], reference: BundleRef<ComputeId>) -> Result<ComputeId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Compute(id)) => Ok(*id),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Compute }),
        },
    }
}

fn resolve_frame_id(outputs: &[BundleOutput], reference: BundleRef<FrameId>) -> Result<FrameId, BundleRefused> {
    match reference {
        BundleRef::Existing(id) => Ok(id),
        BundleRef::Slot(slot) => match outputs.get(slot as usize) {
            Some(BundleOutput::Frame(id) | BundleOutput::TextureFrame { frame: id, .. }) => Ok(*id),
            _ => Err(BundleRefused::InvalidSlot { slot, expected: SlotKind::Frame }),
        },
    }
}

fn resolve_frame_ref(outputs: &[BundleOutput], reference: BundleFrameRef) -> Result<Frame, BundleRefused> {
    match reference {
        BundleFrameRef::Main(window) => Ok(Frame::Main(window)),
        BundleFrameRef::Texture(id) => {
            let resolved = resolve_frame_id(outputs, id)?;
            Ok(Frame::Texture(resolved))
        }
        BundleFrameRef::Compute(id) => {
            let resolved = resolve_frame_id(outputs, id)?;
            Ok(Frame::Compute(resolved))
        }
    }
}

fn resolve_resource(outputs: &[BundleOutput], resource: BundleResource) -> Result<Resource, BundleRefused> {
    match resource {
        BundleResource::Uniforms(id) => Ok(Resource::Uniforms(resolve_uniforms(outputs, id)?)),
        BundleResource::Storage(id) => Ok(Resource::Storage(resolve_storage(outputs, id)?)),
        BundleResource::Texture(id) => Ok(Resource::Texture(resolve_texture(outputs, id)?)),
        BundleResource::Texture3d(id) => Ok(Resource::Texture3d(resolve_texture_3d(outputs, id)?)),
        BundleResource::Sampler(sampling) => Ok(Resource::Sampler(sampling)),
        BundleResource::ComparisonSampler(sampling) => Ok(Resource::ComparisonSampler(sampling)),
    }
}

fn resolve_binds(outputs: &[BundleOutput], bindings: Vec<BundleBind>) -> Result<Vec<Bind>, BundleRefused> {
    let mut resolved = Vec::with_capacity(bindings.len());
    for bind in bindings {
        let to = resolve_resource(outputs, bind.to)?;
        resolved.push(Bind { group: bind.group, binding: bind.binding, to });
    }

    Ok(resolved)
}

fn resolve_frame(outputs: &[BundleOutput], frame: BundleFrame) -> Result<CreateFrame, BundleRefused> {
    let mut passes = Vec::with_capacity(frame.passes.len());
    for BundlePassSpec { name, label, does, picking } in frame.passes {
        let resolved_does = match does {
            BundleDoes::Draw { into, depth, reads } => Does::Draw { into, depth, reads },
            BundleDoes::Depth { depth, reads } => Does::Depth { depth, reads },
            BundleDoes::Effect { program, reads, into, bindings } => Does::Effect {
                program: resolve_program(outputs, program)?,
                reads,
                into,
                bindings: resolve_binds(outputs, bindings)?,
            },
            BundleDoes::Compute { reads } => Does::Compute { reads },
        };
        passes.push(PassSpec { name, label, does: resolved_does, picking });
    }

    Ok(CreateFrame { ends: frame.ends, targets: frame.targets, passes })
}

fn resolve_place(outputs: &[BundleOutput], place: BundlePlace) -> Result<Place, BundleRefused> {
    let mesh = resolve_mesh(outputs, place.mesh)?;
    let instances = match place.instances {
        BundleDrawn::Count(count) => Drawn::Count(count),
        BundleDrawn::Records(id) => Drawn::Records(resolve_instances(outputs, id)?),
        BundleDrawn::Indirect { storage, at } => Drawn::Indirect { storage: resolve_storage(outputs, storage)?, at },
    };
    let mut joins = Vec::with_capacity(place.joins.len());
    for BundleJoin { frame, pass, program, bindings } in place.joins {
        let resolved_frame = resolve_frame_ref(outputs, frame)?;
        let resolved_program = resolve_program(outputs, program)?;
        let resolved_bindings = resolve_binds(outputs, bindings)?;
        joins.push(Join { frame: resolved_frame, pass, program: resolved_program, bindings: resolved_bindings });
    }

    Ok(Place { mesh, instances, joins })
}

fn resolve_dispatch(outputs: &[BundleOutput], dispatch: BundleDispatch) -> Result<CreateDispatch, BundleRefused> {
    let BundleDispatchTarget { frame, pass, compute, bindings } = dispatch.join;
    let resolved_frame = resolve_frame_ref(outputs, frame)?;
    let resolved_compute = resolve_compute(outputs, compute)?;
    let resolved_bindings = resolve_binds(outputs, bindings)?;
    let size = match dispatch.size {
        BundleInvocations::PerElement(id) => Invocations::PerElement(resolve_storage(outputs, id)?),
        BundleInvocations::Workgroups(grid) => Invocations::Workgroups(grid),
        BundleInvocations::Indirect { storage, at } => {
            Invocations::Indirect { storage: resolve_storage(outputs, storage)?, at }
        }
    };

    Ok(CreateDispatch {
        join: Dispatch { frame: resolved_frame, pass, compute: resolved_compute, bindings: resolved_bindings },
        size,
        runs: dispatch.runs,
    })
}

//! Placements, compute dispatches, draw lists, bind groups, and pass/resource lookup traits.

use super::frames::Main;
use super::groups::{Binds, Entry, Groups};
use super::render::Told;
use super::resources::{Origin, PickingGroup, Stages, TextureKind};
use super::text::PlacedText;
use super::{Kept, Renderer, SamplerKey};
use crate::compute::ComputeId;
use crate::dispatch::{CreateDispatch, DispatchId, DispatchRan, DispatchRefused, Dispatched, Runs};
use crate::host::check::dispatch::{self, Computes, Dispatches, Grid, Use};

use crate::draw_list::DrawList;
use crate::effect::Read;
use crate::frame::{Frame, FrameId};
use crate::host::check::draw_list::{ListRefused, Listables, Listed};
use crate::host::check::placement::{self, Finds, Fits, KeptTexture, Reads, Texture3dInfo};
use crate::host::made::Made;
use crate::inspect::EntryDescriber;
use crate::instances::InstancesId;
use crate::mesh::{MeshId, VertexLayout};
use crate::pass::PassName;
use crate::placement::{
    Bind, Compare, ComparisonSampling, Drawn, Filter, Join, JoinRefused, Place, Placed, PlacementId, PlacementRefused,
    Resource, Sampling, Wrap,
};

use crate::host::check::program;
use crate::program::{Access, BindingKind, ProgramId};

use crate::storage::StorageId;
use crate::texture::{Texture3dId, TextureId};
use crate::uniforms::UniformsId;
use aethereal_actor::{Bytes, Fault, Level, Turn};
use aethereal_data::{ActorId, PathSegment};
use aethereal_window::{Hearer, KeyHearer, KeysEntry, KeysListed, WindowId};
use rustc_hash::FxHashMap;

/// One thing drawn at each frame, holding all it draws with, so a frame builds nothing and releasing what it was made
/// of frees it only once the placement goes (ADR-0023): its mesh and how many it draws, and each pass it joins.
pub(super) struct Placement {
    pub(super) vertices: wgpu::Buffer,
    pub(super) indices: wgpu::Buffer,
    pub(super) index_count: u32,
    pub(super) drawing: Drawing,
    pub(super) joins: Vec<Joined>,
}

/// One pass a placement draws in, with what it draws there with: the program's id, which a pass sets a pipeline anew
/// only when it changes by, its pipeline and what it was made against, the bind
/// groups made for it, from group 1 when the program reads targets of the pass and from group 0 when it reads none,
/// the group its program binds the picking step in, and the textures and storage they bind, by their ids, with the
/// storage the placement reads its counts from.
pub(super) struct Joined {
    pub(super) frame: Frame,
    pub(super) pass: PassName,
    pub(super) fits: Fits,
    pub(super) program: u64,
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) groups: Groups,
    pub(super) picking: PickingGroup,
    pub(super) textures: Vec<u64>,
    pub textures_3d: Vec<u64>,
    pub(super) storage: Vec<u64>,
}

/// One dispatch run in each cycle that draws its frame with it listed, until released or once, holding all it runs
/// with, so a frame builds nothing and releasing what it was made of frees it only once the dispatch goes (ADR-0026):
/// the compute pass it joins, how its compute program reads the targets that pass reads, how long it runs, its compute program's id, which a pass runs dispatches together by,
/// and its pipeline, the bind groups made for it, the workgroups it runs, and the textures and storage it binds or reads
/// its workgroups from, by their ids, the storage with how it is used.
pub(super) struct Dispatching {
    pub(super) frame: Frame,
    pub(super) pass: PassName,
    pub reads: Vec<Read>,
    pub(super) runs: Runs,
    pub(super) compute: u64,
    pub(super) pipeline: wgpu::ComputePipeline,
    pub(super) groups: Groups,
    pub(super) running: Running,
    pub(super) textures: Vec<u64>,
    pub textures_3d: Vec<(u64, Access)>,
    pub(super) storage: Vec<(u64, Access)>,
}

/// How many workgroups a dispatch runs.
pub(super) enum Running {
    /// A grid, fixed when it was made.
    Workgroups([u32; 3]),
    /// As many as the three words of `buffer` from the byte `at` hold at the frame, a storage's buffer kept for it.
    Indirect { buffer: wgpu::Buffer, at: u64 },
}

/// How many instances a placement draws.
pub(super) enum Drawing {
    /// A count, fixed when it was placed.
    Count(u32),
    /// One for each record of the instances `instances`, read from `buffer`.
    Records { instances: u64, buffer: wgpu::Buffer, length: Length },
    /// As the five words of `buffer` from the byte `at` hold at the frame, a storage's buffer kept for it.
    Indirect { buffer: wgpu::Buffer, at: u64 },
}

/// How many records a placement draws from its instances.
#[derive(Clone, Copy)]
pub(super) enum Length {
    /// As many as the instances hold at the frame: they are still kept, and written.
    Live,
    /// As many as they held when they were released: nothing writes them again.
    Last(u32),
}

impl Renderer {
    pub(crate) fn handle_place(&mut self, place: &Place, turn: &mut Turn<'_, Self>) -> Result<Placed, Fault> {
        let device = turn.open(&mut self.gpu)?.device().clone();
        let kept = turn.open(&mut self.kept)?;
        let placed = placement::check(place, &*kept).and_then(|()| kept.placement(&device, place));
        let made = match placed {
            Ok(made) => made,
            Err(why) => return Ok(Placed::Refused(why)),
        };
        let id = self.made(turn, |kept, id, maker| {
            kept.placements.keep(id, maker, made);
            kept.reorder();
        })?;

        Ok(Placed::Made(PlacementId { id }))
    }

    /// A dispatch, checked now and kept until released, or, when it runs once, until a cycle runs it or its frame goes,
    /// its maker kept to tell (ADR-0026).
    pub(crate) fn handle_create_dispatch(
        &mut self,
        create: &CreateDispatch,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Dispatched, Fault> {
        let sender = turn.sender();
        let by = sender.id();
        let told = match create.runs {
            Runs::UntilReleased => Told::Untold,
            Runs::Once => {
                let Some(maker) = turn.cast::<(DispatchRan,)>(sender) else {
                    return Ok(Dispatched::Refused(DispatchRefused::Untold));
                };
                Told::Told(maker)
            }
        };
        let device = turn.open(&mut self.gpu)?.device().clone();
        let kept = turn.open(&mut self.kept)?;
        let made = kept.checked_dispatch(&device, create, by);
        let made = match made {
            Ok(made) => made,
            Err(why) => return Ok(Dispatched::Refused(why)),
        };
        let id = self.made(turn, |kept, id, maker| {
            kept.dispatches.keep(id, maker, made);
            kept.reorder();
        })?;
        if let Told::Told(maker) = told {
            self.owed.dispatches.push((id, maker));
        }

        Ok(Dispatched::Made(DispatchId { id }))
    }

    /// A list of the sender's own placements, the children it calls, each call found one segment beneath the sender,
    /// its hits, and the keys it hears, checked whole and kept in place of its last, or refused and logged, the last
    /// standing (ADR-0031, ADR-0055). The sender is watched from the first list it sends, as from the first thing it
    /// made, so its list goes when it ends.
    pub(crate) fn handle_draw_list(&mut self, list: &DrawList, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sender = turn.sender();
        let hearers = (turn.cast::<Hearer>(sender), turn.cast::<KeyHearer>(sender));
        let sender_path = turn.path_of(sender);
        let describer = turn.cast::<EntryDescriber>(sender);
        let entries: Result<Vec<Listed>, ListRefused> = list
            .entries
            .iter()
            .zip(0..)
            .map(|(entry, at)| {
                let reads =
                    (|child: &PathSegment| turn.child_id(sender, child), |pixels: &Bytes| turn.read(pixels).len());
                let listed = entry.listed(at, hearers, reads);
                listed.map_err(|why| ListRefused { at, why })
            })
            .collect();
        let listed = match entries {
            Ok(entries) => self.kept_for(turn, |kept, by| {
                if let Some(path) = sender_path.clone() {
                    kept.lists.set_meta(by, path, describer);
                }
                let listed = kept.listed(entries, by);
                if listed.is_ok() {
                    kept.mark_dirty();
                }
                listed
            })?,
            Err(why) => Err(why),
        };
        if let Err(why) = listed {
            turn.log(Level::Warn, format_args!("a draw list was refused: {why:?}"));
        }

        Ok(())
    }
}

impl Kept {
    /// The placement `place` asks for, made of what its check found kept, with each join's bind groups made now.
    pub(super) fn placement(&mut self, device: &wgpu::Device, place: &Place) -> Result<Placement, PlacementRefused> {
        self.sampled(device, place.joins.iter().flat_map(|join| &join.bindings));
        let mesh = self.meshes.get(place.mesh.id).ok_or(PlacementRefused::Mesh)?;
        let drawing = match place.instances {
            Drawn::Count(count) => Drawing::Count(count),
            Drawn::Records(instances) => {
                let made = self.instances.get(instances.id).ok_or(PlacementRefused::Instances)?;
                Drawing::Records { instances: instances.id, buffer: made.buffer.clone(), length: Length::Live }
            }
            Drawn::Indirect { storage, at } => {
                let made = self.storage.get(storage.id).ok_or(PlacementRefused::Storage)?;
                Drawing::Indirect { buffer: made.buffer.clone(), at }
            }
        };
        let mut joins = Vec::with_capacity(place.joins.len());
        for (join, at) in place.joins.iter().zip(0..) {
            let joined =
                self.joined(device, join, place.instances).map_err(|why| PlacementRefused::Join { join: at, why })?;
            joins.push(joined);
        }

        Ok(Placement {
            vertices: mesh.vertices.clone(),
            indices: mesh.indices.clone(),
            index_count: mesh.counted.indices,
            drawing,
            joins,
        })
    }

    /// The pass `join` draws in, with its program's pipeline and the bind groups of what it binds, made now, for a
    /// placement drawn as `drawn` says, whose storage it reads its counts from, if any, is read in the pass.
    pub(super) fn joined(&self, device: &wgpu::Device, join: &Join, drawn: Drawn) -> Result<Joined, JoinRefused> {
        let program = self.programs.get(join.program.id).ok_or(JoinRefused::Program)?;
        let Stages::Draws { reads, picking, .. } = &program.stages else {
            return Err(JoinRefused::Program);
        };
        // A program that reads targets binds them in its first group, which the pass binds.
        let first = u32::from(!reads.is_empty());

        Ok(Joined {
            frame: join.frame,
            pass: join.pass,
            fits: Fits { shape: program.shape, reads: reads.clone() },
            program: join.program.id,
            pipeline: program.pipeline.clone(),
            groups: self.bind_groups(device, &program.groups[first as usize..], &join.bindings, first)?,
            picking: *picking,
            textures: textures(&join.bindings),
            textures_3d: textures_3d(&join.bindings),
            storage: join
                .bindings
                .iter()
                .filter_map(|bind| match bind.to {
                    Resource::Storage(storage) => Some(storage.id),
                    Resource::Uniforms(_)
                    | Resource::Texture(_)
                    | Resource::Texture3d(_)
                    | Resource::Sampler(_)
                    | Resource::ComparisonSampler(_) => None,
                })
                .chain(drawn.arguments().map(|storage| storage.id))
                .collect(),
        })
    }

    /// The dispatch `create`, asked for by `by`, checked and made, with its bind groups made now: why it was refused
    /// when its check refuses it (ADR-0026).
    pub(super) fn checked_dispatch(
        &mut self,
        device: &wgpu::Device,
        create: &CreateDispatch,
        by: ActorId,
    ) -> Result<Dispatching, DispatchRefused> {
        dispatch::check(create, by, &*self).and_then(|grid| self.dispatch(device, create, grid))
    }

    /// The dispatch `create` asks for, made of what its check found kept, running the grid `grid`, with its bind groups
    /// made now.
    pub(super) fn dispatch(
        &mut self,
        device: &wgpu::Device,
        create: &CreateDispatch,
        grid: Grid,
    ) -> Result<Dispatching, DispatchRefused> {
        let join = &create.join;
        self.sampled(device, &join.bindings);
        let compute = self.computes.get(join.compute.id).ok_or(DispatchRefused::Compute)?;
        // One that reads targets binds them in its first group, which the pass binds.
        let first = u32::from(!compute.reads.is_empty());
        let groups = self
            .bind_groups(device, &compute.groups[first as usize..], &join.bindings, first)
            .map_err(|why| DispatchRefused::Bindings { why })?;
        let storage = join
            .bindings
            .iter()
            .filter_map(|bind| {
                let Resource::Storage(storage) = bind.to else {
                    return None;
                };
                let access = match program::listed(&compute.bindings, bind.group, bind.binding)? {
                    BindingKind::Storage { access, .. } => access,
                    BindingKind::Uniform { .. }
                    | BindingKind::Texture
                    | BindingKind::DepthTexture
                    | BindingKind::Texture3d
                    | BindingKind::StorageTexture3d { .. }
                    | BindingKind::Sampler
                    | BindingKind::ComparisonSampler => return None,
                };
                Some((storage.id, access))
            })
            .chain(create.size.arguments().map(|storage| (storage.id, Access::Read)))
            .collect();
        let textures_3d = join
            .bindings
            .iter()
            .filter_map(|bind| {
                let Resource::Texture3d(texture) = bind.to else {
                    return None;
                };
                let access = match program::listed(&compute.bindings, bind.group, bind.binding)? {
                    BindingKind::Texture3d => Access::Read,
                    BindingKind::StorageTexture3d { .. } => Access::Write,
                    BindingKind::Uniform { .. }
                    | BindingKind::Storage { .. }
                    | BindingKind::Texture
                    | BindingKind::DepthTexture
                    | BindingKind::Sampler
                    | BindingKind::ComparisonSampler => return None,
                };
                Some((texture.raw(), access))
            })
            .collect();
        let running = match grid {
            Grid::Workgroups(workgroups) => Running::Workgroups(workgroups),
            Grid::Indirect { storage, at } => {
                let made = self.storage.get(storage.id).ok_or(DispatchRefused::Storage)?;
                Running::Indirect { buffer: made.buffer.clone(), at }
            }
        };

        Ok(Dispatching {
            frame: join.frame,
            pass: join.pass,
            reads: compute.reads.clone(),
            runs: create.runs,
            compute: join.compute.id,
            pipeline: compute.pipeline.clone(),
            groups,
            running,
            textures: textures(&join.bindings),
            textures_3d,
            storage,
        })
    }

    /// Makes the sampler of each way `bindings` samples that none has made yet: one sampler for each way, shared by
    /// every placement, dispatch, and effect that samples so.
    pub(super) fn sampled<'a>(&mut self, device: &wgpu::Device, bindings: impl IntoIterator<Item = &'a Bind>) {
        for bind in bindings {
            match bind.to {
                Resource::Sampler(sampling) => {
                    self.samplers.entry(SamplerKey::Filtering(sampling)).or_insert_with(|| sampler(device, sampling));
                }
                Resource::ComparisonSampler(sampling) => {
                    self.samplers
                        .entry(SamplerKey::Comparison(sampling))
                        .or_insert_with(|| comparison_sampler(device, sampling));
                }
                Resource::Uniforms(_) | Resource::Storage(_) | Resource::Texture(_) | Resource::Texture3d(_) => {}
            }
        }
    }

    /// A bind group for each of `layouts`, the first of the group `first`, binding what `bindings` names in it, kept
    /// with what each binds so a texture made again is bound again.
    pub(super) fn bind_groups(
        &self,
        device: &wgpu::Device,
        layouts: &[wgpu::BindGroupLayout],
        bindings: &[Bind],
        first: u32,
    ) -> Result<Groups, JoinRefused> {
        let mut entries = Vec::with_capacity(bindings.len());
        for group in (first..).take(layouts.len()) {
            for bind in bindings.iter().filter(|bind| bind.group == group) {
                let missing = JoinRefused::Missing { group, binding: bind.binding };
                let holds = match bind.to {
                    Resource::Uniforms(uniforms) => {
                        Binds::Buffer(self.uniforms.get(uniforms.id).ok_or(missing)?.buffer.clone())
                    }
                    Resource::Storage(storage) => {
                        Binds::Buffer(self.storage.get(storage.id).ok_or(missing)?.buffer.clone())
                    }
                    Resource::Texture(texture) => {
                        let view = self.textures.get(texture.id).ok_or(missing)?.view.clone();
                        Binds::Texture { texture: texture.id, view }
                    }
                    Resource::Texture3d(texture) => {
                        let view = self.textures_3d.get(texture.raw()).ok_or(missing)?.view.clone();
                        Binds::Texture3d(view)
                    }
                    Resource::Sampler(sampling) => {
                        let key = SamplerKey::Filtering(sampling);
                        Binds::Sampler(self.samplers.get(&key).ok_or(missing)?.clone())
                    }
                    Resource::ComparisonSampler(sampling) => {
                        let key = SamplerKey::Comparison(sampling);
                        Binds::Sampler(self.samplers.get(&key).ok_or(missing)?.clone())
                    }
                };
                entries.push(Entry { group, binding: bind.binding, holds });
            }
        }

        Ok(Groups::new(device, layouts.to_vec(), first, entries))
    }

    /// Checks `list`, sent by `by`, whole, and keeps it in place of `by`'s last list: refused as [`Lists::check`]
    /// refuses it.
    pub(super) fn listed(&mut self, list: Vec<Listed>, by: ActorId) -> Result<(), ListRefused> {
        let listable = Listable { meshes: &self.placements, texts: self.text.placed(), dispatches: &self.dispatches };

        self.lists.check(list, by, &listable)
    }

    /// The roots the walk of the lists for `frame` begins from: the program's root list for a window's main frame, and
    /// the frame's maker for one that ends on a texture, whose list is that frame's root list (ADR-0055).
    pub(super) fn roots(&self, frame: Frame) -> Vec<ActorId> {
        match frame {
            Frame::Main(_) => self.lists.roots().to_vec(),
            Frame::Texture(id) | Frame::Compute(id) => self.frames.maker(id.id).into_iter().collect(),
        }
    }

    /// The `Keys` entries the walk of `window`'s main frame holds, the last called first, as its actor sends each key
    /// through them (ADR-0055).
    pub(super) fn keys_of(&self, window: WindowId) -> Vec<KeysEntry> {
        let frame = Frame::Main(window);
        let mut keys: Vec<KeysEntry> = self
            .lists
            .walk(self.roots(frame))
            .filter_map(|walking| match walking.entry {
                Listed::Keys { frame: declared, entry } if *declared == frame => Some(entry.clone()),
                Listed::Keys { .. }
                | Listed::Draw { .. }
                | Listed::Run(_)
                | Listed::Call { .. }
                | Listed::Hit { .. }
                | Listed::Shift { .. }
                | Listed::Unshift => None,
            })
            .collect();
        keys.reverse();

        keys
    }

    /// The `Keys` entries of each of `windows`, those a `Render` draws, whose walk holds others than its actor was last
    /// sent: kept as sent, each beside its window, to be sent to its actor.
    pub(super) fn relisted(&mut self, windows: impl IntoIterator<Item = WindowId>) -> Vec<(WindowId, KeysListed)> {
        let mut relisted = Vec::new();
        for window in windows {
            let keys = self.keys_of(window);
            let Some(windowed) = self.windows.iter_mut().find(|windowed| windowed.window == window) else {
                continue;
            };
            let changed = windowed.keys != keys;
            if changed {
                windowed.keys.clone_from(&keys);
                relisted.push((window, KeysListed { entries: keys }));
            }
        }

        relisted
    }

    /// Who owns the main frame of `window`: the maker of the frame that is it, none while it is the renderer's own or
    /// the renderer does not draw to the window.
    pub(super) fn owner(&self, window: WindowId) -> Option<ActorId> {
        let Main::Made(id) = self.windowed(window)?.main else {
            return None;
        };

        self.frames.maker(id)
    }
}

impl Joined {
    /// Whether it draws in the pass `pass` of `frame`, whose programs are made against `fits`: the pass it joined, of
    /// the shape it was made against, reading what it was made to read.
    pub(super) fn draws_in(&self, frame: Frame, pass: PassName, fits: &Fits) -> bool {
        self.joins(frame, pass) && self.fits == *fits
    }

    /// Whether it is the join of the pass `pass` of `frame`, whatever that pass is made against now.
    pub(super) fn joins(&self, frame: Frame, pass: PassName) -> bool {
        self.frame == frame && self.pass == pass
    }
}

/// What a list's check finds: the placements of meshes and of texts, under one count of ids, and the dispatches, those
/// What a list's check finds: the placements of meshes and of texts, under one count of ids, and the dispatches, those
/// that run until released and those that run once alike.
struct Listable<'a> {
    meshes: &'a Made<Placement>,
    texts: &'a Made<PlacedText>,
    dispatches: &'a Made<Dispatching>,
}

impl Listables for Listable<'_> {
    fn placement_maker(&self, placement: u64) -> Option<ActorId> {
        self.meshes.maker(placement).or_else(|| self.texts.maker(placement))
    }

    fn dispatch_maker(&self, dispatch: u64) -> Option<ActorId> {
        self.dispatches.maker(dispatch)
    }
}

impl Dispatching {
    /// Whether it runs in the compute pass `pass` of `frame`, which reads targets as `reads` says: the pass it joined,
    /// reading what its compute program was made to read.
    pub(super) fn runs_in(&self, frame: Frame, pass: PassName, reads: &[Read]) -> bool {
        self.frame == frame && self.pass == pass && self.reads == reads
    }
}

impl Finds for Kept {
    fn pass(&self, frame: Frame, pass: PassName) -> Result<Fits, JoinRefused> {
        let walk = match frame {
            Frame::Main(window) => self.main(window).ok_or(JoinRefused::Frame)?,
            Frame::Texture(id) => {
                self.frames.get(id.id).filter(|walk| walk.texture().is_some()).ok_or(JoinRefused::Frame)?
            }
            Frame::Compute(id) => self.frames.get(id.id).filter(|walk| walk.is_compute()).ok_or(JoinRefused::Frame)?,
        };

        walk.fits(pass).ok_or(JoinRefused::Pass)
    }

    fn drawn_by(&self, texture: TextureId) -> Option<u64> {
        let Origin::Frame(frame) = self.textures.get(texture.id)?.origin else {
            return None;
        };

        self.frames.get(frame).map(|_| frame)
    }

    fn reads(&self) -> Vec<(u64, u64)> {
        let joined = self
            .placements
            .values()
            .flat_map(|placement| &placement.joins)
            .map(|join| (join.frame, join.textures.as_slice()));
        let dispatched = self.dispatches.iter().map(|(_, dispatch)| (dispatch.frame, dispatch.textures.as_slice()));
        let bound = self
            .frames
            .iter()
            .filter(|(_, walk)| walk.texture().is_some())
            .map(|(frame, walk)| (Frame::Texture(FrameId { id: frame }), walk.binds()));
        let textures = joined
            .chain(dispatched)
            .chain(bound)
            .filter_map(|(frame, textures)| frame.offscreen_id().map(|id| (id, textures)))
            .flat_map(|(frame, textures)| textures.iter().map(move |texture| (frame, *texture)))
            .filter_map(|(frame, texture)| Some((frame, self.drawn_by(TextureId { id: texture })?)));
        // Only a use in an offscreen frame makes a pair, and only a read with a write: each storage's readers and
        // writers there are paired, not every use with every other, which a storage bound by every placement of a
        // window's frame would make millions of.
        let mut uses: FxHashMap<u64, (Vec<Use>, Vec<Use>)> = FxHashMap::default();
        for (resource, used) in
            self.storage_uses().chain(self.texture_3d_uses()).filter(|(_, used)| used.frame.offscreen_id().is_some())
        {
            let (readers, writers) = uses.entry(resource).or_default();
            match used.access {
                Access::Read => readers.push(used),
                Access::Write => writers.push(used),
            }
        }
        let stored = uses.into_values().flat_map(|(readers, writers)| {
            readers
                .iter()
                .flat_map(|reader| writers.iter().filter_map(|writer| reader.reads_from(*writer)))
                .collect::<Vec<_>>()
        });
        let mut reads: Vec<(u64, u64)> = textures.chain(stored).collect();
        reads.sort_unstable();
        reads.dedup();

        reads
    }

    fn uses(&self, storage: StorageId) -> Vec<Use> {
        self.storage_uses().filter(|(used, _)| *used == storage.id).map(|(_, used)| used).collect()
    }

    fn texture_3d_uses(&self, texture: Texture3dId) -> Vec<Use> {
        self.texture_3d_uses().filter(|(used, _)| *used == texture.raw()).map(|(_, used)| used).collect()
    }

    fn program(&self, id: ProgramId) -> Option<Reads<'_>> {
        let program = self.programs.get(id.id)?;
        let Stages::Draws { layout, instances, reads, .. } = &program.stages else {
            return None;
        };

        Some(Reads { layout, instances, bindings: &program.bindings, targets: reads, shape: program.shape })
    }

    fn mesh(&self, id: MeshId) -> Option<&VertexLayout> {
        self.meshes.get(id.id).map(|mesh| &mesh.layout)
    }

    fn instances(&self, id: InstancesId) -> Option<&VertexLayout> {
        self.instances.get(id.id).map(|instances| &instances.layout)
    }

    fn uniforms(&self, id: UniformsId) -> Option<u32> {
        self.uniforms.get(id.id).map(|uniforms| uniforms.size)
    }

    fn storage(&self, id: StorageId) -> Option<u64> {
        self.storage.get(id.id).map(|storage| storage.size)
    }

    fn texture(&self, id: TextureId) -> Option<KeptTexture> {
        self.textures.get(id.id).map(|texture| match texture.kind {
            TextureKind::Colour(_) => KeptTexture::Colour,
            TextureKind::Depth(_) => KeptTexture::Depth,
        })
    }

    fn texture_3d(&self, id: Texture3dId) -> Option<Texture3dInfo> {
        self.textures_3d
            .get(id.raw())
            .map(|texture| Texture3dInfo { format: texture.format, writable: texture.writable })
    }
}

impl Kept {
    /// Each use of storage by what is kept, beside the storage's id: each placement's join that binds it, each effect
    /// of a frame, and each dispatch, in no order.
    pub(super) fn storage_uses(&self) -> impl Iterator<Item = (u64, Use)> {
        let joined = self.placements.values().flat_map(|placement| &placement.joins).flat_map(|join| {
            let used = Use { frame: join.frame, pass: join.pass, access: Access::Read };
            join.storage.iter().map(move |storage| (*storage, used))
        });
        let bound = self.frames.iter().flat_map(|(id, walk)| {
            let frame = walk.frame(id);
            walk.stored()
                .iter()
                .map(move |(pass, storage)| (*storage, Use { frame, pass: *pass, access: Access::Read }))
        });
        let dispatched = self.dispatches.iter().flat_map(|(_, dispatch)| {
            dispatch.storage.iter().map(|(storage, access)| {
                (*storage, Use { frame: dispatch.frame, pass: dispatch.pass, access: *access })
            })
        });

        joined.chain(bound).chain(dispatched)
    }

    /// Each use of a 3D texture by what is kept, beside the texture's id: each placement's join that binds it, each
    /// effect of a frame, and each dispatch, in no order.
    pub fn texture_3d_uses(&self) -> impl Iterator<Item = (u64, Use)> {
        let joined = self.placements.values().flat_map(|placement| &placement.joins).flat_map(|join| {
            let used = Use { frame: join.frame, pass: join.pass, access: Access::Read };
            join.textures_3d.iter().map(move |texture| (*texture, used))
        });
        let bound = self.frames.iter().flat_map(|(id, walk)| {
            let frame = walk.frame(id);
            walk.textures_3d()
                .iter()
                .map(move |(pass, texture)| (*texture, Use { frame, pass: *pass, access: Access::Read }))
        });
        let dispatched = self.dispatches.iter().flat_map(|(_, dispatch)| {
            dispatch.textures_3d.iter().map(|(texture, access)| {
                (*texture, Use { frame: dispatch.frame, pass: dispatch.pass, access: *access })
            })
        });

        joined.chain(bound).chain(dispatched)
    }
}

/// What a dispatch's check finds of what is kept, beside what a placement's does.
impl Dispatches for Kept {
    fn computes(&self, frame: Frame, pass: PassName) -> Result<&[Read], DispatchRefused> {
        let walk = match frame {
            Frame::Main(window) => self.main(window).ok_or(DispatchRefused::Frame)?,
            Frame::Texture(id) => {
                self.frames.get(id.id).filter(|walk| walk.texture().is_some()).ok_or(DispatchRefused::Frame)?
            }
            Frame::Compute(id) => {
                self.frames.get(id.id).filter(|walk| walk.is_compute()).ok_or(DispatchRefused::Frame)?
            }
        };

        walk.computes(pass).ok_or(DispatchRefused::Pass)
    }

    fn compute(&self, id: ComputeId) -> Option<Computes<'_>> {
        let compute = self.computes.get(id.id)?;

        Some(Computes {
            bindings: &compute.bindings,
            targets: &compute.reads,
            workgroup: compute.workgroup,
            arrays: &compute.arrays,
        })
    }

    fn maker(&self, id: StorageId) -> Option<ActorId> {
        self.storage.maker(id.id)
    }

    fn texture_3d_maker(&self, id: Texture3dId) -> Option<ActorId> {
        self.textures_3d.maker(id.raw())
    }

    fn most_workgroups(&self) -> u32 {
        self.most_workgroups
    }
}

/// The textures `bindings` binds, by their ids.
pub(super) fn textures(bindings: &[Bind]) -> Vec<u64> {
    bindings
        .iter()
        .filter_map(|bind| match bind.to {
            Resource::Texture(texture) => Some(texture.id),
            Resource::Uniforms(_)
            | Resource::Storage(_)
            | Resource::Texture3d(_)
            | Resource::Sampler(_)
            | Resource::ComparisonSampler(_) => None,
        })
        .collect()
}

/// The 3D textures `bindings` binds, by their ids.
pub fn textures_3d(bindings: &[Bind]) -> Vec<u64> {
    bindings
        .iter()
        .filter_map(|bind| match bind.to {
            Resource::Texture3d(texture) => Some(texture.raw()),
            Resource::Uniforms(_)
            | Resource::Storage(_)
            | Resource::Texture(_)
            | Resource::Sampler(_)
            | Resource::ComparisonSampler(_) => None,
        })
        .collect()
}

/// A sampler that reads as `sampling` says.
pub(super) fn sampler(device: &wgpu::Device, sampling: Sampling) -> wgpu::Sampler {
    let filter = match sampling.filter {
        Filter::Linear => wgpu::FilterMode::Linear,
        Filter::Nearest => wgpu::FilterMode::Nearest,
    };
    let address = match sampling.wrap {
        Wrap::Clamp => wgpu::AddressMode::ClampToEdge,
        Wrap::Repeat => wgpu::AddressMode::Repeat,
    };

    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: filter,
        min_filter: filter,
        ..Default::default()
    })
}

/// A hardware comparison sampler for depth textures (such as 2x2 PCF shadow maps).
pub fn comparison_sampler(device: &wgpu::Device, sampling: ComparisonSampling) -> wgpu::Sampler {
    let filter = match sampling.filter {
        Filter::Linear => wgpu::FilterMode::Linear,
        Filter::Nearest => wgpu::FilterMode::Nearest,
    };
    let address = match sampling.wrap {
        Wrap::Clamp => wgpu::AddressMode::ClampToEdge,
        Wrap::Repeat => wgpu::AddressMode::Repeat,
    };
    let compare = match sampling.compare {
        Compare::Less => wgpu::CompareFunction::Less,
        Compare::LessEqual => wgpu::CompareFunction::LessEqual,
        Compare::Greater => wgpu::CompareFunction::Greater,
        Compare::GreaterEqual => wgpu::CompareFunction::GreaterEqual,
    };

    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: filter,
        min_filter: filter,
        compare: Some(compare),
        ..Default::default()
    })
}

//! The renderer: the root that owns the GPU, makes what actors ask it for, and draws each frame (ADR-0021).

mod frames;
mod groups;
mod picking;
mod pipelines;
mod placing;
mod readback;
mod render;
mod resources;
// The tests draw on a device that draws nothing, which only a native build has.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod text;
mod walk;
mod watching;

use crate::Gpu;
use crate::compute::{ComputeId, Computed, CreateCompute};
use crate::dispatch::{CreateDispatch, DispatchId, Dispatched};
use crate::draw_list::{DrawList, Lists};
use crate::effect::{CreateEffect, Effected};
use crate::frame::{CreateFrame, FrameId, Framed, ShapeOf, Shaped};
use crate::instances::{CreateInstances, Instanced, InstancesId, WriteInstances};
use crate::made::{Ids, Made, Makers, Weighed, Weighs};
use crate::mapping::{Mapped, Mapping};
use crate::mesh::{CreateMesh, MeshId, Meshed};
use crate::placement::{Place, Placed, PlacementId, Sampling};
use crate::program::{CreateProgram, ProgramId, Programmed};
use crate::readback::{Pixels, ReadBack, ReadFrameTarget, ReadStorage, StorageContents, TargetPixels};
use crate::stats::{
    DescribeGpu, GpuDescribed, GpuMemory, GpuTimes, SubscribeFrameStats, SubscribeGpuTimes, UnsubscribeFrameStats,
    UnsubscribeGpuTimes,
};
use crate::storage::{self, CreateStorage, CreateZeroedStorage, StorageId, Stored, WriteStorage};
use crate::surface::{Front, Present, Surfaced, WindowFormat};
use crate::text::faces::Faces;
use crate::text::generate::{Generating, GlyphsGenerated};
use crate::text::{
    CreateFont, CreateText, FontId, FontMade, FontMetrics, MoveText, PlaceText, ReadMetrics, TextId, TextMade,
    TextPlaced, WriteText,
};
use crate::texture::{CreateTexture, TextureId, Textured};
use crate::timing::{TimeFrame, Timed};
use crate::uniforms::{CreateUniforms, Uniformed, UniformsId, WriteUniforms};
use aethereal_actor::{
    Answered, Beginning, Controller, Ended, Fault, Given, Handle, Level, Render, Reply, Resource, Source, Subscribers,
    Turn, actor, path, protocol,
};
use aethereal_data::{ActorId, Bound, Plain};
use aethereal_window::{Probed, SubscribeProbes, Window, WindowId};
use picking::Picker;
use std::collections::HashMap;
use text::Texts;
use walk::Walk;
use watching::Watch;

/// The renderer, the one actor that touches the GPU. Actors ask it through [`Rendering`].
#[derive(Bound)]
#[kind(name = "aether.render")]
pub struct Renderer {
    gpu: Handle<Gpu>,
    kept: Handle<Kept>,
    front: Handle<Front>,
    presenting: Handle<Controller<Present>>,
    mapping: Handle<Controller<Mapping>>,
    /// Held so the chassis's word of what it mapped is brought here; nothing opens it.
    mapped: Handle<Source<Mapped>>,
    /// Held so the chassis's word of each window it opened or closed while the program runs is brought here; nothing
    /// opens it.
    surfaced: Handle<Source<Surfaced>>,
    owed: Owed,
    /// Who is sent each frame's statistics, and what is counted for them meanwhile (ADR-0053).
    watch: Watch,
    /// Who is sent the GPU's time over each frame's passes (ADR-0053).
    timed: Subscribers<(GpuTimes,)>,
}

use frames::{Last, Windowed, walk_in};
#[cfg(test)]
use frames::{Main, effectless};
#[cfg(test)]
use pipelines::STORAGE_USAGE;
use pipelines::read_layout;
use placing::{Dispatching, Placement};
use readback::{Owed, Reading};
#[cfg(test)]
use readback::{copy_frame, copy_texture, mapped_bytes};
#[cfg(test)]
use render::{Drawable, Issued, MOST_TIMED_PASSES, SPARE_STAMP_READS};
use render::{StampPool, log_held};
use resources::{Compute, Instances, Mesh, Origin, Program, Storage, Texture, Uniforms};

/// What the renderer is made from: the GPU the chassis opened; the front the chassis hands it each window's frame
/// through, with a slot for each window's surface it keeps ([`WindowSurface::new`](crate::surface::WindowSurface::new)),
/// and the controller it asks the chassis to present each window's frame it drew through; each window it draws to,
/// with the format of the window's surface, in the order the chassis opened them; the controller it asks the chassis
/// to map what it reads back through, and the source the chassis brings word of each through; the source the
/// chassis brings word of each window it opens or closes while the program runs through (ADR-0019, ADR-0021,
/// ADR-0027); and the program's root list, the id of each root whose list each window's main frame is walked from, in
/// draw order, as its setup reads it (ADR-0055).
#[derive(Bound)]
#[kind(name = "aether.render.config")]
pub struct RendererConfig {
    pub gpu: Given<Gpu>,
    pub front: Given<Front>,
    pub presenting: Given<Controller<Present>>,
    pub windows: Vec<WindowFormat>,
    pub mapping: Given<Controller<Mapping>>,
    pub mapped: Given<Source<Mapped>>,
    pub surfaced: Given<Source<Surfaced>>,
    pub roots: Vec<ActorId>,
}

/// What an actor asks the renderer: to make a mesh, a texture, a program, a compute program, an effect, instances,
/// uniforms, storage, or a frame, to write instances, uniforms, or storage it made, to place what is drawn or dispatch
/// what is computed, until released or once, to list what it draws in order, the shape of a pass it joins,
/// to release what it made, to read back what it draws or storage, to time what it draws, to make a font or read its
/// metrics, to make, write, place, or move a text (ADR-0052), or to be sent each frame's statistics or the
/// GPU's time over its passes, or told the adapter it draws on (ADR-0053).
#[protocol(CreateMesh(answers = Meshed), CreateTexture(answers = Textured), CreateProgram(answers = Programmed), CreateCompute(answers = Computed), CreateInstances(answers = Instanced), WriteInstances, CreateUniforms(answers = Uniformed), WriteUniforms, CreateStorage(answers = Stored), CreateZeroedStorage(answers = Stored), WriteStorage, Place(answers = Placed), CreateDispatch(answers = Dispatched), DrawList, ShapeOf(answers = Shaped), CreateEffect(answers = Effected), CreateFrame(answers = Framed), Release, ReadBack(answers = Pixels), ReadStorage(answers = StorageContents), TimeFrame(answers = Timed), CreateFont(answers = FontMade), ReadMetrics(answers = FontMetrics), CreateText(answers = TextMade), WriteText, PlaceText(answers = TextPlaced), MoveText, SubscribeFrameStats, UnsubscribeFrameStats, SubscribeGpuTimes, UnsubscribeGpuTimes, DescribeGpu(answers = GpuDescribed))]
pub struct Rendering;

/// Releases what the renderer made before its maker ends. Only its maker may; what another asks is logged and left.
/// A text released takes its placements with it, whoever made them (ADR-0052).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.release")]
pub enum Release {
    Mesh(MeshId),
    Texture(TextureId),
    Program(ProgramId),
    Compute(ComputeId),
    Instances(InstancesId),
    Uniforms(UniformsId),
    Storage(StorageId),
    Placement(PlacementId),
    Dispatch(DispatchId),
    Frame(FrameId),
    Font(FontId),
    Text(TextId),
}

/// What the renderer has made, and who made each, with the samplers its placements, dispatches, and effects share, the
/// lists each actor drew its placements in a pass by, the frames that end on textures in the order they run, `order`,
/// the longest side of a texture and the most workgroups along one dimension the GPU makes and dispatches, each window
/// it draws to, in the order its chassis opened them, with the GPU memory they hold, `windows_memory`, and its fonts,
/// texts, and texts placed, with their atlas. What holds GPU memory is weighed as it is made, made again, and released
/// (ADR-0053).
struct Kept {
    ids: Ids,
    makers: Makers,
    meshes: Weighed<Mesh>,
    textures: Weighed<Texture>,
    programs: Made<Program>,
    computes: Made<Compute>,
    instances: Weighed<Instances>,
    uniforms: Weighed<Uniforms>,
    storage: Weighed<Storage>,
    placements: Made<Placement>,
    dispatches: Made<Dispatching>,
    lists: Lists,
    reads: HashMap<u64, Reading>,
    samplers: HashMap<Sampling, wgpu::Sampler>,
    frames: Weighed<Walk>,
    order: Vec<u64>,
    /// The dispatches not run: each writes a storage another writes in a frame it is in no order with.
    held: Vec<u64>,
    longest: u32,
    most_workgroups: u32,
    windows: Vec<Windowed>,
    /// The GPU memory of each window's own main frame's targets and the copy of its last frame, counted as each window
    /// is opened, fitted, drawn, and closed.
    windows_memory: GpuMemory,
    text: Texts,
    picker: Picker,
    stamps: StampPool,
}

impl Resource for Kept {}

#[actor(depends(Window))]
impl Renderer {
    fn begin(config: RendererConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        // The renderer's own fonts, their metrics put once, as blobs kept for the renderer's life (ADR-0052).
        let faces = match Faces::new(|bytes| turn.put(bytes)) {
            Ok(faces) => faces,
            Err(why) => return Err(Fault::new(&why)?),
        };
        let mut gpu = turn.take(config.gpu)?;
        let front = turn.take(config.front)?;
        let presenting = turn.take(config.presenting)?;
        let mapping = turn.take(config.mapping)?;
        let mapped = turn.take(config.mapped)?;
        let surfaced = turn.take(config.surfaced)?;
        let opened = turn.open(&mut gpu)?;
        let mut windows = Vec::with_capacity(config.windows.len());
        for WindowFormat { window, format } in config.windows {
            match Windowed::new(opened.device(), window, format) {
                Ok(windowed) => windows.push(windowed),
                Err(why) => return Err(Fault::new(&why)?),
            }
        }
        let probed: Vec<WindowId> = windows.iter().map(|windowed| windowed.window).collect();
        // Made before it is kept, as keeping it ends the borrow of the GPU opened.
        let kept = Kept::new(opened.device(), windows, config.roots, faces);
        let kept = turn.keep(kept)?;
        turn.subscribe::<Render>();
        for window in probed {
            turn.to(path::<Window>(window)).send(&SubscribeProbes)?;
        }

        let owed = Owed {
            texts: Vec::new(),
            frames: Vec::new(),
            timings: Vec::new(),
            reading: Vec::new(),
            targets: Vec::new(),
            storing: Vec::new(),
            timing: Vec::new(),
            dispatches: Vec::new(),
        };

        Ok(Self {
            gpu,
            kept,
            front,
            presenting,
            mapping,
            mapped,
            surfaced,
            owed,
            watch: Watch::Unwatched,
            timed: Subscribers::new(),
        })
    }

    #[on]
    fn render(&mut self, render: Render, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_render(&render, turn)
    }

    #[request]
    fn create_mesh(&mut self, create: CreateMesh, turn: &mut Turn<'_, Self>) -> Result<Meshed, Fault> {
        self.handle_create_mesh(create, turn)
    }

    #[request]
    fn create_texture(&mut self, create: CreateTexture, turn: &mut Turn<'_, Self>) -> Result<Textured, Fault> {
        self.handle_create_texture(create, turn)
    }

    #[request]
    fn create_program(&mut self, create: CreateProgram, turn: &mut Turn<'_, Self>) -> Result<Programmed, Fault> {
        self.handle_create_program(&create, turn)
    }

    #[request]
    fn create_compute(&mut self, create: CreateCompute, turn: &mut Turn<'_, Self>) -> Result<Computed, Fault> {
        self.handle_create_compute(&create, turn)
    }

    #[request]
    fn create_instances(&mut self, create: CreateInstances, turn: &mut Turn<'_, Self>) -> Result<Instanced, Fault> {
        self.handle_create_instances(create, turn)
    }

    #[tell]
    fn write_instances(&mut self, write: WriteInstances, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_write_instances(&write, turn)
    }

    #[request]
    fn create_uniforms(&mut self, create: CreateUniforms, turn: &mut Turn<'_, Self>) -> Result<Uniformed, Fault> {
        self.handle_create_uniforms(&create, turn)
    }

    #[tell]
    fn write_uniforms(&mut self, write: WriteUniforms, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_write_uniforms(&write, turn)
    }

    #[request]
    fn create_storage(&mut self, create: CreateStorage, turn: &mut Turn<'_, Self>) -> Result<Stored, Fault> {
        self.handle_create_storage(&create, turn)
    }

    #[request]
    fn create_zeroed_storage(
        &mut self,
        create: CreateZeroedStorage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Stored, Fault> {
        self.handle_create_zeroed_storage(create, turn)
    }

    #[tell]
    fn write_storage(&mut self, write: WriteStorage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_write_storage(&write, turn)
    }

    #[request]
    fn place(&mut self, place: Place, turn: &mut Turn<'_, Self>) -> Result<Placed, Fault> {
        self.handle_place(&place, turn)
    }

    #[request]
    fn create_dispatch(&mut self, create: CreateDispatch, turn: &mut Turn<'_, Self>) -> Result<Dispatched, Fault> {
        self.handle_create_dispatch(&create, turn)
    }

    #[tell]
    fn draw_list(&mut self, list: DrawList, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_draw_list(&list, turn)
    }

    #[request]
    fn shape_of(&mut self, of: ShapeOf, turn: &mut Turn<'_, Self>) -> Result<Shaped, Fault> {
        self.handle_shape_of(of, turn)
    }

    #[request]
    fn create_effect(&mut self, create: CreateEffect, turn: &mut Turn<'_, Self>) -> Result<Effected, Fault> {
        self.handle_create_effect(create, turn)
    }

    #[request]
    fn create_frame(&mut self, create: CreateFrame, turn: &mut Turn<'_, Self>) -> Result<Framed, Fault> {
        self.handle_create_frame(create, turn)
    }

    #[tell]
    fn release(&mut self, release: Release, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_release(release, turn)
    }

    #[request]
    fn read_back(&mut self, read: ReadBack, turn: &mut Turn<'_, Self>) -> Result<Reply<Pixels>, Fault> {
        self.handle_read_back(read, turn)
    }

    #[request]
    fn read_frame_target(
        &mut self,
        read: ReadFrameTarget,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<TargetPixels>, Fault> {
        self.handle_read_frame_target(read, turn)
    }

    #[request]
    fn read_storage(&mut self, read: ReadStorage, turn: &mut Turn<'_, Self>) -> Result<Reply<StorageContents>, Fault> {
        self.handle_read_storage(read, turn)
    }

    #[request]
    fn time_frame(&mut self, time: TimeFrame, turn: &mut Turn<'_, Self>) -> Result<Reply<Timed>, Fault> {
        self.handle_time_frame(time, turn)
    }

    #[tell]
    fn mapped(&mut self, mapped: Mapped, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_mapped(mapped, turn)
    }

    #[tell]
    fn surfaced(&mut self, surfaced: Surfaced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_surfaced(surfaced, turn)
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.watch.ended(&ended);
        self.timed.ended(&ended);
        let maker = ended.actor().id();
        let kept = turn.open(&mut self.kept)?;
        let watched = kept.makers.ended(maker);
        if !watched {
            return Ok(());
        }
        let held = kept.ended(maker);
        log_held(turn, &held);
        // What the ended actor made to run once went with all it made, and no one is left to tell.
        self.untell_gone(turn)?;

        self.tell_unjoined(turn)
    }

    #[request]
    fn create_font(&mut self, create: CreateFont, turn: &mut Turn<'_, Self>) -> Result<FontMade, Fault> {
        self.handle_create_font(create, turn)
    }

    #[request]
    fn read_metrics(&mut self, read: ReadMetrics, turn: &mut Turn<'_, Self>) -> Result<FontMetrics, Fault> {
        self.handle_read_metrics(read, turn)
    }

    #[request]
    fn create_text(&mut self, create: CreateText, turn: &mut Turn<'_, Self>) -> Result<Reply<TextMade>, Fault> {
        self.handle_create_text(create, turn)
    }

    #[tell]
    fn write_text(&mut self, write: WriteText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_write_text(&write, turn)
    }

    #[request]
    fn place_text(&mut self, place: PlaceText, turn: &mut Turn<'_, Self>) -> Result<TextPlaced, Fault> {
        self.handle_place_text(&place, turn)
    }

    #[tell]
    fn move_text(&mut self, moved: MoveText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_move_text(moved, turn)
    }

    #[answer]
    fn glyphs_generated(
        &mut self,
        mail: (Answered<GlyphsGenerated>, Generating),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_glyphs_generated(mail, turn)
    }

    #[tell]
    fn subscribe_frame_stats(&mut self, mail: SubscribeFrameStats, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_subscribe_frame_stats(mail, turn)
    }

    #[tell]
    fn unsubscribe_frame_stats(&mut self, mail: UnsubscribeFrameStats, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_unsubscribe_frame_stats(mail, turn)
    }

    #[tell]
    fn subscribe_gpu_times(&mut self, mail: SubscribeGpuTimes, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_subscribe_gpu_times(mail, turn)
    }

    #[tell]
    fn unsubscribe_gpu_times(&mut self, mail: UnsubscribeGpuTimes, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_unsubscribe_gpu_times(mail, turn)
    }

    #[request]
    fn describe_gpu(&mut self, mail: DescribeGpu, turn: &mut Turn<'_, Self>) -> Result<GpuDescribed, Fault> {
        self.handle_describe_gpu(mail, turn)
    }

    /// Takes in a pointer event's place that a window's actor sent, to probe at the next frame drawn onto the window
    /// (ADR-0055). One from any other actor, or of a window the renderer does not draw to, is dropped.
    #[tell]
    fn probed(&mut self, probed: Probed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let window = turn.found(&path::<Window>(probed.window));
        let sender = turn.sender();
        let is_window = window.is_some_and(|window| window.erase() == sender);
        if !is_window {
            turn.log(Level::Warn, format_args!("{probed:?} was dropped: only its window's actor probes it"));
            return Ok(());
        }
        let kept = turn.open(&mut self.kept)?;
        if let Some(windowed) = kept.windows.iter_mut().find(|windowed| windowed.window == probed.window) {
            windowed.probing.heard(&probed);
        }

        Ok(())
    }
}

impl Kept {
    /// Nothing made yet, on `device`, for the windows `windows`, each drawn by the renderer's own main frame of it,
    /// walked from the program's root list `roots`, with the renderer's own fonts, `faces`, and an empty atlas.
    fn new(device: &wgpu::Device, windows: Vec<Windowed>, roots: Vec<ActorId>, faces: Faces) -> Self {
        let longest = device.limits().max_texture_dimension_2d;
        let picker = Picker::new(device);
        let mut windows_memory = GpuMemory::default();
        for windowed in &windows {
            windows_memory.add(windowed.memory());
        }

        Self {
            ids: Ids::default(),
            makers: Makers::default(),
            meshes: Weighed::default(),
            textures: Weighed::default(),
            programs: Made::default(),
            computes: Made::default(),
            instances: Weighed::default(),
            uniforms: Weighed::default(),
            storage: Weighed::default(),
            placements: Made::default(),
            dispatches: Made::default(),
            lists: Lists::new(roots),
            reads: HashMap::new(),
            samplers: HashMap::new(),
            frames: Weighed::default(),
            order: Vec::new(),
            held: Vec::new(),
            longest,
            most_workgroups: device.limits().max_compute_workgroups_per_dimension,
            windows,
            windows_memory,
            text: Texts::new(device, longest, picker.layout(), faces),
            picker,
            stamps: StampPool::Unmade,
        }
    }
}

impl Renderer {
    /// Makes storage of `size` bytes from the buffer `buffer` makes, once they are checked, answering with it or why
    /// it was refused.
    fn store(
        &mut self,
        turn: &mut Turn<'_, Self>,
        size: u64,
        buffer: impl FnOnce(&Gpu) -> wgpu::Buffer,
    ) -> Result<Stored, Fault> {
        let most = turn.open(&mut self.gpu)?.device().limits().max_storage_buffer_binding_size;
        let size = match storage::check(size, most) {
            Ok(size) => size,
            Err(why) => return Ok(Stored::Refused(why)),
        };

        let buffer = buffer(turn.open(&mut self.gpu)?);
        let made = Storage { buffer, size };
        let id = self.made(turn, |kept, id, maker| kept.storage.keep(id, maker, made))?;

        Ok(Stored::Made(StorageId { id }))
    }

    /// Keeps what was just made for the sender of the mail being handled, under a new id, and watches the sender
    /// when it is the first thing it has made, so what it made is released when it ends. Answers the id.
    fn made(&mut self, turn: &mut Turn<'_, Self>, keep: impl FnOnce(&mut Kept, u64, ActorId)) -> Result<u64, Fault> {
        self.kept_for(turn, |kept, maker| {
            let id = kept.ids.next();
            keep(kept, id, maker);
            id
        })
    }

    /// Sends each of `windows`, those a `Render` drew, the `Keys` entries its walk holds, when they have changed since
    /// it was last sent them (ADR-0055).
    fn relist(&mut self, turn: &mut Turn<'_, Self>, windows: impl IntoIterator<Item = WindowId>) -> Result<(), Fault> {
        let relisted = turn.open(&mut self.kept)?.relisted(windows);
        for (window, listed) in relisted {
            turn.to(path::<Window>(window)).send(&listed)?;
        }

        Ok(())
    }

    /// What `keep` makes of what is kept for the sender of the mail being handled, watching the sender when it is
    /// the first time it has made anything, so what it made is released when it ends.
    fn kept_for<T>(
        &mut self,
        turn: &mut Turn<'_, Self>,
        keep: impl FnOnce(&mut Kept, ActorId) -> T,
    ) -> Result<T, Fault> {
        let maker = turn.sender();
        let kept = turn.open(&mut self.kept)?;
        let made = keep(kept, maker.id());
        let first = kept.makers.made(maker.id());
        if first {
            turn.watch(maker);
        }

        Ok(made)
    }
}

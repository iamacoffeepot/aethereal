//! The renderer: the root that owns the GPU, makes what actors ask it for, and draws each frame (ADR-0021).

mod bundle;
mod cache;
mod frames;
mod groups;
mod marks;
mod picking;
mod pipelines;
mod placing;
mod plan;
mod readback;
mod render;
mod resources;
mod scratch;
// The tests draw on a device that draws nothing, which only a native build has.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod text;
mod walk;
mod watching;

use crate::host::Gpu;
use crate::host::check::draw_list::Lists;
use crate::rendering::{Release, Renderer};

use crate::frame::Size;
use crate::host::check::storage;
use crate::host::made::{Ids, Made, Makers, Weighed, Weighs};
use crate::mapping::{Mapped, Mapping};
use crate::placement::{ComparisonSampling, Sampling};
use crate::stats::GpuMemory;
use crate::storage::{StorageId, Stored};

use crate::host::text::faces::Faces;
use crate::surface::{Front, Present, Surfaced, WindowFormat};
use aethereal_actor::{
    Beginning, Controller, Ended, Fault, Given, Level, Render, Resource, Source, Subscribers, Turn, path,
};
use aethereal_data::{ActorId, Bound};
use aethereal_window::{Probed, SubscribeProbes, Window, WindowId};
use picking::Picker;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use text::Texts;
use walk::Walk;
use watching::Watch;

use frames::{Last, Windowed, walk_in};
#[cfg(test)]
use frames::{Main, effectless};
#[cfg(test)]
use pipelines::STORAGE_USAGE;
use pipelines::read_layout;
use placing::{Dispatching, Placement};
use readback::{Owed, PendingTarget, Reading};
#[cfg(test)]
use readback::{copy_frame, copy_texture, mapped_bytes};
#[cfg(test)]
use render::{Drawable, Issued, MOST_TIMED_PASSES, SPARE_STAMP_READS};
use render::{StampPool, log_held};
use resources::{Compute, Instances, Mesh, Origin, Program, Storage, Texture, Texture3d, Uniforms};
use scratch::ScratchPool;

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

/// What the renderer has made, and who made each, with the samplers its placements, dispatches, and effects share, the
/// lists each actor drew its placements in a pass by, the frames that end on textures in the order they run, `order`,
/// the longest side of a texture and the most workgroups along one dimension the GPU makes and dispatches, each window
/// it draws to, in the order its chassis opened them, with the GPU memory they hold, `windows_memory`, and its fonts,
/// texts, and texts placed, with their atlas. What holds GPU memory is weighed as it is made, made again, and released
/// (ADR-0053).
pub struct Kept {
    ids: Ids,
    makers: Makers,
    meshes: Weighed<Mesh>,
    textures: Weighed<Texture>,
    textures_3d: Weighed<Texture3d>,
    programs: Made<Program>,
    computes: Made<Compute>,
    instances: Weighed<Instances>,
    uniforms: Weighed<Uniforms>,
    storage: Weighed<Storage>,
    placements: Made<Placement>,
    dispatches: Made<Dispatching>,
    lists: Lists,
    reads: HashMap<u64, Reading>,
    pending_targets: Vec<PendingTarget>,
    samplers: HashMap<SamplerKey, wgpu::Sampler>,
    pipelines: cache::PipelineCache,
    frames: Weighed<Walk>,
    order: Vec<u64>,
    /// The dispatches not run: each writes a storage another writes in a frame it is in no order with.
    held: Vec<u64>,
    longest: u32,
    most_workgroups: u32,
    max_colour_targets: u32,
    windows: Vec<Windowed>,
    /// The GPU memory of each window's own main frame's targets and the copy of its last frame, counted as each window
    /// is opened, fitted, drawn, and closed.
    windows_memory: GpuMemory,
    text: Texts,
    picker: Picker,
    stamps: StampPool,
    scratch: ScratchPool,
    /// Tracks whether `wgpu::Queue` has unflushed staging writes or deferred resource drops waiting for a submit/poll
    /// during undrawn window cycles.
    queue_work: QueueWork,
    /// Shared dirty flag mirrored to [`Fronting`](crate::surface::Fronting): see [`Front`](crate::surface::Front) for
    /// why cross-thread chassis pacing uses an atomic alongside the frame queue.
    dirty: Arc<AtomicBool>,
}

/// Pending `wgpu::Queue` flush state across undrawn window cycles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum QueueWork {
    /// No pending staging writes or unpolled submissions.
    #[default]
    Clean,
    /// At least one `queue.write_buffer` or `queue.write_texture` occurred since the last `queue.submit`.
    NeedsSubmit,
    /// Work was submitted or GPU resources were dropped and have not yet observed `PollStatus::QueueEmpty`.
    NeedsPoll,
}

/// Cache key for shared GPU samplers: filtering or hardware depth comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SamplerKey {
    Filtering(Sampling),
    Comparison(ComparisonSampling),
}

impl Resource for Kept {}

impl Renderer {
    /// Makes the renderer from `config`: takes what the chassis gave it, opens the GPU, and subscribes to each frame
    /// and to each window's probes (ADR-0021, ADR-0055).
    pub(crate) fn handle_begin(config: RendererConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        // The renderer's own bundled fonts are installed lazily on first use from the process-wide font cache
        // (ADR-0052), avoiding eager parsing and metrics encoding of unused faces during startup.
        let faces = Faces::lazy();
        let mut gpu = turn.take(config.gpu)?;
        let mut front = turn.take(config.front)?;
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
        let mut kept = Kept::new(opened.device(), windows, config.roots, faces);
        kept.dirty = turn.open(&mut front)?.dirty_flag();
        let kept = turn.keep(kept)?;
        turn.subscribe::<Render>();
        for window in probed {
            turn.to(path::<Window>(window)).send(&SubscribeProbes)?;
        }

        let owed = Owed {
            texts: Vec::new(),
            marks: Vec::new(),
            atlases: Vec::new(),
            frames: Vec::new(),
            timings: Vec::new(),
            reading: Vec::new(),
            targets: Vec::new(),
            storing: Vec::new(),
            timing: Vec::new(),
            dispatches: Vec::new(),
            inspects: Vec::new(),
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

    /// Forgets an ended actor: what it subscribed to, and what it made, which is released.
    pub(crate) fn handle_ended(&mut self, ended: &Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.watch.ended(ended);
        self.timed.ended(ended);
        let maker = ended.actor().id();
        let kept = turn.open(&mut self.kept)?;
        let watched = kept.makers.ended(maker);
        if !watched {
            return Ok(());
        }
        let held = kept.ended(maker);
        kept.mark_dirty();
        log_held(turn, &held);
        // What the ended actor made to run once went with all it made, and no one is left to tell.
        self.untell_gone(turn)?;
        self.refuse_gone_pending_targets(turn)?;

        self.tell_unjoined(turn)
    }

    /// Takes in a pointer event's place that a window's actor sent, to probe at the next frame drawn onto the window
    /// (ADR-0055). One from any other actor, or of a window the renderer does not draw to, is dropped.
    pub(crate) fn handle_probed(&mut self, probed: Probed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
            kept.mark_dirty();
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
            textures_3d: Weighed::default(),
            programs: Made::default(),
            computes: Made::default(),
            instances: Weighed::default(),
            uniforms: Weighed::default(),
            storage: Weighed::default(),
            placements: Made::default(),
            dispatches: Made::default(),
            lists: Lists::new(roots),
            reads: HashMap::new(),
            pending_targets: Vec::new(),
            samplers: HashMap::new(),
            pipelines: cache::PipelineCache::default(),
            frames: Weighed::default(),
            order: Vec::new(),
            held: Vec::new(),
            longest,
            most_workgroups: device.limits().max_compute_workgroups_per_dimension,
            max_colour_targets: device.limits().max_color_attachments.min(4),
            windows,
            windows_memory,
            text: Texts::new(device, longest, picker.layout(), faces),
            picker,
            stamps: StampPool::Unmade,
            scratch: ScratchPool::new(device),
            queue_work: QueueWork::Clean,
            dirty: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Marks that a `queue.write_buffer` or `queue.write_texture` staged data awaiting submission.
    fn mark_queue_write(&mut self) {
        self.queue_work = QueueWork::NeedsSubmit;
    }

    /// Marks that GPU resources were dropped or submitted and should be polled for reclamation.
    fn mark_queue_release(&mut self) {
        if self.queue_work == QueueWork::Clean {
            self.queue_work = QueueWork::NeedsPoll;
        }
    }

    /// Flushes any pending `wgpu::Queue` staging uploads and polls deferred resource destruction during an undrawn
    /// window cycle so minimized or occluded windows do not accumulate staging buffers unboundedly.
    fn flush_undrawn_queue(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        match self.queue_work {
            QueueWork::Clean => return,
            QueueWork::NeedsSubmit => {
                queue.submit([]);
                self.queue_work = QueueWork::NeedsPoll;
            }
            QueueWork::NeedsPoll => {}
        }
        if matches!(device.poll(wgpu::PollType::Poll), Ok(wgpu::PollStatus::QueueEmpty) | Err(_)) {
            self.queue_work = QueueWork::Clean;
        }
    }

    /// Marks the renderer dirty so the next `Render` cycle draws and presents instead of skipping as idle.
    pub fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    /// Clears the renderer dirty flag once all pending work has been drawn and submitted.
    pub fn clear_dirty(&self) {
        self.dirty.store(false, Ordering::Release);
    }

    /// Whether visual state changed since the last submitted frame.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }

    /// Marks the renderer and any offscreen pure-effect frame binding `uniforms` dirty.
    pub fn mark_uniform_dirty(&mut self, uniforms: u64) {
        self.mark_dirty();
        self.frames.change_each(|walk| {
            if walk.uses_uniform(uniforms) {
                walk.mark_dirty();
            }
        });
    }

    /// Marks `frame` dirty when it is an offscreen frame so pure-uniform frames re-run for an inline target capture.
    pub fn mark_frame_dirty(&mut self, frame: crate::frame::Frame) {
        if let Some(id) = frame.offscreen_id() {
            self.frames.change(id, Walk::mark_dirty);
        }
    }

    /// Marks every offscreen frame dirty so an explicit `TimeFrame` ask records all offscreen passes.
    pub fn mark_all_offscreen_dirty(&mut self) {
        self.frames.change_each(Walk::mark_dirty);
    }

    /// Marks every offscreen frame clean after a submitted render cycle.
    pub fn mark_offscreen_clean(&mut self) {
        self.frames.change_each(Walk::mark_clean);
    }

    /// Whether any compute dispatch is alive (continuous or one-shot not yet executed), but for those that wait in a
    /// paused frame.
    #[must_use]
    pub fn has_active_dispatches(&self) -> bool {
        self.dispatches.iter().any(|(_, dispatch)| !self.walk(dispatch.frame).is_some_and(Walk::is_paused))
    }

    /// Whether any window handed a frame this cycle has pending pinned pointer or pixel-inspect probes.
    #[must_use]
    pub fn has_pending_probes(&self, frames: &[(WindowId, wgpu::Texture)]) -> bool {
        frames.iter().any(|(window, _)| self.windowed(*window).is_some_and(|w| w.probing.has_pending()))
    }

    /// Whether `window` has never been drawn or its handed swapchain `size` changed since its last draw.
    #[must_use]
    pub fn window_needs_draw(&self, window: WindowId, size: Size) -> bool {
        self.windowed(window).is_some_and(|windowed| !windowed.drawn_once || self.main_of(windowed).size() != size)
    }

    /// Whether every currently shown window was handed a frame in `frames`.
    #[must_use]
    pub fn all_shown_drawn(&self, frames: &[(WindowId, wgpu::Texture)]) -> bool {
        self.windows.iter().all(|windowed| {
            windowed.shown == frames::Shown::Hidden || frames.iter().any(|(window, _)| *window == windowed.window)
        })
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
            kept.mark_dirty();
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

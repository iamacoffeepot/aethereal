//! The `Render` stage handler, pass execution, draw/compute issuing, and GPU timestamp queries.

use super::picking::{EntrySource, InPass, Picking, Stacks};
use super::placing::{Dispatching, Drawing, Joined, Length, Placement, Running};
use super::readback::{
    FrameTiming, Named, PendingTarget, Reading, copy_frame, copy_region, owed_by, settle_undrawn_frames,
    take_live_frames,
};
use super::resources::PickingGroup;
use super::text::{PlacedText, TextJoined};
use super::walk::{ReadGroup, Step, TargetEnd, Walk};
use super::watching::Watch;
use super::{Kept, Renderer};
use crate::dispatch::{DispatchId, DispatchRan, Runs, Unrun};
use crate::effect::Read;
use crate::frame::{Attachment, DepthUse, Frame, Load, PassPicking, Size, Target, TargetKind};
use crate::host::check::draw_list::{Cut, Listed, Picks, Walking, Within};
use crate::host::check::placement::Fits;
use crate::pass::PassName;

use crate::host::check::stats::{self, Ran, Tally};
use crate::mapping::Mapping;
use crate::readback::{Pixels, ReadRefused, Region, TargetPixels};
use crate::shape::Samples;
use crate::stats::{FrameBudget, FrameDrawing, GpuTimes};

use crate::surface::Present;
use crate::timing::Timed;
use aethereal_actor::{Fault, Level, ProtocolRef, Render, Time, Turn};
use aethereal_data::ActorId;
use aethereal_math::{Rect2, Vec2};
use aethereal_window::WindowId;
use std::mem;

impl Renderer {
    /// Draws each window handed a frame, sends each of them the `Keys` entries its walk holds when they have changed
    /// since it was last sent them (ADR-0055), and tells each subscriber of the frame's statistics, counted only while
    /// one subscribes, and of its passes' times, timed only while one subscribes (ADR-0053). A cycle that draws nothing
    /// tells the subscribers of its statistics so, and its passes have no time to tell. A frame not drawn runs none of
    /// its dispatches (ADR-0026), and the maker of each dispatch that runs once and ran is told so once the cycle's
    /// commands are submitted.
    fn handle_undrawn_cycle(
        &mut self,
        elapsed_nanos: u64,
        budget: FrameBudget,
        now: Time,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Watch::Watched { subscribers, .. } = &self.watch {
            let kept = turn.open(&mut self.kept)?;
            let undrawn = kept.frame_stats(elapsed_nanos, budget, FrameDrawing::Undrawn);
            turn.to(subscribers).send(&undrawn)?;
        }
        for held in settle_undrawn_frames(&mut self.owed.frames, now) {
            turn.answer(held, &Pixels::Refused(ReadRefused::Unshown))?;
        }

        Ok(())
    }

    pub(crate) fn handle_render(&mut self, render: &Render, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let front = turn.open(&mut self.front)?;
        let handed = front.take();
        let budget = front.budget();
        let now = turn.now();
        let gpu = turn.open(&mut self.gpu)?;
        // Held past the opening of what is kept, as a turn opens one resource at a time.
        let (device, queue) = (gpu.device().clone(), gpu.queue().clone());
        let kept = turn.open(&mut self.kept)?;
        // A window the chassis handed no frame for is not drawn this cycle, nor asked to be presented. When windows
        // exist and none was handed a frame, the cycle is skipped (ADR-0026, ADR-0045). When no windows are open at all
        // (headless), offscreen texture and compute-only frames still run on `Render`.
        let frames = kept.ordered(handed);
        if !self.needs_render(kept, &frames) {
            if kept.scratch.advance_and_sweep() {
                kept.mark_queue_release();
            }
            kept.flush_undrawn_queue(&device, &queue);
            return self.handle_undrawn_cycle(render.elapsed_nanos, budget, now, turn);
        }
        let views: Vec<(WindowId, wgpu::TextureView)> = frames
            .iter()
            .map(|(window, frame)| (*window, frame.create_view(&wgpu::TextureViewDescriptor::default())))
            .collect();
        for (window, frame) in &frames {
            kept.fit(&device, *window, Size { width: frame.width(), height: frame.height() });
        }
        let wanted = kept.ready_texts((&device, &queue));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let frame_timing = self.prepare_timings(&device, kept, &views, render.elapsed_nanos);
        let empty_timings = matches!(frame_timing, FrameTiming::Empty);
        let mut tally = self.watch.tally();
        let (mut inline_captures, mut captured_targets, mut refused_targets) =
            kept.prepare_inline_targets(&device, &mut encoder, &views);
        let (once, stacks, past) = kept.run_all_capturing(
            &mut encoder,
            (&device, &queue),
            &views,
            frame_timing.passes(),
            &mut tally,
            &mut inline_captures,
            &mut captured_targets,
        );
        for uncaptured in inline_captures {
            refused_targets.push((uncaptured.read, ReadRefused::Target));
        }
        kept.keep_last(&device, &mut encoder, &frames);
        let copied: Vec<_> = frames
            .iter()
            .filter_map(|(window, frame)| {
                let owed = take_live_frames(&mut self.owed.frames, *window, now);
                (!owed.is_empty()).then(|| (copy_frame(&device, &mut encoder, frame), owed))
            })
            .collect();
        let resolved = match frame_timing {
            FrameTiming::Timed { passes, named } => {
                kept.stamps.resolve(&device, &mut encoder, passes, queue.get_timestamp_period(), named)
            }
            FrameTiming::Untimed | FrameTiming::Empty => None,
        };
        queue.submit([encoder.finish()]);
        kept.queue_work = super::QueueWork::NeedsPoll;
        kept.ran_once(&once);
        let stats = match tally {
            Tally::On(drawn) => Some(kept.frame_stats(render.elapsed_nanos, budget, FrameDrawing::Drawn(drawn))),
            Tally::Off => None,
        };

        let mut mappings = Vec::new();
        let mut refused: Vec<_> = settle_undrawn_frames(&mut self.owed.frames, now)
            .into_iter()
            .map(|held| (held, ReadRefused::Unshown))
            .collect();
        for (copy, owed) in copied {
            match copy {
                Ok(reading) => {
                    let (read, mapping) = kept.reading(reading);
                    mappings.push(mapping);
                    self.owed.reading.extend(owed.into_iter().map(|held| (read, held)));
                }
                Err(why) => refused.extend(owed.into_iter().map(|held| (held, why))),
            }
        }
        for CapturedTarget { read, reading } in captured_targets {
            let mapping = Mapping::new(read, reading.buffer().clone());
            kept.reads.insert(read, reading);
            mappings.push(mapping);
        }
        for stacks in stacks {
            let (_, mapping) = kept.reading(Reading::Picks(stacks));
            mappings.push(mapping);
        }
        if let Some(reading) = resolved {
            let (read, mapping) = kept.reading(reading);
            mappings.push(mapping);
            let timings = mem::take(&mut self.owed.timings);
            self.owed.timing.extend(timings.into_iter().map(|held| (read, held)));
        }
        self.settle_dirty(kept, &frames, wanted.is_none(), empty_timings);
        // Asked once the frames are submitted, so a frame drawn is presented however its answers fare.
        let presenting = turn.open(&mut self.presenting)?;
        for (window, _) in &frames {
            presenting.push(Present::of(*window));
        }
        for (held, why) in refused {
            turn.answer(held, &Pixels::Refused(why))?;
        }
        for (read, why) in refused_targets {
            for held in owed_by(&mut self.owed.targets, read) {
                turn.answer(held, &TargetPixels::Refused(why))?;
            }
        }
        if empty_timings {
            self.tell_empty_timings(turn, render.elapsed_nanos)?;
        }
        if past > 0 {
            turn.log(Level::Error, format_args!("{past} draws were not drawn: past the most calls a `Render` binds"));
        }
        self.tell_ran(turn, once)?;
        self.relist(turn, frames.iter().map(|(window, _)| *window))?;
        // Pushed last, so a turn that fails before it asks the chassis for nothing (ADR-0019).
        let control = turn.open(&mut self.mapping)?;
        for mapping in mappings {
            control.push(mapping);
        }
        self.generate(turn, wanted)?;
        if let (Some(stats), Watch::Watched { subscribers, .. }) = (stats, &self.watch) {
            turn.to(subscribers).send(&stats)?;
        }
        self.log_gpu_errors(turn)?;

        Ok(())
    }
}

/// Whom a dispatch's making leaves the renderer to tell when it has run: its maker, when it runs once, or no one.
pub(super) enum Told {
    Untold,
    Told(ProtocolRef<(DispatchRan,)>),
}

impl Renderer {
    /// Whether this `Render` cycle has pending mutations, dispatches, probes, readbacks, timings, or window size
    /// changes that require recording and submitting GPU work.
    fn needs_render(&self, kept: &Kept, frames: &[(WindowId, wgpu::Texture)]) -> bool {
        let has_headless_work = kept.windows.is_empty() && !kept.order.is_empty();
        if frames.is_empty() && !has_headless_work {
            return false;
        }
        kept.is_dirty()
            || kept.has_active_dispatches()
            || kept.has_pending_probes(frames)
            || !self.owed.frames.is_empty()
            || kept.has_runnable_pending_targets(frames)
            || !self.owed.timings.is_empty()
            || frames.iter().any(|(window, frame)| {
                kept.window_needs_draw(*window, Size { width: frame.width(), height: frame.height() })
            })
    }

    /// Marks offscreen frames clean and clears the renderer's dirty flag when no further work remains queued.
    fn settle_dirty(
        &self,
        kept: &mut Kept,
        frames: &[(WindowId, wgpu::Texture)],
        text_idle: bool,
        empty_timings: bool,
    ) {
        kept.mark_offscreen_clean();
        if text_idle
            && !kept.has_active_dispatches()
            && !kept.has_pending_probes(frames)
            && self.owed.frames.is_empty()
            && !kept.has_runnable_pending_targets(frames)
            && (self.owed.timings.is_empty() || empty_timings)
            && kept.all_shown_drawn(frames)
        {
            kept.clear_dirty();
        }
    }

    /// Prepares timestamp queries for this `Render` when any caller asked or subscribed to GPU times.
    pub(super) fn prepare_timings(
        &self,
        device: &wgpu::Device,
        kept: &mut Kept,
        views: &[(WindowId, wgpu::TextureView)],
        elapsed_nanos: u64,
    ) -> FrameTiming {
        let asked = !self.owed.timings.is_empty();
        let subscribed = !self.timed.references().is_empty();
        let timing = asked || subscribed;
        if !timing {
            return FrameTiming::Untimed;
        }
        if asked {
            kept.mark_all_offscreen_dirty();
        }
        let passes = kept.stamps.prepare(device, kept.passes(views));
        if passes == 0 {
            return FrameTiming::Empty;
        }
        let named = if subscribed {
            Named::Named { elapsed_nanos, passes: kept.pass_names(views) }
        } else {
            Named::Unnamed
        };

        FrameTiming::Timed { passes, named }
    }

    /// Logs any uncaptured GPU errors captured since the last drain at `Error`.
    pub(super) fn log_gpu_errors(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let drained = turn.open(&mut self.gpu)?.drain_errors();
        for error in drained {
            turn.log(Level::Error, format_args!("uncaptured GPU error: {error}"));
        }

        Ok(())
    }

    /// Answers callers waiting on a zero-pass timed frame and notifies GPU-time subscribers of its empty passes.
    pub(super) fn tell_empty_timings(&mut self, turn: &mut Turn<'_, Self>, elapsed_nanos: u64) -> Result<(), Fault> {
        for held in mem::take(&mut self.owed.timings) {
            turn.answer(held, &Timed::Took { passes: Vec::new() })?;
        }
        if !self.timed.references().is_empty() {
            let empty = GpuTimes::Took { elapsed_nanos, passes: Vec::new() };
            turn.to(&self.timed).send(&empty)?;
        }

        Ok(())
    }

    /// Tells the maker of each dispatch of `once`, which ran once in a cycle whose commands are submitted, that it ran.
    pub(super) fn tell_ran(&mut self, turn: &mut Turn<'_, Self>, once: Vec<u64>) -> Result<(), Fault> {
        for ran in once {
            for maker in owed_by(&mut self.owed.dispatches, ran) {
                turn.to(maker).send(&DispatchRan::Ran(DispatchId { id: ran }))?;
            }
        }

        Ok(())
    }

    /// Tells the maker of each dispatch that runs once whose frame is gone for good that it never ran, why beside it,
    /// and takes it out of what is kept.
    pub(super) fn tell_unjoined(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let unjoined = turn.open(&mut self.kept)?.unjoined();
        for (dispatch, why) in unjoined {
            let unrun = DispatchRan::Unrun { dispatch: DispatchId { id: dispatch }, why };
            for maker in owed_by(&mut self.owed.dispatches, dispatch) {
                turn.to(maker).send(&unrun)?;
            }
        }

        Ok(())
    }

    /// Forgets the maker to tell of each dispatch that runs once and went untold: released by its maker, or with all
    /// its maker made as it ended.
    pub(super) fn untell_gone(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let kept = turn.open(&mut self.kept)?;
        self.owed.dispatches.retain(|(dispatch, _)| kept.dispatches.get(*dispatch).is_some());

        Ok(())
    }
}

/// Logs each dispatch of `held`, which is not run until its frame is ordered again with the others that write what it
/// writes.
pub(super) fn log_held(turn: &mut Turn<'_, Renderer>, held: &[u64]) {
    for dispatch in held {
        turn.log(
            Level::Warn,
            format_args!("dispatch {dispatch} is not run: a frame in no order with its own writes what it writes"),
        );
    }
}

impl Kept {
    /// Whether any queued inline target capture belongs to a frame that will execute in this `Render` cycle.
    fn has_runnable_pending_targets(&self, frames: &[(WindowId, wgpu::Texture)]) -> bool {
        self.pending_targets.iter().any(|pending| match pending.frame {
            Frame::Main(window) => frames.iter().any(|(shown, _)| *shown == window),
            Frame::Texture(id) | Frame::Compute(id) => self.frames.get(id.id).is_some_and(|walk| !walk.is_paused()),
        })
    }

    /// Matches queued inline `ReadFrameTarget` requests against frames running in this `Render` cycle, keeping
    /// requests for paused or unhanded frames queued for a later cycle and refusing requests whose frame or target
    /// vanished.
    fn prepare_inline_targets(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        views: &[(WindowId, wgpu::TextureView)],
    ) -> (Vec<InlineTargetCapture>, Vec<CapturedTarget>, Vec<(u64, ReadRefused)>) {
        if self.pending_targets.is_empty() {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        let mut scheduled = Vec::new();
        let mut immediate = Vec::new();
        let mut refused = Vec::new();
        let mut deferred = Vec::new();
        for pending in mem::take(&mut self.pending_targets) {
            let PendingTarget { read, frame, target, region } = pending;
            let Some(walk) = self.walk(frame) else {
                refused.push((read, ReadRefused::Frame));
                continue;
            };
            let runs_now = match frame {
                Frame::Main(window) => views.iter().any(|(shown, _)| *shown == window),
                Frame::Texture(_) | Frame::Compute(_) => walk.should_run(),
            };
            if !runs_now {
                deferred.push(pending);
                continue;
            }
            let Some(spec) = walk.target_spec(target) else {
                refused.push((read, ReadRefused::Target));
                continue;
            };
            if spec.samples == Samples::Four && spec.is_depth() {
                refused.push((read, ReadRefused::Multisampled));
                continue;
            }
            let Some(scaled) = region.for_target(walk.size(), spec.size) else {
                refused.push((read, ReadRefused::Outside));
                continue;
            };
            match walk.capture_pass(target) {
                Some(capture_pass) => {
                    scheduled.push(InlineTargetCapture {
                        read,
                        frame,
                        target,
                        capture_pass,
                        kind: spec.kind,
                        region: scaled,
                    });
                }
                None => {
                    let Some(texture) = walk.pinned_texture(target) else {
                        refused.push((read, ReadRefused::Target));
                        continue;
                    };
                    let reading = copy_region(device, encoder, texture, scaled, spec.kind);
                    immediate.push(CapturedTarget { read, reading });
                }
            }
        }
        self.pending_targets = deferred;

        (scheduled, immediate, refused)
    }

    /// Records the frame `issued` on `encoder`: each of its passes begun in order, and what it does recorded in it, each
    /// pass writing its timestamps to `stamps` when the frames are timed, each draw as the walk issued it, binding the
    /// picking step through `stepped`. Each draw is counted into `tally`. Answers the ids of the dispatches that run
    /// once that it recorded.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        issued: FrameIssued<'_>,
        slots: &[wgpu::TextureView],
        stamps: Option<u32>,
        (tally, stepped): (&mut Tally, &wgpu::BindGroup),
        captures: &mut Vec<InlineTargetCapture>,
        captured: &mut Vec<CapturedTarget>,
    ) -> Vec<u64> {
        let FrameIssued { frame, walk, end, first, steps } = issued;
        let mut once = Vec::new();
        for (step_index, ((at, (pass, step)), draws)) in (first..).zip(walk.steps()).zip(steps).enumerate() {
            let single_effect;
            let single_store = [wgpu::StoreOp::Store];
            let (into, colour_stores, depth, mut depth_store): (
                &[Attachment],
                &[wgpu::StoreOp],
                DepthUse,
                wgpu::StoreOp,
            ) = match step {
                Step::Draw { into, colour_stores, depth, depth_store, .. } => {
                    (into.as_slice(), colour_stores.as_slice(), *depth, *depth_store)
                }
                Step::Effect { effect, .. } => {
                    single_effect = [Attachment { target: effect.into, load: effect.load }];
                    (&single_effect, &single_store, DepthUse::Off, wgpu::StoreOp::Store)
                }
                Step::Compute { reads, read } => {
                    let joined = self.computed((frame, pass), reads);
                    let timestamp_writes = stamps.and_then(|passes| self.stamps.compute_writes(at, passes));
                    // A pass that dispatches nothing and writes no timestamps is not begun: wgpu would still set up and
                    // tear down its tracking for it.
                    let dispatches_nothing = joined.is_empty();
                    let untimed = timestamp_writes.is_none();
                    if dispatches_nothing && untimed {
                        continue;
                    }
                    let mut recording =
                        encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes });
                    once.extend(Self::compute(&mut recording, joined, read));
                    continue;
                }
            };
            if let DepthUse::Write(Target::Texture(target)) | DepthUse::Test(Target::Texture(target)) = depth {
                let needs_capture = captures.iter().any(|capture| {
                    capture.frame == frame && capture.capture_pass == step_index && capture.target == target
                });
                if needs_capture {
                    depth_store = wgpu::StoreOp::Store;
                }
            }
            // A target of four samples is drawn into as its four, discarding its sample buffer when no later pass
            // keeps it, and resolved as the pass ends into the single-sample texture a later pass reads.
            let mut colours = Vec::with_capacity(into.len());
            let mut compute_end = false;
            for (attachment, &store) in into.iter().zip(colour_stores) {
                let (view, resolve_target) = match (attachment.target, end) {
                    (Target::End, TargetEnd::View(view)) => (view, None),
                    (Target::End, TargetEnd::Compute) => {
                        compute_end = true;
                        break;
                    }
                    (Target::Texture(target), _) => {
                        (walk.target_in(target, slots).drawn(), walk.target_in(target, slots).resolved())
                    }
                };
                let load = match attachment.load {
                    Load::Clear => wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    Load::ClearZero => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    Load::Keep => wgpu::LoadOp::Load,
                };
                colours.push(Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target,
                    ops: wgpu::Operations { load, store },
                }));
            }
            if compute_end {
                continue;
            }
            let depth_ops = |load| Some(wgpu::Operations { load, store: depth_store });
            let depth = match depth {
                DepthUse::Off => None,
                DepthUse::Write(target) | DepthUse::Test(target) => {
                    let view = match (target, end) {
                        (Target::End, TargetEnd::View(view)) => view,
                        (Target::End, TargetEnd::Compute) => continue,
                        (Target::Texture(target), _) => walk.target_in(target, slots).drawn(),
                    };
                    let load = if matches!(depth, DepthUse::Write(_)) {
                        wgpu::LoadOp::Clear(1.0)
                    } else {
                        wgpu::LoadOp::Load
                    };
                    Some(wgpu::RenderPassDepthStencilAttachment { view, depth_ops: depth_ops(load), stencil_ops: None })
                }
            };
            {
                let mut recording = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &colours,
                    depth_stencil_attachment: depth,
                    timestamp_writes: stamps.and_then(|passes| self.stamps.writes(at, passes)),
                    ..Default::default()
                });
                match step {
                    Step::Draw { read, depth, .. } => {
                        self.draw(&mut recording, draws, (*depth, read), (tally, stepped))
                    }
                    Step::Effect { effect, .. } => {
                        recording.set_pipeline(&effect.pipeline);
                        recording.set_bind_group(0, effect.read.bind_group(), &[]);
                        for (group, bound) in effect.groups.each() {
                            recording.set_bind_group(group, bound, &[]);
                        }
                        recording.draw(0..3, 0..1);
                        tally.draw(1);
                    }
                    Step::Compute { .. } => {}
                }
            }
            if !captures.is_empty() {
                for capture in
                    captures.extract_if(.., |capture| capture.frame == frame && capture.capture_pass == step_index)
                {
                    let texture = walk.target_in(capture.target, slots).read().texture();
                    let reading = copy_region(device, encoder, texture, capture.region, capture.kind);
                    captured.push(CapturedTarget { read: capture.read, reading });
                }
            }
        }

        once
    }

    /// The main frame of each window with a frame among `windows`, beside the window, in the order of the windows
    /// the renderer draws to.
    pub(super) fn shown<'a>(
        &'a self,
        windows: &'a [(WindowId, wgpu::TextureView)],
    ) -> impl Iterator<Item = (WindowId, &'a Walk)> + 'a {
        self.windows
            .iter()
            .filter(|windowed| windows.iter().any(|(window, _)| *window == windowed.window))
            .map(|windowed| (windowed.window, self.main_of(windowed)))
    }

    /// Every frame a `Render` that draws into `windows` runs, in the order it runs them: those that end on textures in
    /// their order, then the main frame of each window with a frame among them, in the order of the windows.
    pub(super) fn ran<'a>(
        &'a self,
        windows: &'a [(WindowId, wgpu::TextureView)],
    ) -> impl Iterator<Item = (Frame, &'a Walk)> + 'a {
        let offscreen = self.order.iter().filter_map(|id| {
            let walk = self.frames.get(*id)?;
            walk.should_run().then(|| (walk.frame(*id), walk))
        });
        let mains = self.shown(windows).map(|(window, main)| (Frame::Main(window), main));

        offscreen.chain(mains)
    }

    /// The picking of a `Render` that draws into `windows`: each window among them probed where its actor last said
    /// the pointer was, pressed, and released, its probes written on `queue`, and its places pinned taken (ADR-0055).
    pub(super) fn picking(&mut self, queue: &wgpu::Queue, windows: &[(WindowId, wgpu::TextureView)]) -> Picking {
        let probed = self
            .windows
            .iter_mut()
            .filter(|windowed| windows.iter().any(|(window, _)| *window == windowed.window))
            .filter_map(|windowed| windowed.probing.take(queue, windowed.window))
            .collect();

        self.picker.picking(probed)
    }

    /// How many passes a `Render` runs that draws into `windows`: every pass of each frame it runs.
    pub(super) fn passes(&self, windows: &[(WindowId, wgpu::TextureView)]) -> u32 {
        self.ran(windows).map(|(_, walk)| walk.passes()).sum()
    }

    /// Each pass a `Render` that draws into `windows` runs, beside its frame, in the order it runs them, which is the
    /// order they write their timestamps in (ADR-0053).
    pub(super) fn pass_names(&self, windows: &[(WindowId, wgpu::TextureView)]) -> Vec<Ran> {
        self.ran(windows)
            .flat_map(|(frame, walk)| {
                walk.specs().iter().map(move |spec| Ran { frame, pass: spec.name, label: spec.label.clone() })
            })
            .collect()
    }

    /// Records every frame on `encoder` in the order it runs them, a frame that ends on a window drawing into that
    /// window's frame among `windows`, each pass writing its timestamps to `stamps` in the order they run when the
    /// frames are timed, and each draw counted into `tally` (ADR-0025, ADR-0053, ADR-0055). Every frame is walked
    /// first, each call recorded for picking, and the calls' buffer fitted on `gpu` to every record and written, before
    /// any draw is recorded, so each draw binds a record the buffer holds. Answers the ids of the dispatches that run
    /// once that it recorded, which run once these commands are submitted, each probed window's stacks copied on
    /// `encoder` to read back, and how many draws were refused, past the most calls a buffer holds.
    #[cfg(test)]
    pub(super) fn run_all(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        gpu: (&wgpu::Device, &wgpu::Queue),
        windows: &[(WindowId, wgpu::TextureView)],
        stamps: Option<u32>,
        tally: &mut Tally,
    ) -> (Vec<u64>, Vec<Stacks>, usize) {
        let mut captures = Vec::new();
        let mut captured = Vec::new();

        self.run_all_capturing(encoder, gpu, windows, stamps, tally, &mut captures, &mut captured)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_all_capturing(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        gpu: (&wgpu::Device, &wgpu::Queue),
        windows: &[(WindowId, wgpu::TextureView)],
        stamps: Option<u32>,
        tally: &mut Tally,
        captures: &mut Vec<InlineTargetCapture>,
        captured: &mut Vec<CapturedTarget>,
    ) -> (Vec<u64>, Vec<Stacks>, usize) {
        let (device, queue) = gpu;
        let prepared_slots = self.prepare_active_slots(device, windows);
        let mut picking = self.picking(queue, windows);
        let issued = self.issue_all(windows, &mut picking);
        let recorded = self.picker.bound(gpu, picking);
        let mut once = Vec::new();
        for frame in issued {
            let stepped = recorded.group(frame.frame);
            let slots = prepared_slots
                .iter()
                .find_map(|(prepared, views)| (*prepared == frame.frame).then_some(views.as_slice()))
                .unwrap_or(&[]);
            once.extend(self.run(device, encoder, frame, slots, stamps, (tally, stepped), captures, captured));
        }

        let past = recorded.past();
        let (calls, probed) = recorded.finish();
        self.picker.keep(calls);
        let stacks = probed.into_iter().map(|framed| framed.copied(device, encoder)).collect();
        drop(prepared_slots);
        if self.scratch.sweep() {
            self.mark_queue_release();
        }

        (once, stacks, past)
    }

    /// Borrows transient scratch targets and updates pass read bind groups for every frame that will execute in this
    /// `Render` cycle, in execution order (offscreen frames first, then shown window main frames).
    fn prepare_active_slots(
        &mut self,
        device: &wgpu::Device,
        windows: &[(WindowId, wgpu::TextureView)],
    ) -> Vec<(Frame, Vec<wgpu::TextureView>)> {
        self.scratch.begin_cycle();
        let mut prepared = Vec::new();
        for &id in &self.order {
            if !self.frames.get(id).is_some_and(Walk::should_run) {
                continue;
            }
            let scratch = &mut self.scratch;
            let mut slot_entry = None;
            self.frames.change(id, |walk| {
                let frame = walk.frame(id);
                let views = walk.prepare(device, scratch, frame);
                slot_entry = Some((frame, views));
            });
            if let Some(entry) = slot_entry {
                prepared.push(entry);
            }
        }
        for windowed in &mut self.windows {
            if !windows.iter().any(|(window, _)| *window == windowed.window) {
                continue;
            }
            let frame = Frame::Main(windowed.window);
            let scratch = &mut self.scratch;
            let views = match windowed.main {
                super::frames::Main::Own => windowed.own.prepare(device, scratch, frame),
                super::frames::Main::Made(id) => {
                    let mut views = None;
                    self.frames.change(id, |walk| {
                        views = Some(walk.prepare(device, scratch, frame));
                    });
                    views.unwrap_or_else(|| windowed.own.prepare(device, scratch, frame))
                }
            };
            prepared.push((frame, views));
        }

        prepared
    }

    /// Every frame a `Render` that draws into `windows` runs, in the order it runs them, walked and issued before any
    /// of it is recorded, each call recorded into `picking`: a frame that ends on a window with none among them is not
    /// issued, though its passes keep their places among the `Render`'s.
    pub(super) fn issue_all<'a>(
        &'a self,
        windows: &'a [(WindowId, wgpu::TextureView)],
        picking: &mut Picking,
    ) -> Vec<FrameIssued<'a>> {
        let mut first = 0;
        let mut issued = Vec::new();
        for (frame, walk) in self.ran(windows) {
            let at = first;
            first += walk.passes();
            let Some(end) = walk.end(windows) else {
                continue;
            };
            picking.enter(frame);
            let mut drawn = 0;
            let mut steps = Vec::new();
            for (pass, step) in walk.steps() {
                let Step::Draw { into, depth, fits, picking: pass_picking, label, .. } = step else {
                    steps.push(Vec::new());
                    continue;
                };
                let (attachment_size, scale_target) = if let Some(first) = into.first() {
                    match (first.target, end) {
                        (Target::End, TargetEnd::View(view)) => {
                            ([view.texture().width(), view.texture().height()], Target::End)
                        }
                        (Target::End, TargetEnd::Compute) => {
                            steps.push(Vec::new());
                            continue;
                        }
                        (Target::Texture(target), _) => {
                            let resolved = walk.resolved_size(Target::Texture(target));
                            ([resolved.width, resolved.height], Target::Texture(target))
                        }
                    }
                } else {
                    match *depth {
                        DepthUse::Write(Target::End) | DepthUse::Test(Target::End) => match end {
                            TargetEnd::View(view) => ([view.texture().width(), view.texture().height()], Target::End),
                            TargetEnd::Compute => {
                                steps.push(Vec::new());
                                continue;
                            }
                        },
                        DepthUse::Write(Target::Texture(target)) | DepthUse::Test(Target::Texture(target)) => {
                            let resolved = walk.resolved_size(Target::Texture(target));
                            ([resolved.width, resolved.height], Target::Texture(target))
                        }
                        DepthUse::Off => {
                            steps.push(Vec::new());
                            continue;
                        }
                    }
                };
                let picked = *pass_picking == PassPicking::Picked;
                let pass_index = if picked {
                    let index = drawn;
                    drawn += 1;
                    index
                } else {
                    0
                };
                let in_pass = InPass {
                    at: pass_index,
                    pass,
                    pass_label: label.clone(),
                    picked,
                    tests_depth: *depth != DepthUse::Off,
                    scale: walk.scale_of(scale_target),
                    size: attachment_size,
                    per_pixel: walk.per_pixel(),
                };
                steps.push(self.issue((frame, pass), fits, (picking, &in_pass)));
            }
            issued.push(FrameIssued { frame, walk, end, first: at, steps });
        }

        issued
    }

    /// Records into `recording` every dispatch of `joined`, a compute pass's dispatches as
    /// [`computed`](Self::computed) answers them, in order, setting a pipeline only where the dispatch run before used
    /// another compute program, the targets the pass reads bound at group 0 through `read` when it reads any. Answers
    /// the ids of those that run once that it recorded.
    pub(super) fn compute(
        recording: &mut wgpu::ComputePass<'_>,
        joined: Vec<(u64, &Dispatching)>,
        read: &ReadGroup,
    ) -> Vec<u64> {
        let once = joined.iter().filter(|(_, dispatch)| dispatch.runs == Runs::Once).map(|(id, _)| *id).collect();
        // The targets it reads are bound once, for every compute program dispatched in it, which lists nothing in
        // group 0.
        let reads = !read.reads.is_empty();
        if reads {
            recording.set_bind_group(0, read.bind_group(), &[]);
        }
        let mut pipeline = 0;
        for (_, dispatch) in joined {
            // Ids begin at one, so no compute program's is the zero it begins from.
            if pipeline != dispatch.compute {
                recording.set_pipeline(&dispatch.pipeline);
                pipeline = dispatch.compute;
            }
            for (group, bound) in dispatch.groups.each() {
                recording.set_bind_group(group, bound, &[]);
            }
            match &dispatch.running {
                Running::Workgroups([x, y, z]) => recording.dispatch_workgroups(*x, *y, *z),
                Running::Indirect { buffer, at } => recording.dispatch_workgroups_indirect(buffer, *at),
            }
        }

        once
    }

    /// Each dispatch run in the compute pass `pass` of `frame`, which reads targets as `reads` says, under its id, in the order it runs: as the lists walked
    /// from the frame's roots name them, each in its list's order, each child's where its parent calls it, whether it
    /// runs until released or once (ADR-0055). One no list walked names is not run, and neither is one held, as it
    /// writes what another writes in a frame it is in no order with.
    pub(super) fn computed(&self, (frame, pass): (Frame, PassName), reads: &[Read]) -> Vec<(u64, &Dispatching)> {
        self.lists
            .walk(self.roots(frame))
            .filter_map(|walking| match *walking.entry {
                Listed::Run(id) => self.dispatches.get(id).map(|dispatch| (id, dispatch)),
                Listed::Draw { .. }
                | Listed::Call { .. }
                | Listed::Hit { .. }
                | Listed::Shift { .. }
                | Listed::Unshift
                | Listed::Keys { .. } => None,
            })
            .filter(|(id, dispatch)| {
                let joins = dispatch.runs_in(frame, pass, reads);
                let held = self.held.contains(id);
                joins && !held
            })
            .collect()
    }

    /// Releases each dispatch of `once`, which runs once and ran in a cycle whose commands are submitted, taking it
    /// out of its maker's list, and orders the frames again without it.
    pub(super) fn ran_once(&mut self, once: &[u64]) {
        for dispatch in once {
            self.dispatched_once(*dispatch);
        }
        self.reorder();
    }

    /// Releases the dispatch `dispatch`, which ran once or never will, taking it out of its maker's list as a release
    /// by its maker does.
    pub(super) fn dispatched_once(&mut self, dispatch: u64) {
        if let Some(maker) = self.dispatches.maker(dispatch) {
            self.dispatches.forget(dispatch);
            self.lists.released(dispatch, maker);
        }
    }

    /// Releases each dispatch that runs once whose frame is gone for good, and answers each beside why it never ran:
    /// the window whose main frame it joined closed, or the frame that ends on a texture it joined was released. A
    /// window's main frame replaced by one without its pass is not gone: the dispatch waits for a frame with it.
    pub(super) fn unjoined(&mut self) -> Vec<(u64, Unrun)> {
        let unjoined: Vec<(u64, Unrun)> = self
            .dispatches
            .iter()
            .filter(|(_, dispatch)| dispatch.runs == Runs::Once)
            .filter_map(|(id, dispatch)| {
                let why = match dispatch.frame {
                    Frame::Main(window) => self.windowed(window).is_none().then_some(Unrun::Closed),
                    Frame::Texture(frame) | Frame::Compute(frame) => {
                        self.frames.get(frame.id).is_none().then_some(Unrun::Released)
                    }
                };
                why.map(|why| (id, why))
            })
            .collect();
        if unjoined.is_empty() {
            return unjoined;
        }
        for (dispatch, _) in &unjoined {
            self.dispatched_once(*dispatch);
        }
        self.reorder();

        unjoined
    }

    /// Each draw of the pass `pass` of `frame`, whose programs are made against `fits`, as the walk issues it, before
    /// any is recorded, in the order [`drawn`](Self::drawn) answers: each draw cut to its list's clip, scaled to the
    /// pass's target as `in_pass` says, a draw cut to nothing not issued, and given its call's offset, which moves it
    /// to its list's origin, its call and each hit numbered into `picking` and keyed by the pass (ADR-0055). A draw
    /// past the most calls a buffer holds is refused, counted by `picking`, and not issued.
    pub(super) fn issue(
        &self,
        (frame, pass): (Frame, PassName),
        fits: &Fits,
        (picking, in_pass): (&mut Picking, &InPass),
    ) -> Vec<IssuedDraw<'_>> {
        let mut draws = Vec::new();
        for issued in self.drawn((frame, pass), fits) {
            let (owner, entry, drawable, picks, within, actor_origin) = match issued {
                Issued::Draw { owner, entry, drawable, picks, within, actor_origin } => {
                    (owner, entry, drawable, picks, within, actor_origin)
                }
                Issued::Hit { owner, entry, rect, picks, origin, actor_origin } => {
                    let source = EntrySource { meta: self.lists.meta(owner), entry, actor_origin };
                    picking.hit(rect, picks, source, origin, in_pass);
                    continue;
                }
            };
            let Cut::Pixels { x, y, width, height } = within.clip.pixels(in_pass.scale, in_pass.size) else {
                continue;
            };
            let source = EntrySource { meta: self.lists.meta(owner), entry, actor_origin };
            let Ok(offset) = picking.call(picks, source, within.origin, in_pass) else {
                continue;
            };
            draws.push(IssuedDraw { drawable, scissor: [x, y, width, height], offset });
        }

        draws
    }

    /// Records into `recording` each draw of a pass as the walk issued it, `draws`, in a pass that uses depth as `depth`
    /// says, setting a pipeline only where the placement drawn before used another program, with the targets the pass
    /// reads bound at group 0 through `read` when it reads any. A placed text is drawn with the glyph program's
    /// pipeline for the pass. Each draw is cut to its scissor, counted into `tally`, and binds the picking step through
    /// `stepped` at its call's offset, which moves it to its list's origin (ADR-0055).
    pub(super) fn draw(
        &self,
        recording: &mut wgpu::RenderPass<'_>,
        draws: Vec<IssuedDraw<'_>>,
        (depth, read): (DepthUse, &ReadGroup),
        (tally, stepped): (&mut Tally, &wgpu::BindGroup),
    ) {
        // The targets it reads are bound once, for every program that joins it, which lists nothing in group 0.
        let reads = !read.reads.is_empty();
        if reads {
            recording.set_bind_group(0, read.bind_group(), &[]);
        }
        let mut pipeline = 0;
        for IssuedDraw { drawable, scissor: [x, y, width, height], offset } in draws {
            recording.set_scissor_rect(x, y, width, height);
            let (placement, join) = match drawable {
                Drawable::Mesh(placement, join) => (placement, join),
                Drawable::Text(placed, join) => {
                    self.text.draw(recording, (placed, join), depth, tally, (stepped, offset));
                    // The next mesh drawn sets its own pipeline, as no program's id is zero.
                    pipeline = 0;
                    continue;
                }
            };
            let count = match &placement.drawing {
                Drawing::Count(count) => Count::Given(*count),
                Drawing::Records { instances, length: Length::Live, .. } => {
                    Count::Given(self.instances.get(*instances).map_or(0, |made| made.held.length))
                }
                Drawing::Records { length: Length::Last(length), .. } => Count::Given(*length),
                Drawing::Indirect { buffer, at } => Count::Held { buffer, at: *at },
            };
            if matches!(count, Count::Given(0)) {
                continue;
            }
            // Ids begin at one, so no program's is the zero it begins from.
            if pipeline != join.program {
                recording.set_pipeline(&join.pipeline);
                pipeline = join.program;
            }
            for (group, bound) in join.groups.each() {
                recording.set_bind_group(group, bound, &[]);
            }
            if let PickingGroup::Bound(group) = join.picking {
                recording.set_bind_group(group, stepped, &[offset]);
            }
            recording.set_vertex_buffer(0, placement.vertices.slice(..));
            if let Drawing::Records { buffer, .. } = &placement.drawing {
                recording.set_vertex_buffer(1, buffer.slice(..));
            }
            recording.set_index_buffer(placement.indices.slice(..), wgpu::IndexFormat::Uint32);
            match count {
                Count::Given(count) => {
                    recording.draw_indexed(0..placement.index_count, 0, 0..count);
                    tally.draw(stats::triangles(placement.index_count, count));
                }
                Count::Held { buffer, at } => {
                    recording.draw_indexed_indirect(buffer, at);
                    tally.draw(0);
                }
            }
        }
    }

    /// Each placement drawn in the pass `pass` of `frame`, whose programs are made against `fits`, with its join of the
    /// pass, in the order it is drawn: the lists walked from the frame's roots, each in its order, each child drawn
    /// where its parent calls it, where its parent's call places it, meshes and texts alike, with each hit listed in
    /// the pass in its place (ADR-0031, ADR-0052, ADR-0055). A join of another shape, or reading other targets, is not
    /// drawn, and neither is a placement no list walked holds.
    pub(super) fn drawn(&self, (frame, pass): (Frame, PassName), fits: &Fits) -> Vec<Issued<'_>> {
        self.lists.walk(self.roots(frame)).filter_map(|walking| self.issued(walking, (frame, pass), fits)).collect()
    }

    /// What the entry `walking` reaches issues in the pass `pass` of `frame`, whose programs are made against `fits`:
    /// its placement's join drawn there, where its list is, or itself, a hit listed there, its rect moved to its
    /// list's origin and cut to its list's clip; none when it neither draws nor is hit there.
    pub(super) fn issued<'a>(
        &'a self,
        walking: Walking<'a>,
        (frame, pass): (Frame, PassName),
        fits: &Fits,
    ) -> Option<Issued<'a>> {
        let Walking { owner, entry, within, actor_origin } = walking;
        match entry {
            Listed::Draw { placement, entry, picks } => {
                let drawable = self.listed_in(*placement, (frame, pass), fits)?;
                Some(Issued::Draw { owner, entry: *entry, drawable, picks, within, actor_origin })
            }
            Listed::Hit { frame: hit, pass: hit_pass, rect, entry, picks } => {
                let is_here = *hit == frame && *hit_pass == pass;
                is_here.then_some(Issued::Hit {
                    owner,
                    entry: *entry,
                    rect: within.cut(*rect),
                    picks,
                    origin: within.origin,
                    actor_origin,
                })
            }
            Listed::Run(_) | Listed::Call { .. } | Listed::Shift { .. } | Listed::Unshift | Listed::Keys { .. } => None,
        }
    }

    /// The placement `placement`, of a mesh or of a text, with its join drawn in the pass `pass` of `frame`, whose
    /// programs are made against `fits`: none when it does not join the pass, or is of another shape.
    /// The placement is kept, as a release takes it out of its maker's list in the release's turn.
    pub(super) fn listed_in(
        &self,
        placement: u64,
        (frame, pass): (Frame, PassName),
        fits: &Fits,
    ) -> Option<Drawable<'_>> {
        if let Some(made) = self.placements.get(placement) {
            let join = made.joins.iter().find(|join| join.draws_in(frame, pass, fits))?;
            return Some(Drawable::Mesh(made, join));
        }
        let placed = self.text.placed().get(placement)?;
        let join = placed.joins().iter().find(|join| join.draws_in(frame, pass, fits))?;

        Some(Drawable::Text(placed, join))
    }
}

/// What a pass issues in its order, each as the pointer reaches it: a placement's join drawn where its list is, or a
/// hit, which draws nothing, over its rect in the window's pixels, its list's origin at `origin` (ADR-0055).
pub(super) enum Issued<'a> {
    Draw { owner: ActorId, entry: u32, drawable: Drawable<'a>, picks: &'a Picks, within: Within, actor_origin: Vec2 },
    Hit { owner: ActorId, entry: u32, rect: Rect2, picks: &'a Picks, origin: Vec2, actor_origin: Vec2 },
}

/// One draw of a pass as the walk issued it, before it is recorded: what it draws, the pixels of its pass's target it is
/// cut to, `[x, y, width, height]`, and the offset of its call, whose record moves it to its list's origin.
pub(super) struct IssuedDraw<'a> {
    drawable: Drawable<'a>,
    scissor: [u32; 4],
    offset: u32,
}

/// A queued `ReadFrameTarget` request matched to a running frame and pass for inline capture before its physical slot
/// is overwritten or its unread depth store is discarded (ADR-0048).
struct InlineTargetCapture {
    read: u64,
    frame: Frame,
    target: u32,
    capture_pass: usize,
    kind: TargetKind,
    region: Region,
}

/// A completed inline target copy recorded during `run_all_capturing`, paired with its read id.
struct CapturedTarget {
    read: u64,
    reading: Reading,
}

/// A frame of a `Render` as the walk issued it, before any of it is recorded: the frame, its walk, the view it ends
/// on, the place of its first pass among the `Render`'s, and the draws of each of its passes, in order, none for a
/// pass that draws nothing.
pub(super) struct FrameIssued<'a> {
    frame: Frame,
    walk: &'a Walk,
    end: TargetEnd<'a>,
    first: u32,
    steps: Vec<Vec<IssuedDraw<'a>>>,
}

/// One placement's join drawn in a pass: a mesh's, or a text's.
pub(super) enum Drawable<'a> {
    Mesh(&'a Placement, &'a Joined),
    Text(&'a PlacedText, &'a TextJoined),
}

/// How many instances a placement draws at a frame: a count known to the CPU, or as many as the five words of
/// `buffer` from the byte `at` hold, read by the GPU.
pub(super) enum Count<'a> {
    Given(u32),
    Held { buffer: &'a wgpu::Buffer, at: u64 },
}

/// The most passes a timed frame writes timestamps for: two queries each, capped at WebGPU's query set limit.
pub(super) const MOST_TIMED_PASSES: u32 = wgpu::QUERY_SET_MAX_QUERIES / 2;

/// The most idle timestamp readback buffers kept to reuse across timed frames.
pub(super) const SPARE_STAMP_READS: usize = 4;

/// The query set and buffers reused across timed frames (ADR-0053): made the first time a frame is timed and grown
/// when a frame runs more passes than it holds, up to [`MOST_TIMED_PASSES`].
pub(super) enum StampPool {
    Unmade,
    Ready(Stamps),
}

impl StampPool {
    /// Ensures room for at least `passes` passes, capped at [`MOST_TIMED_PASSES`], reusing what was made when it
    /// already holds that many, and answers how many passes this frame writes timestamps for: zero when `passes` is
    /// zero.
    pub(super) fn prepare(&mut self, device: &wgpu::Device, passes: u32) -> u32 {
        let timed = passes.min(MOST_TIMED_PASSES);
        if timed == 0 {
            return 0;
        }
        let fits = matches!(self, Self::Ready(stamps) if stamps.capacity >= timed);
        if !fits {
            let capacity = timed.next_power_of_two().min(MOST_TIMED_PASSES);
            *self = Self::Ready(Stamps::new(device, capacity));
        }

        timed
    }

    /// Where the pass `at`, counted from zero, writes its timestamps when it is among the `passes` timed this frame:
    /// the first as it begins, the second as it ends. None past `passes` or when no query set is made.
    pub(super) const fn writes(&self, at: u32, passes: u32) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let Self::Ready(stamps) = self else {
            return None;
        };
        let within = at < passes && at < stamps.capacity;
        if !within {
            return None;
        }

        Some(wgpu::RenderPassTimestampWrites {
            query_set: &stamps.set,
            beginning_of_pass_write_index: Some(2 * at),
            end_of_pass_write_index: Some(2 * at + 1),
        })
    }

    /// Where the compute pass `at`, counted from zero, writes its timestamps, as a pass that draws does. None past
    /// `passes` or when no query set is made.
    pub(super) const fn compute_writes(&self, at: u32, passes: u32) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        let Self::Ready(stamps) = self else {
            return None;
        };
        let within = at < passes && at < stamps.capacity;
        if !within {
            return None;
        }

        Some(wgpu::ComputePassTimestampWrites {
            query_set: &stamps.set,
            beginning_of_pass_write_index: Some(2 * at),
            end_of_pass_write_index: Some(2 * at + 1),
        })
    }

    /// Resolves the `passes` timed passes' timestamps and copies their bytes into a staging buffer the chassis can
    /// map, recorded on `encoder` after the passes, each tick `period` nanoseconds, named for subscribers as `named`
    /// says. None when `passes` is zero or no query set is made.
    pub(super) fn resolve(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        passes: u32,
        period: f32,
        named: Named,
    ) -> Option<Reading> {
        let Self::Ready(stamps) = self else {
            return None;
        };
        let timed = passes.min(stamps.capacity);
        if timed == 0 {
            return None;
        }
        let queries = 2 * timed;
        let bytes = u64::from(queries) * u64::from(wgpu::QUERY_SIZE);
        let read = stamps.take_read(device);
        encoder.resolve_query_set(&stamps.set, 0..queries, &stamps.resolved, 0);
        encoder.copy_buffer_to_buffer(&stamps.resolved, 0, &read, 0, bytes);
        let length = usize::try_from(bytes).unwrap_or(usize::MAX);

        Some(Reading::Stamps { buffer: read, bytes: length, period, named })
    }

    /// Keeps `buffer` to reuse on a later timed frame when it still matches the current resolve buffer's size and the
    /// pool is below its cap; otherwise drops it.
    pub(super) fn give_back(&mut self, buffer: wgpu::Buffer) {
        let Self::Ready(stamps) = self else {
            return;
        };
        let reusable = buffer.size() == stamps.resolved.size() && stamps.reads.len() < SPARE_STAMP_READS;
        if reusable {
            stamps.reads.push(buffer);
        }
    }
}

/// The timestamps timed frames' passes write as each begins and ends: where the GPU writes them, where it resolves
/// them to, the readback buffers returned once mapped to reuse, and how many passes they hold, up to
/// [`MOST_TIMED_PASSES`].
pub(super) struct Stamps {
    pub(super) set: wgpu::QuerySet,
    pub(super) resolved: wgpu::Buffer,
    pub(super) reads: Vec<wgpu::Buffer>,
    pub(super) capacity: u32,
}

impl Stamps {
    /// Room for the timestamps of `capacity` passes, two each, clamped to `1..=MOST_TIMED_PASSES`.
    pub(super) fn new(device: &wgpu::Device, capacity: u32) -> Self {
        let capacity = capacity.clamp(1, MOST_TIMED_PASSES);
        let count = 2 * capacity;
        let set =
            device.create_query_set(&wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count });
        let bytes = u64::from(count) * u64::from(wgpu::QUERY_SIZE);
        let resolved = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        Self { set, resolved, reads: Vec::new(), capacity }
    }

    /// A staging buffer of the resolve buffer's size for the chassis to map: one returned from an earlier frame when
    /// one is idle, or a new one.
    pub(super) fn take_read(&mut self, device: &wgpu::Device) -> wgpu::Buffer {
        self.reads.pop().unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: self.resolved.size(),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
    }
}

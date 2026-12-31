//! Windows, render frames, target resizing, surface changes, and pass graph ordering.

use super::picking::Probing;
use super::readback::{owed_by, take_inspects_by_window, take_pending_target_reads_by_window};
use super::render::log_held;
use super::resources::{Origin, Stages, Texture, TextureKind};
use super::walk;
use super::walk::{End, Making, ReadGroup, Walk};
use super::{Kept, Renderer};
use crate::host::check::dispatch;

use crate::frame::{
    CreateFrame, Does, Ends, Frame, FrameId, FrameRefused, Framed, Load, PassRefused, RunFrameOnce, SetFramePaused,
    ShapeOf, Shaped, Size, Target, TargetKind,
};
use crate::host::check::frame::{self, EffectReads, EndFormat, Holds};

use crate::host::check::placement::Finds;
use crate::host::made::{Owned, Weighed, Weighs, reweighed};
use crate::pass::PassName;

use crate::inspect::Inspected;
use crate::program::{Access, ProgramId};
use crate::readback::{Pixels, ReadRefused, Region, TargetPixels};
use crate::shape::{ColourFormat, DepthFormat, Samples};
use crate::surface::Surfaced;
use crate::texture::{TextureFormat, TextureId};
use aethereal_actor::{Fault, Level, Turn, path};
use aethereal_data::ActorId;
use aethereal_window::{KeysEntry, SubscribeProbes, Window, WindowId};
use std::mem;

/// A window the renderer draws to: the window, the format of its surface, the renderer's own main frame of it, `own`,
/// which frame is its main frame, `main`, the last frame drawn onto it, kept, its probes, and the `Keys` entries its
/// actor was last sent, the last called first (ADR-0055).
/// Whether a window is shown, as its chassis last said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shown {
    /// Shown, at a size: it is handed frames to draw.
    Shown,
    /// Hidden, minimised, covered whole, or of no size: it is handed no frame.
    Hidden,
}

pub(super) struct Windowed {
    pub(super) window: WindowId,
    pub(super) format: ColourFormat,
    pub(super) shown: Shown,
    pub(super) own: Walk,
    pub(super) main: Main,
    pub(super) last: Last,
    pub drawn_once: bool,
    pub(super) probing: Probing,
    pub(super) keys: Vec<KeysEntry>,
}

/// The last frame drawn onto a window, kept so it is read while no frame is drawn, as under a held clock (ADR-0045).
/// One texture, made at the frame's size and format and copied into each `Render`, made again only when either
/// changes.
pub(super) enum Last {
    /// None is kept: the window has not been drawn onto, or its surface cannot be copied from.
    Undrawn,
    Kept(wgpu::Texture),
}

impl Last {
    /// Copies `frame`, just drawn, into the texture kept, made again when it is not of the frame's size and format, on
    /// `encoder`. A frame that cannot be copied from keeps nothing.
    pub(super) fn keep(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::Texture) {
        let copyable = frame.usage().contains(wgpu::TextureUsages::COPY_SRC);
        if !copyable {
            *self = Self::Undrawn;
            return;
        }
        let fits = match self {
            Self::Kept(kept) => kept.size() == frame.size() && kept.format() == frame.format(),
            Self::Undrawn => false,
        };
        if !fits {
            *self = Self::Kept(device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: frame.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: frame.format(),
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            }));
        }
        let Self::Kept(kept) = self else {
            return;
        };
        encoder.copy_texture_to_texture(frame.as_image_copy(), kept.as_image_copy(), frame.size());
    }
}

impl Windowed {
    /// The window `window`, whose surface is of `format`, drawn by the renderer's own main frame of it until an actor
    /// makes one in its place.
    ///
    /// # Errors
    ///
    /// Why the renderer's own main frame of it was refused.
    pub(super) fn new(device: &wgpu::Device, window: WindowId, format: ColourFormat) -> Result<Self, FrameRefused> {
        // Made again at the first frame's size, as for each frame of a new size.
        let own = Walk::new(
            device,
            CreateFrame::own(window),
            (End::Window(window), Some(EndFormat::Colour(format))),
            Size::PIXEL,
            effectless,
        )
        .map_err(|(pass, why)| FrameRefused::Pass { pass, why })?;

        Ok(Self {
            window,
            format,
            shown: Shown::Shown,
            own,
            main: Main::Own,
            last: Last::Undrawn,
            drawn_once: false,
            probing: Probing::new(device),
            keys: Vec::new(),
        })
    }
}

/// Which frame is a window's main frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Main {
    /// The renderer's own.
    Own,
    /// The frame an actor made, under this id.
    Made(u64),
}

/// Validated metadata for reading back a frame's target region (ADR-0048).
pub struct CopyableTarget {
    pub kind: TargetKind,
    pub region: Region,
    /// `Some` when the target's contents remain intact from the last `Render` and may be copied at once; `None` when
    /// inline capture on the next `Render` is required.
    pub texture: Option<wgpu::Texture>,
}

/// A window's previous main frame displaced by a frame step, held until a [`CreateBundle`](crate::bundle::CreateBundle)
/// commits or rolls back.
pub struct ReplacedMain {
    window: WindowId,
    previous: PreviousMain,
}

/// What a window's main frame was before a frame step replaced it.
enum PreviousMain {
    Own,
    Made { id: u64, owner: ActorId, walk: Box<Walk> },
}

impl Renderer {
    pub(crate) fn handle_shape_of(&mut self, of: ShapeOf, turn: &mut Turn<'_, Self>) -> Result<Shaped, Fault> {
        let kept = turn.open(&mut self.kept)?;
        let shaped = match kept.pass(of.frame, of.pass) {
            Ok(fits) => Shaped::Shape(fits.shape),
            Err(why) => Shaped::Refused(why),
        };

        Ok(shaped)
    }

    pub(crate) fn handle_create_frame(
        &mut self,
        create: CreateFrame,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Framed, Fault> {
        let by = turn.sender().id();
        let device = turn.open(&mut self.gpu)?.device().clone();
        let kept = turn.open(&mut self.kept)?;
        let checked = kept.may_make(create.ends, by).and_then(|()| frame::check(&create, &*kept));
        if let Err(why) = checked {
            return Ok(Framed::Refused(why));
        }

        let framed = self.kept_for(turn, |kept, maker| {
            let framed = kept.frame(&device, create, maker);
            if framed.is_ok() {
                kept.mark_dirty();
            }
            framed
        })?;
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

        Ok(framed.unwrap_or_else(Framed::Refused))
    }

    /// Leaves a frame out of each `Render`, or has it run again, when the teller made it (ADR-0025).
    pub fn handle_set_frame_paused(&mut self, set: SetFramePaused, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let kept = turn.open(&mut self.kept)?;
        let paused = kept.frames.owned(set.frame.id, by, |walk| walk.set_paused(set.is_paused));
        match paused {
            // What is shown stays as it is until a paused frame runs again.
            Owned::Mine(true) if set.is_paused => {}
            Owned::Mine(true) => kept.mark_dirty(),
            Owned::Mine(false) => turn.log(Level::Warn, format_args!("{set:?} changes nothing: it ends on a window")),
            Owned::NotOwner => turn.log(Level::Warn, format_args!("{set:?} changes nothing: another made it")),
            Owned::Unknown => turn.log(Level::Warn, format_args!("{set:?} changes nothing: no such frame")),
        }

        Ok(())
    }

    /// Arms an offscreen frame to run on the next executed `Render` and pause itself once submitted (ADR-0025).
    pub fn handle_run_frame_once(&mut self, run: RunFrameOnce, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id();
        let kept = turn.open(&mut self.kept)?;
        let armed = kept.frames.owned(run.frame.id, by, Walk::run_once);
        match armed {
            Owned::Mine(true) => kept.mark_dirty(),
            Owned::Mine(false) => turn.log(Level::Warn, format_args!("{run:?} changes nothing: it ends on a window")),
            Owned::NotOwner => turn.log(Level::Warn, format_args!("{run:?} changes nothing: another made it")),
            Owned::Unknown => turn.log(Level::Warn, format_args!("{run:?} changes nothing: no such frame")),
        }

        Ok(())
    }

    /// What the chassis said of a window it opened or closed while the program runs, brought from the source to itself:
    /// a window opened is drawn to from the next `Render` it is handed a frame for, by the renderer's own main frame of
    /// it, and its probes are asked for, and a window closed has its main frame dropped, with the targets made for it,
    /// so what joined only that frame is drawn nowhere until its maker releases it (ADR-0027).
    pub(crate) fn handle_surfaced(&mut self, surfaced: Surfaced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let brought = turn.sender().id() == turn.me().id();
        if !brought {
            turn.log(
                Level::Warn,
                format_args!("{surfaced:?} was not acted on: only the chassis makes a window's surface"),
            );
            return Ok(());
        }
        let device = turn.open(&mut self.gpu)?.device().clone();
        let kept = turn.open(&mut self.kept)?;
        match surfaced {
            Surfaced::Opened { window, format } => {
                if kept.windowed(window).is_some() {
                    turn.log(Level::Warn, format_args!("window {window:?} was opened again: it is drawn to already"));
                    return Ok(());
                }
                match Windowed::new(&device, window, format) {
                    Ok(windowed) => {
                        kept.opened(windowed);
                        kept.mark_dirty();
                        turn.to(path::<Window>(window)).send(&SubscribeProbes)?;
                    }
                    Err(why) => turn.log(Level::Error, format_args!("window {window:?} is not drawn to: {why:?}")),
                }
            }
            Surfaced::Closed { window } => {
                let closed = kept.closed(window);
                if closed {
                    kept.mark_dirty();
                }
                let held = kept.reorder_after_release();
                let target_reads = take_pending_target_reads_by_window(&mut kept.pending_targets, window);
                if !closed {
                    turn.log(Level::Warn, format_args!("window {window:?} was closed, and was not drawn to"));
                }
                log_held(turn, &held);
                for read in owed_by(&mut self.owed.frames, window) {
                    turn.answer(read.held, &Pixels::Refused(ReadRefused::Window))?;
                }
                for held in take_inspects_by_window(&mut self.owed.inspects, window) {
                    turn.answer(held, &Inspected::Unshown)?;
                }
                for read in target_reads {
                    for held in owed_by(&mut self.owed.targets, read) {
                        turn.answer(held, &TargetPixels::Refused(ReadRefused::Frame))?;
                    }
                }
                self.tell_unjoined(turn)?;
            }
            Surfaced::Shown { window } => {
                if let Some(windowed) = kept.windowed_mut(window) {
                    windowed.shown = Shown::Shown;
                    kept.mark_dirty();
                }
            }
            Surfaced::Hidden { window } => {
                if let Some(windowed) = kept.windowed_mut(window) {
                    windowed.shown = Shown::Hidden;
                    windowed.probing.clear_inspects();
                }
                let target_reads = take_pending_target_reads_by_window(&mut kept.pending_targets, window);
                for read in owed_by(&mut self.owed.frames, window) {
                    turn.answer(read.held, &Pixels::Refused(ReadRefused::Unshown))?;
                }
                for held in take_inspects_by_window(&mut self.owed.inspects, window) {
                    turn.answer(held, &Inspected::Unshown)?;
                }
                for read in target_reads {
                    for held in owed_by(&mut self.owed.targets, read) {
                        turn.answer(held, &TargetPixels::Refused(ReadRefused::Unshown))?;
                    }
                }
            }
        }

        Ok(())
    }
}

impl Kept {
    /// Drops what the renderer draws to `window` with, which has closed: its own main frame of it, and the frame an
    /// actor made in its place, with what each made for it, as no window's id is given again. Answers whether it drew
    /// to the window.
    pub(super) fn closed(&mut self, window: WindowId) -> bool {
        let Some(at) = self.windows.iter().position(|windowed| windowed.window == window) else {
            return false;
        };
        let closed = self.windows.remove(at);
        self.windows_memory.remove(closed.memory());
        if let Main::Made(id) = closed.main {
            self.frames.forget(id);
        }
        if self.frames.alive() == 0 && self.windows.is_empty() && self.scratch.clear() {
            self.mark_queue_release();
        }

        true
    }

    /// Draws to the window `windowed` from now, opened after those it draws to.
    pub(super) fn opened(&mut self, windowed: Windowed) {
        self.windows_memory.add(windowed.memory());
        self.windows.push(windowed);
    }

    /// The window `window`, as the renderer draws to it: none when it does not.
    pub(super) fn windowed(&self, window: WindowId) -> Option<&Windowed> {
        self.windows.iter().find(|windowed| windowed.window == window)
    }

    /// Mutable access to `window`, as the renderer draws to it: none when it does not.
    pub(super) fn windowed_mut(&mut self, window: WindowId) -> Option<&mut Windowed> {
        self.windows.iter_mut().find(|windowed| windowed.window == window)
    }

    /// The main frame of the window `windowed`.
    pub(super) fn main_of<'a>(&'a self, windowed: &'a Windowed) -> &'a Walk {
        main_of(windowed, &self.frames)
    }

    /// Keeps each frame of `frames`, just drawn onto its window, as the window's last, on `encoder`.
    pub(super) fn keep_last(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frames: &[(WindowId, wgpu::Texture)],
    ) {
        for (window, frame) in frames {
            let windowed = self.windows.iter_mut().find(|windowed| windowed.window == *window);
            if let Some(windowed) = windowed {
                windowed.drawn_once = true;
                reweighed(&mut self.windows_memory, windowed, |windowed| windowed.last.keep(device, encoder, frame));
            }
        }
    }

    /// The main frame of `window`: none when the renderer does not draw to it.
    pub(super) fn main(&self, window: WindowId) -> Option<&Walk> {
        self.windowed(window).map(|windowed| self.main_of(windowed))
    }

    /// The frame `frame` names: a window's main frame, or one kept under its id. None when there is none.
    pub(super) fn walk(&self, frame: Frame) -> Option<&Walk> {
        walk_in(&self.windows, &self.frames, frame)
    }

    /// What the copy of `region`, in the end's pixels, of the target at `target` of `frame` reads: the target's kind,
    /// the region in its pixels, its texture, and whether its physical slot remains preserved after `Render`. Refused
    /// when there is no such frame or target, when the target holds four samples of depth, and when none of the region
    /// is within the end.
    pub(super) fn copyable(&self, frame: Frame, target: u32, region: Region) -> Result<CopyableTarget, ReadRefused> {
        let walk = self.walk(frame).ok_or(ReadRefused::Frame)?;
        let (spec, texture) = walk.copyable_target(target, &self.scratch, frame).ok_or(ReadRefused::Target)?;
        let is_multisampled = spec.samples == Samples::Four && spec.is_depth();
        if is_multisampled {
            return Err(ReadRefused::Multisampled);
        }
        let scaled = region.for_target(walk.size(), spec.size).ok_or(ReadRefused::Outside)?;

        Ok(CopyableTarget { kind: spec.kind, region: scaled, texture })
    }

    /// Fits the main frame of `window` to its window, drawn at `size` this `Render`, and each frame that follows it:
    /// none is fitted when the renderer does not draw to it.
    pub(super) fn fit(&mut self, device: &wgpu::Device, window: WindowId, size: Size) {
        let Some(windowed) = self.windows.iter_mut().find(|windowed| windowed.window == window) else {
            return;
        };
        let made = match windowed.main {
            Main::Own => None,
            Main::Made(id) => self.frames.change(id, |walk| walk.fit(device, size)),
        };
        if made.is_none() {
            reweighed(&mut self.windows_memory, windowed, |windowed| windowed.own.fit(device, size));
        }
        self.follow(device, window, size);
    }

    /// The frames `handed`, each beside its window, in the order of the windows the renderer draws to: a frame handed
    /// for a window it does not draw to is dropped.
    pub(super) fn ordered(&self, mut handed: Vec<(WindowId, wgpu::Texture)>) -> Vec<(WindowId, wgpu::Texture)> {
        let mut ordered = Vec::with_capacity(handed.len());
        for windowed in &self.windows {
            let at = handed.iter().position(|(window, _)| *window == windowed.window);
            if let Some(at) = at {
                ordered.push(handed.swap_remove(at));
            }
        }

        ordered
    }

    /// Notes that the frames `released` are gone, each with the texture it ends on, if any: a window's main frame is
    /// the renderer's own again when it was one of them, and the id of each texture is taken back, as the frames and
    /// placements that read it keep it as it was last drawn (ADR-0025).
    pub(super) fn unframed(&mut self, released: impl IntoIterator<Item = (u64, Option<u64>)>) {
        for (id, texture) in released {
            for windowed in &mut self.windows {
                if windowed.main == Main::Made(id) {
                    windowed.main = Main::Own;
                }
            }
            if let Some(texture) = texture {
                self.textures.forget(texture);
            }
        }
        if self.frames.alive() == 0 && self.windows.is_empty() && self.scratch.clear() {
            self.mark_queue_release();
        }
    }

    /// The end of the frame `id`, made for `maker`: a texture of `size` and `format`, kept as an ordinary texture.
    pub(super) fn end_of(
        &mut self,
        device: &wgpu::Device,
        id: u64,
        size: Size,
        format: TextureFormat,
        maker: ActorId,
    ) -> End {
        let texture = self.ids.next();
        let (made, view) = end_texture(device, size, format);
        let origin = Origin::Frame(id);
        self.textures.keep(
            texture,
            maker,
            Texture { made, view: view.clone(), kind: TextureKind::Colour(format), origin },
        );

        End::Texture { texture, view }
    }

    /// The depth end of the frame `id`, made for `maker`: a single depth texture of `size` and `format`, kept under a
    /// `TextureId` for `BindingKind::DepthTexture` bindings with no colour attachment.
    fn end_depth_of(
        &mut self,
        device: &wgpu::Device,
        id: u64,
        size: Size,
        format: DepthFormat,
        maker: ActorId,
    ) -> Result<End, FrameRefused> {
        let wgpu_format = format.wgpu().ok_or(FrameRefused::Format)?;
        let texture = self.ids.next();
        let (made, view) = end_depth_texture(device, size, wgpu_format);
        let origin = Origin::Frame(id);
        self.textures.keep(
            texture,
            maker,
            Texture { made, view: view.clone(), kind: TextureKind::Depth(format), origin },
        );

        Ok(End::Texture { texture, view })
    }

    /// Fits each frame that follows `window` to it, drawn at `size` this `Render`: one whose size that makes is
    /// another has its texture made again under its id, its targets made again, and the texture bound again wherever
    /// it was bound (ADR-0049).
    pub(super) fn follow(&mut self, device: &wgpu::Device, window: WindowId, size: Size) {
        let resized: Vec<(u64, Size)> = self
            .frames
            .iter()
            .filter_map(|(id, walk)| {
                let (width, height) = walk.follows(window)?;
                let followed = size.divided(width, height);
                (followed != walk.size()).then_some((id, followed))
            })
            .collect();
        for (id, size) in resized {
            let Some(texture) = self.frames.get(id).and_then(Walk::texture) else {
                continue;
            };
            let Some(TextureKind::Colour(format)) = self.textures.get(texture).map(|kept| kept.kind) else {
                continue;
            };
            let (made, view) = end_texture(device, size, format);
            self.textures.change(texture, |kept| {
                kept.made = made;
                kept.view = view.clone();
            });
            self.frames.change(id, |walk| walk.refit(device, size, view.clone()));
            self.rebind(device, texture, &view);
        }
    }

    /// Binds `view` wherever the texture `texture` was bound: by placements, dispatches, and effects.
    pub(super) fn rebind(&mut self, device: &wgpu::Device, texture: u64, view: &wgpu::TextureView) {
        let joins = self.placements.values_mut().flat_map(|placement| &mut placement.joins);
        for join in joins {
            join.groups.rebind(device, texture, view);
        }
        for dispatch in self.dispatches.values_mut() {
            dispatch.groups.rebind(device, texture, view);
        }
        self.frames.change_each(|walk| walk.rebind(device, texture, view));
    }

    /// Checks that `by` may make a frame that ends as `ends` says: only the owner of a window's main frame replaces
    /// it.
    pub(super) fn may_make(&self, ends: Ends, by: ActorId) -> Result<(), FrameRefused> {
        match ends {
            Ends::Window(window) => frame::may_replace(self.owner(window), by),
            Ends::Texture { .. } | Ends::Depth { .. } | Ends::Follows { .. } | Ends::Compute => Ok(()),
        }
    }

    /// Makes the frame `create`, which its check let through, for `maker`: a window's main frame in place of the one
    /// before, which is dropped, or a frame that ends on a texture of its own, kept as an ordinary texture.
    pub(super) fn frame(
        &mut self,
        device: &wgpu::Device,
        create: CreateFrame,
        maker: ActorId,
    ) -> Result<Framed, FrameRefused> {
        self.frame_replacing(device, create, maker).map(|(framed, _)| framed)
    }

    /// Makes the frame `create` for `maker`, returning any displaced window main frame so an atomic bundle can restore
    /// it on rollback.
    pub fn frame_replacing(
        &mut self,
        device: &wgpu::Device,
        create: CreateFrame,
        maker: ActorId,
    ) -> Result<(Framed, Option<ReplacedMain>), FrameRefused> {
        let id = self.ids.next();
        let (end, format, size) = match create.ends {
            Ends::Window(window) => {
                let format = self.windowed(window).ok_or(FrameRefused::Window)?.format;
                (End::Window(window), Some(EndFormat::Colour(format)), Size::PIXEL)
            }
            Ends::Texture { size, format } => {
                (self.end_of(device, id, size, format, maker), Some(EndFormat::Colour(format.colour())), size)
            }
            Ends::Depth { size, format } => {
                (self.end_depth_of(device, id, size, format, maker)?, Some(EndFormat::Depth(format)), size)
            }
            // Made at one pixel and fitted at the first `Render` that draws its window, as a main frame is.
            Ends::Follows { format, .. } => (
                self.end_of(device, id, Size::PIXEL, format, maker),
                Some(EndFormat::Colour(format.colour())),
                Size::PIXEL,
            ),
            Ends::Compute => (End::Compute, None, Size::PIXEL),
        };
        let texture = match end {
            End::Window(_) | End::Compute => None,
            End::Texture { texture, .. } => Some(texture),
        };
        self.sampled(device, create.passes.iter().flat_map(|pass| pass.does.bindings()));
        let walked = Walk::new(device, create, (end, format), size, |making| self.step(device, making));
        let walk = match walked {
            Ok(walk) => walk,
            Err((pass, why)) => {
                if let Some(texture) = texture {
                    self.textures.forget(texture);
                }
                return Err(FrameRefused::Pass { pass, why });
            }
        };
        let made = walk.frame(id);
        self.frames.keep(id, maker, walk);

        let mut displaced = None;
        let framed = if let Some(texture) = texture {
            Framed::Texture { frame: FrameId { id }, texture: TextureId { id: texture } }
        } else {
            // The frame it replaces is the window's no longer: a window has one main frame.
            let shown = self.windows.iter_mut().find(|windowed| made == Frame::Main(windowed.window));
            if let Some(windowed) = shown {
                let window = windowed.window;
                let replaced = mem::replace(&mut windowed.main, Main::Made(id));
                let previous = match replaced {
                    Main::Own => PreviousMain::Own,
                    Main::Made(old_id) => match self.frames.take_any(old_id) {
                        Some((owner, walk)) => PreviousMain::Made { id: old_id, owner, walk: Box::new(walk) },
                        None => PreviousMain::Own,
                    },
                };
                displaced = Some(ReplacedMain { window, previous });
            }
            Framed::Made(FrameId { id })
        };
        self.reorder();

        Ok((framed, displaced))
    }

    /// Restores a window's previous main frame displaced during a rolled-back
    /// [`CreateBundle`](crate::bundle::CreateBundle).
    pub fn restore_main(&mut self, replaced: ReplacedMain) {
        let ReplacedMain { window, previous } = replaced;
        let restored = match previous {
            PreviousMain::Own => Main::Own,
            PreviousMain::Made { id, owner, walk } => {
                self.frames.keep(id, owner, *walk);
                Main::Made(id)
            }
        };
        if let Some(windowed) = self.windowed_mut(window) {
            windowed.main = restored;
        }
    }

    /// Orders offscreen frames (`Texture` and `Compute`) to run each after the frames it reads.
    pub(super) fn reorder(&mut self) {
        let frames: Vec<u64> = self.frames.iter().filter(|(_, walk)| walk.is_offscreen()).map(|(id, _)| id).collect();
        let reads = self.reads();
        self.order = frame::ordered(&frames, &reads);
        let writers: Vec<(u64, Frame, u64)> = self
            .dispatches
            .iter()
            .flat_map(|(id, dispatch)| {
                let storage = dispatch.storage.iter().filter(|(_, access)| *access == Access::Write);
                let textures = dispatch.textures_3d.iter().filter(|(_, access)| *access == Access::Write);
                storage.chain(textures).map(move |(resource, _)| (id, dispatch.frame, *resource))
            })
            .collect();
        self.held = dispatch::unordered(&writers, &reads);
    }

    /// Orders the frames again, as [`reorder`](Self::reorder) does, after something that ordered them went, and
    /// answers each dispatch that ran before and is held now.
    pub(super) fn reorder_after_release(&mut self) -> Vec<u64> {
        let before = self.held.clone();
        self.reorder();

        self.held.iter().filter(|id| !before.contains(id)).copied().collect()
    }

    /// The effect pass the frame `create` does at `making`, made: the effect's pipeline and bind groups, made of what
    /// the frame's check found kept.
    pub(super) fn step(&self, device: &wgpu::Device, making: Making<'_>) -> Result<walk::Effected, PassRefused> {
        let Does::Effect { program, reads, into, bindings } = making.does else {
            return Err(PassRefused::Effect);
        };
        let made = self.programs.get(program.id).ok_or(PassRefused::Effect)?;
        let reads: Vec<u32> = reads
            .iter()
            .map(|read| match read {
                Target::Texture(at) => Ok(*at),
                Target::End => Err(PassRefused::End),
            })
            .collect::<Result<_, _>>()?;
        let layout = made.groups.first().ok_or(PassRefused::Effect)?.clone();
        let read = ReadGroup::new(device, layout, reads);
        let groups = self
            .bind_groups(device, made.groups.get(1..).unwrap_or_default(), bindings, 1)
            .map_err(|why| PassRefused::Bindings { why })?;
        let load = if making.written {
            Load::Keep
        } else {
            Load::Clear
        };

        Ok(walk::Effected { pipeline: made.pipeline.clone(), read, groups, into: *into, load })
    }

    /// Each placement's joins of a window's main frame that it does not draw: those whose pass it has not, or has in
    /// another shape or reading other targets, each as its placement, the window, and the pass it joined.
    pub(super) fn undrawn(&self) -> Vec<(u64, WindowId, PassName)> {
        self.placements
            .iter()
            .flat_map(|(id, placement)| placement.joins.iter().map(move |join| (id, join)))
            .filter_map(|(id, join)| {
                let Frame::Main(window) = join.frame else {
                    return None;
                };
                let drawn = self.main(window)?.fits(join.pass).is_some_and(|fits| fits == join.fits);
                (!drawn).then_some((id, window, join.pass))
            })
            .collect()
    }

    /// Each dispatch that joins a window's main frame and is not run: one whose compute pass it has not, or has reading
    /// other targets, each as the dispatch, the window, and the pass it joined.
    pub(super) fn unrun(&self) -> Vec<(u64, WindowId, PassName)> {
        self.dispatches
            .iter()
            .filter_map(|(id, dispatch)| {
                let Frame::Main(window) = dispatch.frame else {
                    return None;
                };
                let runs = self.main(window)?.computes(dispatch.pass).is_some_and(|reads| reads == dispatch.reads);
                (!runs).then_some((id, window, dispatch.pass))
            })
            .collect()
    }
}

impl Holds for Kept {
    fn window(&self, window: WindowId) -> Option<ColourFormat> {
        self.windowed(window).map(|windowed| windowed.format)
    }

    fn longest(&self) -> u32 {
        self.longest
    }

    fn max_colour_targets(&self) -> u32 {
        self.max_colour_targets
    }

    fn effect(&self, id: ProgramId) -> Option<EffectReads<'_>> {
        let program = self.programs.get(id.id)?;
        let Stages::Effect { reads } = &program.stages else {
            return None;
        };

        Some(EffectReads { reads, bindings: &program.bindings, shape: program.shape })
    }
}

/// An effect pass of the renderer's own main frame, which has none.
pub(super) const fn effectless(_: Making<'_>) -> Result<walk::Effected, PassRefused> {
    Err(PassRefused::Effect)
}

/// A texture a frame ends on, `size` and of `format`, to draw into, bind, and copy from, and its view.
pub(super) fn end_texture(
    device: &wgpu::Device,
    size: Size,
    format: TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let made = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: size.width, height: size.height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: format.wgpu(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = made.create_view(&wgpu::TextureViewDescriptor::default());

    (made, view)
}

/// A depth texture a depth-only frame ends on, `size` and of `format`, to write depth into and sample as
/// `texture_depth_2d`, and its view.
fn end_depth_texture(
    device: &wgpu::Device,
    size: Size,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let made = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: size.width, height: size.height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = made.create_view(&wgpu::TextureViewDescriptor::default());

    (made, view)
}

/// The main frame of `windowed`, among `frames`.
pub(super) fn main_of<'a>(windowed: &'a Windowed, frames: &'a Weighed<Walk>) -> &'a Walk {
    match windowed.main {
        Main::Own => &windowed.own,
        Main::Made(id) => frames.get(id).unwrap_or(&windowed.own),
    }
}

/// The frame `frame` names among `windows` and `frames`: none when there is none.
pub(super) fn walk_in<'a>(windows: &'a [Windowed], frames: &'a Weighed<Walk>, frame: Frame) -> Option<&'a Walk> {
    match frame {
        Frame::Main(window) => windows.iter().find(|windowed| windowed.window == window).map(|w| main_of(w, frames)),
        Frame::Texture(id) => frames.get(id.id).filter(|walk| walk.texture().is_some()),
        Frame::Compute(id) => frames.get(id.id).filter(|walk| walk.is_compute()),
    }
}

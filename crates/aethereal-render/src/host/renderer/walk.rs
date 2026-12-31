//! A frame as the renderer walks it at each `Render`: its description, what each pass does, made, with the shape of
//! each pass that draws and what it reads, and its targets made at the sizes their scales make of its end's.

use super::groups::Groups;
use super::read_layout;
use crate::effect::Read;
use crate::frame::{
    Attachment, CreateFrame, DepthUse, Does, Ends, Frame, FrameId, Load, PassPicking, PassRefused, PassSpec, Scale,
    Size, Target, TargetKind, TargetSpec,
};
use crate::host::check::frame::EndFormat;
use crate::host::check::placement::Fits;
use crate::pass::PassName;
use crate::placement::Resource;
use aethereal_data::Str;

use crate::host::check::stats;
use crate::shape::{ColourFormat, Samples, Shape};

use aethereal_window::WindowId;

/// A frame, checked and made: what it does, where it ends, what each pass does with what it was made with, the
/// textures and the storage its effects bind, and its targets, each of the size its scale makes of its end's as it was
/// last drawn, `size`, with their bytes, counted as they are made (ADR-0053).
pub(super) struct Walk {
    create: CreateFrame,
    end: End,
    steps: Vec<Step>,
    binds: Vec<u64>,
    stored: Vec<(PassName, u64)>,
    textures_3d: Vec<(PassName, u64)>,
    uniforms: Vec<u64>,
    targets: Vec<Image>,
    targets_bytes: u64,
    size: Size,
    dirty: bool,
    pace: Pace,
}

/// Whether a frame runs at each `Render`, as its maker last said (ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pace {
    Running,
    Once,
    Paused,
}

/// One target of a frame, made: one texture, which a pass draws into and a later pass reads, or for a target of
/// floats of four samples, the four a pass draws into and the one each pass that draws into it resolves them into as
/// it ends, which a later pass reads (ADR-0025). A depth of four samples is one texture, never read.
pub(super) enum Image {
    Single(wgpu::TextureView),
    Resolved { samples: wgpu::TextureView, resolved: wgpu::TextureView },
}

impl Image {
    /// What a pass draws into, or tests and writes as its depth.
    pub const fn drawn(&self) -> &wgpu::TextureView {
        match self {
            Self::Single(view) | Self::Resolved { samples: view, .. } => view,
        }
    }

    /// What a pass that draws into it resolves its samples into as it ends: none for one texture.
    pub const fn resolved(&self) -> Option<&wgpu::TextureView> {
        match self {
            Self::Single(_) => None,
            Self::Resolved { resolved, .. } => Some(resolved),
        }
    }

    /// What a later pass reads: the one texture, or the samples resolved.
    pub const fn read(&self) -> &wgpu::TextureView {
        match self {
            Self::Single(view) | Self::Resolved { resolved: view, .. } => view,
        }
    }

    /// The bytes of its textures, the samples and what they resolve into alike (ADR-0053).
    pub fn bytes(&self) -> u64 {
        match self {
            Self::Single(view) => stats::texture_bytes(view.texture()),
            Self::Resolved { samples, resolved } => {
                stats::texture_bytes(samples.texture()) + stats::texture_bytes(resolved.texture())
            }
        }
    }
}

/// Where a frame ends: on its window, into the frame of the window's surface the chassis hands each `Render`, on a
/// texture of its own kept under the id `texture`, or on compute alone with no render target.
pub(super) enum End {
    Window(WindowId),
    Texture { texture: u64, view: wgpu::TextureView },
    Compute,
}

/// The resolved target view of a frame being issued in a `Render` cycle, or `Compute` when the frame has no end view.
#[derive(Clone, Copy)]
pub(super) enum TargetEnd<'a> {
    View(&'a wgpu::TextureView),
    Compute,
}

/// What one pass does, made, with the shape of a pass that draws.
pub(super) enum Step {
    /// The placements that join it draw into `into`, using depth as `depth` says, each with a program made against
    /// `fits`, binding the targets it reads in `read`, bound at group 0 when it reads any.
    Draw { into: Vec<Attachment>, depth: DepthUse, fits: Fits, read: ReadGroup, picking: PassPicking, label: Str },
    /// An effect drawn over the whole of its target.
    Effect { effect: Effected, shape: Shape },
    /// The dispatches that join it run, each of a compute program that reads the targets it reads as `reads` says,
    /// bound at group 0 in `read` when it reads any, and it draws into nothing.
    Compute { reads: Vec<Read>, read: ReadGroup },
}

/// An effect pass, made: the effect's pipeline, the targets it reads bound in its first group, the bind groups of
/// what it binds besides, and what it draws into, beginning from what `load` says.
pub(super) struct Effected {
    pub pipeline: wgpu::RenderPipeline,
    pub read: ReadGroup,
    pub groups: Groups,
    pub into: Target,
    pub load: Load,
}

/// The targets a pass reads, by their places among the frame's targets, and the bind group they are bound in through
/// `layout`, made again when the targets are.
pub(super) struct ReadGroup {
    pub reads: Vec<u32>,
    pub layout: wgpu::BindGroupLayout,
    pub group: wgpu::BindGroup,
}

impl ReadGroup {
    /// How the pass of the frame `create` that names `reads`, which the check found among its targets and none its end,
    /// reads each, in order, and the group they are bound in of `targets`, to the stage `visibility` names.
    fn of(
        device: &wgpu::Device,
        (create, targets): (&CreateFrame, &[Image]),
        reads: &[Target],
        visibility: wgpu::ShaderStages,
    ) -> (Vec<Read>, Self) {
        let at: Vec<u32> = reads.iter().filter_map(|read| texture_of(*read)).collect();
        let kinds: Vec<Read> = at.iter().map(|at| create.targets[*at as usize].read()).collect();
        let read = Self::new(device, read_layout(device, &kinds, visibility), at, targets);

        (kinds, read)
    }

    /// The targets at `reads` of `targets`, bound in order through `layout`.
    pub fn new(device: &wgpu::Device, layout: wgpu::BindGroupLayout, reads: Vec<u32>, targets: &[Image]) -> Self {
        let group = read_group(device, &layout, &reads, targets);

        Self { reads, layout, group }
    }
}

/// What an effect pass is made from as the frame is made: what it does, whether an earlier pass wrote what it draws
/// into, and the frame's targets.
#[derive(Clone, Copy)]
pub(super) struct Making<'a> {
    pub does: &'a Does,
    pub written: bool,
    pub targets: &'a [Image],
}

impl Walk {
    /// The frame `create`, which ends on `end`, of `format` and `size`, its targets made at the sizes their scales make
    /// of it and each effect pass made by `effect`: refused as `effect` refuses a pass, at its place. One that ends on
    /// a window has the pass [`Interface`](crate::pass::Interface) after its last, which the renderer adds (ADR-0055).
    pub fn new(
        device: &wgpu::Device,
        create: CreateFrame,
        (end, format): (End, Option<EndFormat>),
        size: Size,
        mut effect: impl FnMut(Making<'_>) -> Result<Effected, PassRefused>,
    ) -> Result<Self, (u32, PassRefused)> {
        let create = match end {
            End::Window(_) => create.interfaced(),
            End::Texture { .. } | End::Compute => create,
        };
        let targets = made(device, &create.targets, size);
        let mut written: Vec<Target> = Vec::new();
        let mut steps = Vec::with_capacity(create.passes.len());
        for (pass, at) in create.passes.iter().zip(0..) {
            let step = match &pass.does {
                Does::Draw { into, depth, reads } => {
                    let format = format.ok_or((at, PassRefused::ComputeOnly))?;
                    let (kinds, read) = ReadGroup::of(device, (&create, &targets), reads, wgpu::ShaderStages::FRAGMENT);
                    let fits = Fits { shape: create.draw_shape(into, *depth, format), reads: kinds };
                    let all_uint = !into.is_empty()
                        && into.iter().all(|attachment| {
                            matches!(
                                attachment.target,
                                Target::Texture(idx) if create.targets[idx as usize].kind == TargetKind::Uint
                            )
                        });
                    let picking = if all_uint {
                        PassPicking::Skipped
                    } else {
                        pass.picking
                    };
                    Step::Draw { into: into.clone(), depth: *depth, fits, read, picking, label: pass.label.clone() }
                }
                Does::Depth { depth, reads } => {
                    let format = format.ok_or((at, PassRefused::ComputeOnly))?;
                    let (kinds, read) = ReadGroup::of(device, (&create, &targets), reads, wgpu::ShaderStages::FRAGMENT);
                    let fits = Fits { shape: create.depth_only_shape(*depth, format), reads: kinds };
                    Step::Draw {
                        into: Vec::new(),
                        depth: *depth,
                        fits,
                        read,
                        picking: PassPicking::Skipped,
                        label: pass.label.clone(),
                    }
                }
                Does::Effect { into, .. } => {
                    let format = format.ok_or((at, PassRefused::ComputeOnly))?;
                    let making = Making { does: &pass.does, written: written.contains(into), targets: &targets };
                    let made = effect(making).map_err(|why| (at, why))?;
                    Step::Effect { effect: made, shape: create.shape(*into, DepthUse::Off, format) }
                }
                Does::Compute { reads } => {
                    let (reads, read) = ReadGroup::of(device, (&create, &targets), reads, wgpu::ShaderStages::COMPUTE);
                    Step::Compute { reads, read }
                }
            };
            steps.push(step);
            written.extend(pass.does.written_targets());
        }
        let EffectBindings { binds, stored, textures_3d, uniforms } = effect_bindings(&create.passes);

        let targets_bytes = bytes_of(&targets);

        Ok(Self {
            create,
            end,
            steps,
            binds,
            stored,
            textures_3d,
            uniforms,
            targets,
            targets_bytes,
            size,
            dirty: true,
            pace: Pace::Running,
        })
    }

    /// The texture it ends on, by its id: none for a window's main frame or a compute-only frame.
    pub const fn texture(&self) -> Option<u64> {
        match self.end {
            End::Window(_) | End::Compute => None,
            End::Texture { texture, .. } => Some(texture),
        }
    }

    /// Whether this frame is an offscreen frame (`End::Texture` or `End::Compute`) ordered before window main frames.
    pub const fn is_offscreen(&self) -> bool {
        matches!(self.end, End::Texture { .. } | End::Compute)
    }

    /// Whether this frame is a compute-only frame (`End::Compute`).
    pub const fn is_compute(&self) -> bool {
        matches!(self.end, End::Compute)
    }

    /// The frame it is, kept under `id`: the main frame of the window it ends on, or the offscreen frame of that id.
    pub const fn frame(&self, id: u64) -> Frame {
        match self.end {
            End::Window(window) => Frame::Main(window),
            End::Texture { .. } => Frame::Texture(FrameId { id }),
            End::Compute => Frame::Compute(FrameId { id }),
        }
    }

    /// What it draws its end into: its own texture, `TargetEnd::Compute` for a compute-only frame, or for a frame that
    /// ends on a window, the frame of the window's surface among `windows`, those handed this `Render`, each beside its
    /// window. None when its window was handed none.
    pub fn end<'a>(&'a self, windows: &'a [(WindowId, wgpu::TextureView)]) -> Option<TargetEnd<'a>> {
        match &self.end {
            End::Window(shown) => {
                windows.iter().find(|(window, _)| window == shown).map(|(_, view)| TargetEnd::View(view))
            }
            End::Texture { view, .. } => Some(TargetEnd::View(view)),
            End::Compute => Some(TargetEnd::Compute),
        }
    }

    /// The textures its effects bind, by their ids.
    pub fn binds(&self) -> &[u64] {
        &self.binds
    }

    /// The storage its effects bind, by its id, each beside the pass that binds it, which reads it.
    pub fn stored(&self) -> &[(PassName, u64)] {
        &self.stored
    }

    /// The 3D textures its effects bind, by id, each beside the pass that binds it, which reads it.
    pub fn textures_3d(&self) -> &[(PassName, u64)] {
        &self.textures_3d
    }

    /// Whether every pass in this offscreen texture frame is a pure uniform-driven effect with no external texture or
    /// storage reads, so its output is unchanged until one of its bound uniform buffers or its size changes.
    pub fn is_pure_uniform_effect(&self) -> bool {
        matches!(self.end, End::Texture { .. })
            && !self.steps.is_empty()
            && self.steps.iter().all(|step| matches!(step, Step::Effect { .. }))
            && self.binds.is_empty()
            && self.stored.is_empty()
            && self.textures_3d.is_empty()
    }

    /// Whether this offscreen frame needs to execute in the current render cycle.
    pub fn should_run(&self) -> bool {
        match self.pace {
            Pace::Running => self.dirty || !self.is_pure_uniform_effect(),
            Pace::Once => true,
            Pace::Paused => false,
        }
    }

    /// Whether its maker paused it.
    pub fn is_paused(&self) -> bool {
        self.pace == Pace::Paused
    }

    /// Pauses it, or has it run again and be drawn anew, as what it is drawn from may have changed meanwhile. Answers
    /// whether it may be: a frame that ends on a window is drawn whenever its window is.
    pub const fn set_paused(&mut self, is_paused: bool) -> bool {
        if !self.is_offscreen() {
            return false;
        }

        if is_paused {
            self.pace = Pace::Paused;
        } else {
            self.pace = Pace::Running;
            self.mark_dirty();
        }

        true
    }

    /// Arms this offscreen frame to run on the next executed `Render`, then pause itself. Answers whether it may be: a
    /// frame that ends on a window is drawn whenever its window is.
    pub const fn run_once(&mut self) -> bool {
        if !self.is_offscreen() {
            return false;
        }

        self.pace = Pace::Once;
        self.mark_dirty();

        true
    }

    /// Whether any effect pass in this frame binds the uniform buffer `uniforms`.
    pub fn uses_uniform(&self, uniforms: u64) -> bool {
        self.uniforms.contains(&uniforms)
    }

    /// Marks this frame as needing re-execution on the next render cycle.
    pub const fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Marks this frame clean after its passes have been recorded and submitted.
    pub const fn mark_clean(&mut self) {
        self.dirty = false;
        if matches!(self.pace, Pace::Once) {
            self.pace = Pace::Paused;
        }
    }

    /// How many passes it runs.
    pub fn passes(&self) -> u32 {
        // A frame's passes are a handful, far below what a `u32` counts.
        u32::try_from(self.steps.len()).unwrap_or(u32::MAX)
    }

    /// Each pass's spec, in the order it runs.
    pub fn specs(&self) -> &[PassSpec] {
        &self.create.passes
    }

    /// Each pass in the order it runs: its name, and what it does, made.
    pub fn steps(&self) -> impl Iterator<Item = (PassName, &Step)> {
        self.create.passes.iter().zip(&self.steps).map(|(pass, step)| (pass.name, step))
    }

    /// What a program that joins the pass `name` is made against: none when it has no such pass, or it is a compute
    /// pass, which draws into nothing. An effect pass reads nothing a program joining it would.
    pub fn fits(&self, name: PassName) -> Option<Fits> {
        match self.steps().find(|(pass, _)| *pass == name)? {
            (_, Step::Draw { fits, .. }) => Some(fits.clone()),
            (_, Step::Effect { shape, .. }) => Some(Fits { shape: *shape, reads: Vec::new() }),
            (_, Step::Compute { .. }) => None,
        }
    }

    /// How its compute pass `name` reads the targets it reads, in order: none when it has no compute pass of the name.
    pub fn computes(&self, name: PassName) -> Option<&[Read]> {
        self.steps().find_map(|(pass, step)| match step {
            Step::Compute { reads, .. } if pass == name => Some(reads.as_slice()),
            Step::Compute { .. } | Step::Draw { .. } | Step::Effect { .. } => None,
        })
    }

    /// The target at `at`, which its check found among its targets.
    pub fn target(&self, at: u32) -> &Image {
        &self.targets[at as usize]
    }

    /// The target at `at`, as asked of it from outside: how it was asked for, and what a copy reads, the one texture
    /// or the samples resolved. None when it has no target at `at`.
    pub fn copied(&self, at: u32) -> Option<(TargetSpec, &wgpu::Texture)> {
        let spec = self.create.targets.get(at as usize)?;
        let image = self.targets.get(at as usize)?;

        Some((*spec, image.read().texture()))
    }

    /// The bytes of its targets, each texture its passes draw into or read, as they were last made (ADR-0053).
    pub const fn targets_bytes(&self) -> u64 {
        self.targets_bytes
    }

    /// The bytes of its targets, each counted again: what [`targets_bytes`](Self::targets_bytes) answers, were it kept.
    #[cfg(test)]
    pub fn targets_bytes_counted(&self) -> u64 {
        bytes_of(&self.targets)
    }

    /// The size its end was last drawn at.
    pub const fn size(&self) -> Size {
        self.size
    }

    /// How far one pixel of its end moves a draw in clip space, across and down: a draw's list's origin, in its end's
    /// pixels, is the same share of each of its passes' targets whatever their scale (ADR-0055).
    pub fn per_pixel(&self) -> [f32; 2] {
        // A frame's sides are far fewer pixels than an `f32` counts exactly.
        #[allow(clippy::cast_precision_loss)]
        let across = |side: u32| 2.0 / side.max(1) as f32;

        [across(self.size.width), -across(self.size.height)]
    }

    /// The size of what a pass drawing into `into` draws, to its end's, across and down: one for its end, and for a
    /// target, the share its scale makes of its end's size (ADR-0055).
    pub fn scale_of(&self, into: Target) -> [f32; 2] {
        let scale = match into {
            Target::End => None,
            Target::Texture(at) => self.create.targets.get(at as usize).map(|target| target.scale),
        };
        let Some(scale) = scale else {
            return [1.0, 1.0];
        };
        let drawn = self.size.scaled(scale);
        // A frame's sides are far fewer pixels than an `f32` counts exactly.
        #[allow(clippy::cast_precision_loss)]
        let share = |part: u32, whole: u32| part as f32 / whole.max(1) as f32;

        [share(drawn.width, self.size.width), share(drawn.height, self.size.height)]
    }

    /// The size it follows its window at, when it ends on a texture that follows `window`: none otherwise.
    pub fn follows(&self, window: WindowId) -> Option<(Scale, Scale)> {
        match self.create.ends {
            Ends::Follows { window: followed, width, height, .. } if followed == window => Some((width, height)),
            Ends::Follows { .. } | Ends::Window(_) | Ends::Texture { .. } | Ends::Depth { .. } | Ends::Compute => None,
        }
    }

    /// Ends it on `view`, its texture made again at `size`, and fits its targets to it.
    pub fn refit(&mut self, device: &wgpu::Device, size: Size, view: wgpu::TextureView) {
        if let End::Texture { view: ended, .. } = &mut self.end {
            *ended = view;
        }
        self.dirty = true;
        self.fit(device, size);
    }

    /// Binds `view` where its effects bound the texture `texture`, made again.
    pub fn rebind(&mut self, device: &wgpu::Device, texture: u64, view: &wgpu::TextureView) {
        for step in &mut self.steps {
            if let Step::Effect { effect, .. } = step {
                effect.groups.rebind(device, texture, view);
            }
        }
    }

    /// Makes its targets again when its end is drawn at another size, `size`, so each is the size its scale makes of
    /// it, both textures of one of four samples, and the bind groups its passes read them through.
    pub fn fit(&mut self, device: &wgpu::Device, size: Size) {
        if size == self.size {
            return;
        }
        self.targets = made(device, &self.create.targets, size);
        self.targets_bytes = bytes_of(&self.targets);
        self.size = size;
        for step in &mut self.steps {
            let read = match step {
                Step::Draw { read, .. }
                | Step::Effect { effect: Effected { read, .. }, .. }
                | Step::Compute { read, .. } => read,
            };
            read.group = read_group(device, &read.layout, &read.reads, &self.targets);
        }
    }
}

/// Resources bound by effect passes of a frame: 2D textures, storage buffers, 3D textures, and uniform buffers.
struct EffectBindings {
    binds: Vec<u64>,
    stored: Vec<(PassName, u64)>,
    textures_3d: Vec<(PassName, u64)>,
    uniforms: Vec<u64>,
}

/// Collects the 2D textures, storage buffers, 3D textures, and uniform buffers bound by effect passes of a frame.
fn effect_bindings(passes: &[PassSpec]) -> EffectBindings {
    let mut binds = Vec::new();
    let mut stored = Vec::new();
    let mut textures_3d = Vec::new();
    let mut uniforms = Vec::new();
    for pass in passes {
        let Does::Effect { bindings, .. } = &pass.does else {
            continue;
        };
        for bind in bindings {
            match bind.to {
                Resource::Texture(texture) => binds.push(texture.id),
                Resource::Storage(storage) => stored.push((pass.name, storage.id)),
                Resource::Texture3d(texture) => textures_3d.push((pass.name, texture.raw())),
                Resource::Uniforms(uniform) => uniforms.push(uniform.id),
                Resource::Sampler(_) | Resource::ComparisonSampler(_) => {}
            }
        }
    }

    EffectBindings { binds, stored, textures_3d, uniforms }
}

/// The bytes of `targets`, each texture of each (ADR-0053).
fn bytes_of(targets: &[Image]) -> u64 {
    targets.iter().map(Image::bytes).sum()
}

/// The place of `target` among a frame's targets: none for its end.
const fn texture_of(target: Target) -> Option<u32> {
    match target {
        Target::Texture(at) => Some(at),
        Target::End => None,
    }
}

/// The bind group of the targets at `reads` of `targets`, in order, each as a later pass reads it, through `layout`.
fn read_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    reads: &[u32],
    targets: &[Image],
) -> wgpu::BindGroup {
    let entries: Vec<wgpu::BindGroupEntry<'_>> = (0..)
        .zip(reads)
        .map(|(binding, at)| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(targets[*at as usize].read()),
        })
        .collect();

    device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
}

/// Each of `targets`, made at the size its scale makes of the end's, `end`, to draw into, read, and copy from: one of
/// floats of four samples as the four and the one they are resolved into, and one of depth of four as the four alone,
/// as it is never read or copied (ADR-0048).
fn made(device: &wgpu::Device, targets: &[TargetSpec], end: Size) -> Vec<Image> {
    targets
        .iter()
        .map(|target| {
            let format = match target.kind {
                TargetKind::Float => ColourFormat::Rgba16Float.wgpu(),
                TargetKind::Rgba8 => ColourFormat::Rgba8.wgpu(),
                TargetKind::Uint => ColourFormat::R32Uint.wgpu(),
                TargetKind::Depth => wgpu::TextureFormat::Depth32Float,
                TargetKind::Depth16 => wgpu::TextureFormat::Depth16Unorm,
            };
            let Size { width, height } = end.scaled(target.scale);
            let texture = |sample_count, usage| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: None,
                        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage,
                        view_formats: &[],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default())
            };
            let read = wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC;
            let drawn = wgpu::TextureUsages::RENDER_ATTACHMENT;
            let four = Samples::Four.count();
            match (target.colour(), target.samples) {
                (_, Samples::One) => Image::Single(texture(1, read)),
                (Some(_), Samples::Four) => {
                    Image::Resolved { samples: texture(four, drawn), resolved: texture(1, read) }
                }
                (None, Samples::Four) => Image::Single(texture(four, drawn)),
            }
        })
        .collect()
}

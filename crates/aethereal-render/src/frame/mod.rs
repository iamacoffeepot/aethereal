//! Frames: an ordered list of passes over the textures they draw into, made once, checked whole, and run at every
//! `Render` (ADR-0025). Until an actor makes one, each window's main frame is the renderer's own: a compute pass,
//! [`Compute`], then one pass, [`Main`], onto the window with depth. The
//! renderer adds a pass of its own, [`Interface`](crate::pass::Interface), after the last of every frame that ends on a
//! window (ADR-0055).

pub mod builder;

pub use builder::FrameBuilder;

use crate::effect::Read;
use crate::pass::{Compute, Main, Pass, PassName};
use crate::placement::{Bind, JoinRefused};
use crate::program::ProgramId;
use crate::shape::{ColourFormat, DepthFormat, Samples, Shape};
use crate::texture::{TextureFormat, TextureId};
use aethereal_data::{ActorId, Plain, Str};
use aethereal_window::WindowId;

/// A frame, as a placement or dispatch joins its passes: a window's main frame, whichever frame it is at each
/// `Render`, a frame that ends on a texture, or a compute-only frame, by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.frame")]
pub enum Frame {
    Main(WindowId),
    Texture(FrameId),
    Compute(FrameId),
}

impl Frame {
    /// The id of an offscreen frame (`Texture` or `Compute`), or `None` for a window's main frame.
    #[must_use]
    pub const fn offscreen_id(self) -> Option<u64> {
        match self {
            Self::Main(_) => None,
            Self::Texture(id) | Self::Compute(id) => Some(id.id),
        }
    }
}

/// Asks the renderer for a frame: its passes in the order they run, over its end and `targets`, each the size of its
/// end or a part of it that its scale says. One that ends on a window is the window's main frame from the next
/// `Render`, in place of the one before. Answered with [`Framed`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.create_frame")]
pub struct CreateFrame {
    pub ends: Ends,
    pub targets: Vec<TargetSpec>,
    pub passes: Vec<PassSpec>,
}

/// Where a frame ends: shown on a window as its main frame, drawn into a colour texture of a size and format which any
/// actor handed its id binds or reads back, drawn into a depth-only texture (`Depth16Unorm` or `Depth32Float`) which
/// any actor handed its id binds as [`BindingKind::DepthTexture`](crate::program::BindingKind::DepthTexture), following
/// a window's size (ADR-0049), or running compute passes alone with no render target or window (ADR-0026).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.ends")]
pub enum Ends {
    Window(WindowId),
    Texture { size: Size, format: TextureFormat },
    Depth { size: Size, format: DepthFormat },
    Follows { window: WindowId, width: Scale, height: Scale, format: TextureFormat },
    Compute,
}

/// The size of a texture a frame ends on, in its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.size")]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    /// One pixel, the size a frame that ends on a window is made at before its first `Render` fits it.
    pub const PIXEL: Self = Self { width: 1, height: 1 };

    /// The size `scale` makes of it: each side divided and rounded up, so an odd side keeps its last pixel, and a side
    /// of at least one pixel, as every end's is, keeps at least one.
    #[must_use]
    pub const fn scaled(self, scale: Scale) -> Self {
        self.divided(scale, scale)
    }

    /// The size `width` and `height` make of it, each its side divided and rounded up, as [`Size::scaled`] makes it.
    #[must_use]
    pub const fn divided(self, width: Scale, height: Scale) -> Self {
        Self { width: self.width.div_ceil(width.divisor()), height: self.height.div_ceil(height.divisor()) }
    }
}

/// A target of a frame besides its end: what it holds, its size (a part of the end's or an explicit fixed pixel
/// size), and how many samples it holds of each pixel. One of floats or normalised bytes of four samples is two
/// textures, the four a pass draws into and the one they are resolved into as each pass that draws into it ends, which
/// is what any later pass or frame reads; one of depth of four is tested and written, and never read; one of whole
/// numbers holds one (ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.target_spec")]
pub struct TargetSpec {
    pub kind: TargetKind,
    pub size: TargetSize,
    pub samples: Samples,
}

/// The size of a frame's target: either a scale of the frame's end size or an explicit viewport-independent pixel size
/// (such as a fixed-resolution shadow map) (ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.target_size")]
pub enum TargetSize {
    Scaled(Scale),
    Fixed(Size),
}

impl TargetSize {
    /// Resolves this target's pixel dimensions against the frame's end size `end`.
    #[must_use]
    pub const fn resolve(self, end: Size) -> Size {
        match self {
            Self::Scaled(scale) => end.scaled(scale),
            Self::Fixed(size) => size,
        }
    }
}

/// What a target holds: floats, normalised bytes, whole numbers, 32-bit float depth, or 16-bit normalised depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.target_kind")]
pub enum TargetKind {
    /// Four 16-bit floats a pixel (`Rgba16Float`).
    Float,
    /// Four 8-bit normalised bytes a pixel (`Rgba8`).
    Rgba8,
    /// One 32-bit whole number a pixel (`R32Uint`).
    Uint,
    /// 32-bit float depth (`Depth32Float`).
    Depth,
    /// 16-bit normalised depth (`Depth16Unorm`), half the bandwidth for shadow maps.
    Depth16,
}

/// The size of a target, as a part of its frame's end: each side the end's divided by 1, 2, 4, or 8, and rounded up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.scale")]
pub enum Scale {
    Full,
    Half,
    Quarter,
    Eighth,
}

impl Scale {
    /// What each side of the end is divided by.
    #[must_use]
    pub const fn divisor(self) -> u32 {
        match self {
            Self::Full => 1,
            Self::Half => 2,
            Self::Quarter => 4,
            Self::Eighth => 8,
        }
    }
}

/// Whether a draw pass contributes to GPU picking and pixel inspection (ADR-0055).
///
/// Post-processing [`Does::Effect`] passes (motion blur, bloom, tone mapping), depth-only [`Does::Depth`] passes, and
/// [`Does::Compute`] passes never participate in picking. Marking an auxiliary or visual-FX [`Does::Draw`] pass
/// [`Self::Skipped`] keeps it from shadowing or polluting pointer picking and X-ray inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.render.pass_picking")]
pub enum PassPicking {
    /// Fragments drawn in this pass participate in picking and inspection (default).
    #[default]
    Picked,
    /// Fragments drawn in this pass are skipped by picking and inspection.
    Skipped,
}

/// One pass of a frame: its name, which placements join it by; its label, the name of its type's kind, which its GPU
/// time is told under (ADR-0053); what it does; and whether its draws participate in picking.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.pass_spec")]
pub struct PassSpec {
    pub name: PassName,
    pub label: Str,
    pub does: Does,
    pub picking: PassPicking,
}

impl PassSpec {
    /// The pass `P`, named and labelled by its type, doing as `does` says.
    #[must_use]
    pub fn of<P: Pass>(does: Does) -> Self {
        Self { name: PassName::of::<P>(), label: Str::copy_str(P::NAME.as_str()), does, picking: PassPicking::Picked }
    }

    /// Marks this pass [`PassPicking::Skipped`] so its draws do not participate in pointer picking or X-ray inspection.
    #[must_use]
    pub const fn unpicked(mut self) -> Self {
        self.picking = PassPicking::Skipped;
        self
    }

    /// Whether `other` has its name or its label: a placement could not tell them apart, nor a person their times.
    pub(crate) fn repeats(&self, other: &Self) -> bool {
        let named = self.name == other.name;
        let labelled = self.label == other.label;
        named || labelled
    }
}

/// One colour attachment of a [`Does::Draw`] pass: which target it writes, and what it begins from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.attachment")]
pub struct Attachment {
    pub target: Target,
    pub load: Load,
}

impl Attachment {
    /// Writes `target`, cleared to black `(0, 0, 0, 1)`.
    #[must_use]
    pub const fn clear(target: Target) -> Self {
        Self { target, load: Load::Clear }
    }

    /// Writes `target`, keeping what an earlier pass drew there.
    #[must_use]
    pub const fn keep(target: Target) -> Self {
        Self { target, load: Load::Keep }
    }
}

/// What a pass does.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.does")]
pub enum Does {
    /// The placements that join it draw into 1..=[`MAX_COLOUR_TARGETS`](crate::shape::MAX_COLOUR_TARGETS) colour
    /// attachments `into`, with `depth`, reading the targets `reads` names, in order, at group 0 of each program that
    /// joins it, as an effect reads its own.
    Draw { into: Vec<Attachment>, depth: DepthUse, reads: Vec<Target> },
    /// The placements that join it draw depth alone into `depth` with no colour target (shadow maps, depth prepasses),
    /// reading the targets `reads` names, in order, at group 0 of each program that joins it.
    Depth { depth: DepthUse, reads: Vec<Target> },
    /// The effect `program` draws once over the whole of `into`, reading the targets `reads` names, in order, and
    /// binding what `bindings` names in the groups after the first. It begins from what `into` holds when an earlier
    /// pass wrote it, and from black when none did.
    Effect { program: ProgramId, reads: Vec<Target>, into: Target, bindings: Vec<Bind> },
    /// The dispatches that join it run, and it draws into nothing: what they write is read by the passes after it in
    /// the same `Render`, and by those before it as written at the last (ADR-0026). In a frame that ends on a window
    /// or texture it is never the last pass; in an [`Ends::Compute`] frame every pass is `Compute`.
    ///
    /// It reads the targets `reads` names, in order, at group 0 of each compute program that joins it, as a draw's are
    /// read. A target no earlier pass wrote holds what the last `Render` that drew the frame left in it, and zeros when
    /// none has since its targets were made: at the frame's first `Render`, and the first after its end changes size.
    Compute { reads: Vec<Target> },
}

impl Does {
    /// Whether the pass writes the target at `at` of its frame's, as its colour or as its depth.
    #[must_use]
    pub fn writes_texture(&self, at: u32) -> bool {
        match self {
            Self::Draw { into, depth, .. } => {
                let writes_colour = into.iter().any(|attachment| attachment.target == Target::Texture(at));
                let writes_depth = *depth == DepthUse::Write(Target::Texture(at));
                writes_colour || writes_depth
            }
            Self::Depth { depth, .. } => *depth == DepthUse::Write(Target::Texture(at)),
            Self::Effect { into, .. } => *into == Target::Texture(at),
            Self::Compute { .. } => false,
        }
    }

    /// Whether the pass writes the frame's end (`Target::End`), as colour or as depth.
    #[must_use]
    pub fn writes_end(&self) -> bool {
        match self {
            Self::Draw { into, depth, .. } => {
                into.iter().any(|attachment| attachment.target == Target::End) || depth.target() == Some(Target::End)
            }
            Self::Depth { depth, .. } => depth.target() == Some(Target::End),
            Self::Effect { into, .. } => *into == Target::End,
            Self::Compute { .. } => false,
        }
    }

    /// Whether it is a compute pass that reads one target twice.
    #[must_use]
    pub fn computes_twice(&self) -> bool {
        match self {
            Self::Compute { reads } => reads.iter().enumerate().any(|(at, read)| reads[..at].contains(read)),
            Self::Draw { .. } | Self::Depth { .. } | Self::Effect { .. } => false,
        }
    }
}

/// What a pass draws into or reads: the frame's end, or one of its targets, by its place in `targets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.target")]
pub enum Target {
    End,
    Texture(u32),
}

/// How a draw or depth-only pass uses depth: none, or a depth target (either one of `targets` or the end of an
/// [`Ends::Depth`] frame), written from the far plane (`1.0`), or tested/drawn over as an earlier pass left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.depth_use")]
pub enum DepthUse {
    Off,
    Write(Target),
    Test(Target),
}

impl DepthUse {
    /// The depth target named by this depth use, or `None` when [`Self::Off`].
    #[must_use]
    pub const fn target(self) -> Option<Target> {
        match self {
            Self::Off => None,
            Self::Write(target) | Self::Test(target) => Some(target),
        }
    }
}

/// What a draw pass begins from in a colour target: black `(0, 0, 0, 1)`, all zeros `(0, 0, 0, 0)`, or what an earlier
/// pass of the frame drew there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.load")]
pub enum Load {
    Clear,
    ClearZero,
    Keep,
}

/// A frame the renderer made, which only its maker may release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.frame_id")]
pub struct FrameId {
    pub(crate) id: u64,
}

/// Told to the renderer: whether the frame its teller made is left out of each `Render`, or runs again. A frame begins
/// running (ADR-0025).
///
/// A paused frame keeps all it was made with, and its texture is shown as it was last drawn. No pass of it runs, nor a
/// dispatch that joined one, which waits. It is drawn anew at the first `Render` after it runs again. One that follows a
/// window and is resized while it is paused holds nothing until then.
///
/// Only a frame that ends on a texture or on compute alone is paused: a window's main frame is drawn whenever its window
/// is. Pausing one of those, or a frame that another actor made, is logged and changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.set_frame_paused")]
pub struct SetFramePaused {
    pub frame: FrameId,
    pub is_paused: bool,
}

/// Told to the renderer: runs the offscreen frame its teller made on the next `Render` that draws, and pauses it once
/// that run is submitted (ADR-0025).
///
/// Undrawn cycles leave the request armed until a `Render` actually executes the frame; a [`SetFramePaused`] with
/// `is_paused: true` cancels it before then. Only a frame that ends on a texture or on compute alone may be run once: a
/// window's main frame, or a frame another actor made, is logged and ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.run_frame_once")]
pub struct RunFrameOnce {
    pub frame: FrameId,
}

#[cfg(feature = "testing")]
impl FrameId {
    /// Constructs a synthetic identifier for unit tests outside `aethereal-render`.
    #[must_use]
    pub const fn for_test(id: u64) -> Self {
        Self { id }
    }
}

/// What the renderer answers [`CreateFrame`] with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.framed")]
pub enum Framed {
    /// A window's main frame or a compute-only frame (`Ends::Compute`).
    Made(FrameId),
    /// A frame that ends on a texture, and the texture: an ordinary one, which a placement or an effect binds and
    /// which is read back.
    Texture {
        frame: FrameId,
        texture: TextureId,
    },
    Refused(FrameRefused),
}

/// Why a frame was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.frame_refused")]
pub enum FrameRefused {
    /// It ends on, or follows, a window the renderer does not draw to.
    Window,
    /// The window's main frame is another actor's, `owner`, which alone may replace it.
    Owned { owner: ActorId },
    /// It ends on a texture, or declares a fixed-size target, with a side of no pixels or longer than the GPU's longest, `most`.
    Size { width: u32, height: u32, most: u32 },
    /// An [`Ends::Depth`] frame was given [`DepthFormat::None`] rather than a depth texture format.
    Format,
    /// It has no passes.
    Empty,
    /// The pass at `pass`, counted from zero, has the name or the label of an earlier pass, or, in a frame that ends on
    /// a window, of [`Interface`](crate::pass::Interface), which the renderer adds after its last (ADR-0055).
    Repeated { pass: u32 },
    /// Its last pass does not write its end.
    Unended,
    /// A compute-only frame (`Ends::Compute`) declared render targets, which have no end size to scale from.
    Targets,
    /// The pass at `pass` was refused.
    Pass { pass: u32, why: PassRefused },
}

/// Why one pass of a frame was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.pass_refused")]
pub enum PassRefused {
    /// It names a target past the frame's last.
    Target,
    /// A draw pass writes zero colour targets, or more than the GPU's limit (`MAX_COLOUR_TARGETS`).
    Targets,
    /// A draw pass names the same colour target more than once in `into`.
    DuplicateTarget,
    /// Colour targets in one multi-target draw pass hold different scales.
    TargetScale,
    /// It draws or writes colour into a depth target.
    Colour,
    /// It uses a colour target as depth.
    Depth,
    /// Its depth target is of another scale than the targets it draws into, and so of another size.
    DepthScale,
    /// It reads, keeps, or tests a target no earlier pass wrote, or, a compute pass, reads one no pass of the frame
    /// writes.
    Unwritten,
    /// It is a compute pass, and reads one target twice.
    ReadsTwice,
    /// It is to read what the last cycle left in a target, [`FrameBuilder::reads_last`], that an earlier pass writes: it
    /// would read this cycle's drawing. Refused by the builder, as a description names what a pass reads and not when.
    Overwritten,
    /// The builder was handed another builder's handle of a compute pass, and the frame has no such pass there.
    NotCompute,
    /// It reads the frame's end, which nothing reads.
    End,
    /// It reads a target it writes, or the depth it tests or writes.
    Itself,
    /// Its colour attachments and depth hold other counts of samples, as WebGPU draws a pass; it is an effect drawing
    /// into a target of four, as an effect draws one sample a pixel; or the frame has a target of whole numbers of
    /// four, which WebGPU does not multisample, refused at the first pass that names it, or at the first pass when none
    /// does.
    Samples,
    /// It reads a depth of four samples, which WebGPU resolves to none.
    ReadsSamples,
    /// No effect is kept under the id: never made, released, or a program that is not an effect.
    Effect,
    /// It reads targets of other kinds, or another count of them, than the effect was made to read.
    Reads,
    /// The effect is made for another shape than the target it writes.
    Shape,
    /// What it binds besides is not what the effect binds.
    Bindings { why: JoinRefused },
    /// A compute-only frame (`Ends::Compute`) included a draw or effect pass.
    ComputeOnly,
}

impl TargetSpec {
    /// The colour format a pass draws into it in: none for depth.
    #[must_use]
    pub const fn colour(self) -> Option<ColourFormat> {
        match self.kind {
            TargetKind::Float => Some(ColourFormat::Rgba16Float),
            TargetKind::Rgba8 => Some(ColourFormat::Rgba8),
            TargetKind::Uint => Some(ColourFormat::R32Uint),
            TargetKind::Depth | TargetKind::Depth16 => None,
        }
    }

    /// The depth format a pass tests or writes it in: none for colour.
    #[must_use]
    pub const fn depth(self) -> Option<DepthFormat> {
        match self.kind {
            TargetKind::Depth => Some(DepthFormat::Depth32Float),
            TargetKind::Depth16 => Some(DepthFormat::Depth16Unorm),
            TargetKind::Float | TargetKind::Rgba8 | TargetKind::Uint => None,
        }
    }

    /// Whether this target holds depth rather than colour.
    #[must_use]
    pub const fn is_depth(self) -> bool {
        matches!(self.kind, TargetKind::Depth | TargetKind::Depth16)
    }

    /// How a pass reads it.
    #[must_use]
    pub const fn read(self) -> Read {
        match self.kind {
            TargetKind::Float | TargetKind::Rgba8 => Read::Float,
            TargetKind::Uint => Read::Uint,
            TargetKind::Depth | TargetKind::Depth16 => Read::Depth,
        }
    }
}

impl CreateFrame {
    /// The renderer's own main frame of `window`: a compute pass, [`Compute`], which every dispatch that joins it runs
    /// in, then one pass, [`Main`], onto the window, writing a depth it clears to the far plane, as ADR-0023's one
    /// pass was (ADR-0026).
    #[must_use]
    pub fn own(window: WindowId) -> Self {
        let compute = PassSpec::of::<Compute>(Does::Compute { reads: Vec::new() });
        let main = PassSpec::of::<Main>(Does::Draw {
            into: vec![Attachment::clear(Target::End)],
            depth: DepthUse::Write(Target::Texture(0)),
            reads: Vec::new(),
        });

        let depth =
            TargetSpec { kind: TargetKind::Depth, size: TargetSize::Scaled(Scale::Full), samples: Samples::One };

        Self { ends: Ends::Window(window), targets: vec![depth], passes: vec![compute, main] }
    }
}

/// Asks the renderer the shape of the pass `pass` of `frame` as it stands: what a program that joins it is made
/// against. Answered with [`Shaped`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.shape_of")]
pub struct ShapeOf {
    pub frame: Frame,
    pub pass: PassName,
}

impl ShapeOf {
    /// The pass `P` of `frame`.
    #[must_use]
    pub const fn pass<P: Pass>(frame: Frame) -> Self {
        Self { frame, pass: PassName::of::<P>() }
    }
}

/// What the renderer answers [`ShapeOf`] with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.shaped")]
pub enum Shaped {
    Shape(Shape),
    Refused(JoinRefused),
}

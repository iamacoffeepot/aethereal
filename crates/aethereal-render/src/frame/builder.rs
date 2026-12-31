//! The typed builder of a frame's description: a frame that would be refused does not compile (ADR-0025).
//!
//! A target is the output of the pass that draws it, so a pass reads only what an earlier pass returned and never what
//! it writes; an effect takes targets of the kinds it was made to read and no others; and `finish` takes the pass that
//! writes the frame's end, and is the only way to a [`CreateFrame`].
//!
//! ```
//! use aethereal_data::Plain;
//! use aethereal_render::effect::EffectId;
//! use aethereal_render::frame::builder::{Effect, Float, FrameBuilder, Uint, depth, samples, scale};
//! use aethereal_render::frame::{CreateFrame, Ends, FrameRefused};
//! use aethereal_render::pass::Pass;
//! use aethereal_window::WindowId;
//!
//! #[derive(Plain)]
//! #[kind(name = "aether.example.surfaces")]
//! struct Surfaces;
//! impl Pass for Surfaces {}
//!
//! #[derive(Plain)]
//! #[kind(name = "aether.example.splats")]
//! struct Splats;
//! impl Pass for Splats {}
//!
//! #[derive(Plain)]
//! #[kind(name = "aether.example.glaze")]
//! struct Glaze;
//! impl Pass for Glaze {}
//!
//! fn frame(window: WindowId, glaze: &EffectId<(Float, Uint)>) -> Result<CreateFrame, FrameRefused> {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let (ids, depth) = frame.draw(Surfaces, Uint, scale::Full, samples::One, depth::Write, ());
//!     let splats = frame.draw(Splats, Float, scale::Full, samples::One, depth::Test(&depth), ());
//!     frame.finish(Glaze, Effect::new(glaze, (splats, ids)))
//! }
//! ```
//!
//! A target is had only from the pass that draws it, so nothing reads one before it is written:
//!
//! ```compile_fail
//! # use aethereal_render::frame::builder::{Float, Target};
//! let unwritten = Target::<Float> { at: 0, kind: core::marker::PhantomData };
//! ```
//!
//! An effect takes targets of the kinds it was made to read:
//!
//! ```compile_fail
//! # use aethereal_data::Plain;
//! # use aethereal_render::effect::EffectId;
//! # use aethereal_render::frame::builder::{Effect, Float, FrameBuilder, Uint, depth, samples, scale};
//! # use aethereal_render::frame::{CreateFrame, Ends, FrameRefused};
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.ids")] struct Ids;
//! # impl Pass for Ids {}
//! # #[derive(Plain)] #[kind(name = "aether.example.glaze")] struct Glaze;
//! # impl Pass for Glaze {}
//! fn frame(window: WindowId, glaze: &EffectId<(Float,)>) -> Result<CreateFrame, FrameRefused> {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let ids = frame.draw(Ids, Uint, scale::Full, samples::One, depth::Off, ());
//!     frame.finish(Glaze, Effect::new(glaze, (ids,)))
//! }
//! ```
//!
//! A pass tests a depth target, and a colour target is not one:
//!
//! ```compile_fail
//! # use aethereal_data::Plain;
//! # use aethereal_render::frame::builder::{Float, FrameBuilder, depth, samples, scale};
//! # use aethereal_render::frame::Ends;
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.surfaces")] struct Surfaces;
//! # impl Pass for Surfaces {}
//! # #[derive(Plain)] #[kind(name = "aether.example.splats")] struct Splats;
//! # impl Pass for Splats {}
//! fn frame(window: WindowId) {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let colour = frame.draw(Surfaces, Float, scale::Full, samples::One, depth::Off, ());
//!     let splats = frame.draw(Splats, Float, scale::Full, samples::One, depth::Test(&colour), ());
//! }
//! ```
//!
//! A target is of a size its scale makes of the end's, so a chain at reduced resolution, such as a bloom blurred at
//! half size and laid back over the scene, is passes of one frame. An effect reads targets of any scale:
//!
//! ```
//! # use aethereal_data::Plain;
//! # use aethereal_render::effect::EffectId;
//! # use aethereal_render::frame::builder::{Effect, Float, FrameBuilder, depth, samples, scale};
//! # use aethereal_render::frame::{CreateFrame, Ends, FrameRefused};
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.scene")] struct Scene;
//! # impl Pass for Scene {}
//! # #[derive(Plain)] #[kind(name = "aether.example.blur")] struct Blur;
//! # impl Pass for Blur {}
//! # #[derive(Plain)] #[kind(name = "aether.example.bloom")] struct Bloom;
//! # impl Pass for Bloom {}
//! fn frame(
//!     window: WindowId,
//!     (blur, bloom): (&EffectId<(Float,)>, &EffectId<(Float, Float)>),
//! ) -> Result<CreateFrame, FrameRefused> {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let (scene, _) = frame.draw(Scene, Float, scale::Full, samples::One, depth::Write, ());
//!     let blurred = frame.effect(Blur, Effect::new(blur, (scene,)), Float, scale::Half);
//!     frame.finish(Bloom, Effect::new(bloom, (scene, blurred)))
//! }
//! ```
//!
//! A pass's targets are all of one size, so a pass tests a depth of the scale it draws at:
//!
//! ```compile_fail
//! # use aethereal_data::Plain;
//! # use aethereal_render::frame::builder::{Float, FrameBuilder, depth, samples, scale};
//! # use aethereal_render::frame::Ends;
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.surfaces")] struct Surfaces;
//! # impl Pass for Surfaces {}
//! # #[derive(Plain)] #[kind(name = "aether.example.splats")] struct Splats;
//! # impl Pass for Splats {}
//! fn frame(window: WindowId) {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let (_, depth) = frame.draw(Surfaces, Float, scale::Full, samples::One, depth::Write, ());
//!     let splats = frame.draw(Splats, Float, scale::Half, samples::One, depth::Test(&depth), ());
//! }
//! ```
//!
//! A target of floats may hold four samples of each pixel, resolved to one as each pass that draws into it ends, and
//! a draw reads targets earlier passes wrote, as an effect does: rims drawn with their own depth into four samples
//! read the depth a floor wrote at one, and a last effect lays them on the end, reading what they were resolved to:
//!
//! ```
//! # use aethereal_data::Plain;
//! # use aethereal_render::effect::EffectId;
//! # use aethereal_render::frame::builder::{Effect, Float, FrameBuilder, depth, samples, scale};
//! # use aethereal_render::frame::{CreateFrame, Ends, FrameRefused};
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.floor")] struct Floor;
//! # impl Pass for Floor {}
//! # #[derive(Plain)] #[kind(name = "aether.example.rims")] struct Rims;
//! # impl Pass for Rims {}
//! # #[derive(Plain)] #[kind(name = "aether.example.lay")] struct Lay;
//! # impl Pass for Lay {}
//! fn frame(window: WindowId, lay: &EffectId<(Float, Float)>) -> Result<CreateFrame, FrameRefused> {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let (floor, under) = frame.draw(Floor, Float, scale::Full, samples::One, depth::Write, ());
//!     let (rims, _) = frame.draw(Rims, Float, scale::Full, samples::Four, depth::Write, (under,));
//!     frame.finish(Lay, Effect::new(lay, (floor, rims)))
//! }
//! ```
//!
//! A depth of four samples is tested and written, and never read:
//!
//! ```compile_fail
//! # use aethereal_data::Plain;
//! # use aethereal_render::frame::builder::{Float, FrameBuilder, depth, samples, scale};
//! # use aethereal_render::frame::Ends;
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.rims")] struct Rims;
//! # impl Pass for Rims {}
//! # #[derive(Plain)] #[kind(name = "aether.example.over")] struct Over;
//! # impl Pass for Over {}
//! fn frame(window: WindowId) {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let (_, depth) = frame.draw(Rims, Float, scale::Full, samples::Four, depth::Write, ());
//!     let over = frame.draw(Over, Float, scale::Full, samples::One, depth::Off, (depth,));
//! }
//! ```
//!
//! A target of whole numbers holds one sample, as WebGPU multisamples none:
//!
//! ```compile_fail
//! # use aethereal_data::Plain;
//! # use aethereal_render::frame::builder::{FrameBuilder, Uint, depth, samples, scale};
//! # use aethereal_render::frame::Ends;
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.ids")] struct Ids;
//! # impl Pass for Ids {}
//! fn frame(window: WindowId) {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let ids = frame.draw(Ids, Uint, scale::Full, samples::Four, depth::Off, ());
//! }
//! ```
//!
//! A pass's colour and its depth hold one count of samples, so a pass of four tests no depth of one:
//!
//! ```compile_fail
//! # use aethereal_data::Plain;
//! # use aethereal_render::frame::builder::{Float, FrameBuilder, depth, samples, scale};
//! # use aethereal_render::frame::Ends;
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.floor")] struct Floor;
//! # impl Pass for Floor {}
//! # #[derive(Plain)] #[kind(name = "aether.example.rims")] struct Rims;
//! # impl Pass for Rims {}
//! fn frame(window: WindowId) {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let (_, depth) = frame.draw(Floor, Float, scale::Full, samples::One, depth::Write, ());
//!     let rims = frame.draw(Rims, Float, scale::Full, samples::Four, depth::Test(&depth), ());
//! }
//! ```
//!
//! A compute pass that begins the frame reads what the last cycle left in a target, such as the depth it culls by, named
//! once the pass that draws it returns it. In the first cycle, and the first after a resize, it reads zeros:
//!
//! ```
//! # use aethereal_data::Plain;
//! # use aethereal_render::effect::EffectId;
//! # use aethereal_render::frame::builder::{Effect, Float, FrameBuilder, depth, samples, scale};
//! # use aethereal_render::frame::{CreateFrame, Ends, FrameRefused};
//! # use aethereal_render::pass::Pass;
//! # use aethereal_window::WindowId;
//! # #[derive(Plain)] #[kind(name = "aether.example.cull")] struct Cull;
//! # impl Pass for Cull {}
//! # #[derive(Plain)] #[kind(name = "aether.example.scene")] struct Scene;
//! # impl Pass for Scene {}
//! # #[derive(Plain)] #[kind(name = "aether.example.lay")] struct Lay;
//! # impl Pass for Lay {}
//! fn frame(window: WindowId, lay: &EffectId<(Float,)>) -> Result<CreateFrame, FrameRefused> {
//!     let mut frame = FrameBuilder::on(Ends::Window(window));
//!     let cull = frame.compute(Cull, ());
//!     let (scene, depth) = frame.draw(Scene, Float, scale::Full, samples::One, depth::Write, ());
//!     frame.reads_last(cull, (depth,));
//!     frame.finish(Lay, Effect::new(lay, (scene,)))
//! }
//! ```

use super::{
    Attachment, CreateFrame, DepthUse, Does, Ends, FrameRefused, Load, PassRefused, PassSpec, Scale, TargetKind,
    TargetSize, TargetSpec,
};
use crate::effect::{EffectId, ReadKind, Reads};
use crate::pass::{Pass, PassName};
use crate::placement::Bind;
use crate::shape::Samples;
use core::fmt::{self, Debug, Formatter};
use core::marker::PhantomData;
use core::mem;

/// Targets of floats: four 16-bit floats a pixel (`Rgba16Float`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Float;

/// Targets of normalised bytes: four 8-bit normalised channels a pixel (`Rgba8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba8;

/// Targets of whole numbers: one 32-bit whole number a pixel, which nothing blends (`R32Uint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uint;

/// 32-bit float depth targets (`Depth32Float`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Depth32;

/// 16-bit normalised depth targets (`Depth16Unorm`), half the bandwidth of [`Depth32`] for shadow maps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Depth16;

/// A kind of depth target a pass writes or tests: [`Depth32`] or [`Depth16`].
#[diagnostic::on_unimplemented(
    message = "a depth target is of `Depth32` or `Depth16`, not `{Self}`",
    label = "not a kind of depth target"
)]
pub trait DepthKind: ReadKind {
    /// What the target holds.
    const KIND: TargetKind;
}

impl DepthKind for Depth32 {
    const KIND: TargetKind = TargetKind::Depth;
}

impl DepthKind for Depth16 {
    const KIND: TargetKind = TargetKind::Depth16;
}

/// Marks a colour target kind in [`FrameBuilder::draw_mrt`] to clear to all zeros `(0, 0, 0, 0)` instead of black
/// `(0, 0, 0, 1)`, as WBOIT accumulation buffers require.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zero<K>(pub K);

/// A kind of target a pass draws colour into: [`Float`], [`Rgba8`], or [`Uint`].
#[diagnostic::on_unimplemented(
    message = "a pass draws colour into a target of `Float`, `Rgba8`, or `Uint`, not `{Self}`",
    label = "not a kind of colour target"
)]
pub trait Colour: ReadKind {
    /// What the target holds.
    const KIND: TargetKind;
}

impl Colour for Float {
    const KIND: TargetKind = TargetKind::Float;
}

impl Colour for Rgba8 {
    const KIND: TargetKind = TargetKind::Rgba8;
}

impl Colour for Uint {
    const KIND: TargetKind = TargetKind::Uint;
}

/// The size of a target: a part of its frame's end ([`scale::Full`], [`scale::Half`], [`scale::Quarter`], or
/// [`scale::Eighth`]) or an explicit fixed pixel size ([`scale::Fixed`]).
pub mod scale {
    use super::super::Size;

    /// The end's size.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Full;

    /// Half the end's size each way, rounded up.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Half;

    /// A quarter of the end's size each way, rounded up.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Quarter;

    /// An eighth of the end's size each way, rounded up.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Eighth;

    /// An explicit viewport-independent pixel size (such as a fixed-resolution shadow map).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Fixed(pub Size);
}

impl sealed::Sealed for scale::Full {}
impl sealed::Sealed for scale::Half {}
impl sealed::Sealed for scale::Quarter {}
impl sealed::Sealed for scale::Eighth {}
impl sealed::Sealed for scale::Fixed {}

/// A size of target, as the frame's description names it: scaled from the end or fixed in pixels.
#[diagnostic::on_unimplemented(
    message = "a target is of `scale::Full`, `scale::Half`, `scale::Quarter`, `scale::Eighth`, or \
               `scale::Fixed(Size)`, not `{Self}`",
    label = "not a scale or fixed size of target"
)]
pub trait Scaled: sealed::Sealed + Copy {
    /// The target size it describes.
    fn target_size(self) -> TargetSize;
}

impl Scaled for scale::Full {
    fn target_size(self) -> TargetSize {
        TargetSize::Scaled(Scale::Full)
    }
}

impl Scaled for scale::Half {
    fn target_size(self) -> TargetSize {
        TargetSize::Scaled(Scale::Half)
    }
}

impl Scaled for scale::Quarter {
    fn target_size(self) -> TargetSize {
        TargetSize::Scaled(Scale::Quarter)
    }
}

impl Scaled for scale::Eighth {
    fn target_size(self) -> TargetSize {
        TargetSize::Scaled(Scale::Eighth)
    }
}

impl Scaled for scale::Fixed {
    fn target_size(self) -> TargetSize {
        TargetSize::Fixed(self.0)
    }
}

/// How many samples a target holds of each pixel: [`samples::One`] or [`samples::Four`].
pub mod samples {
    /// One: nothing is multisampled.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct One;

    /// Four, resolved to one as each pass that draws into the target ends, which is what a later pass reads.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Four;
}

impl sealed::Sealed for samples::One {}
impl sealed::Sealed for samples::Four {}

/// A count of samples a target holds, as the frame's description names it.
#[diagnostic::on_unimplemented(
    message = "a target holds `samples::One` or `samples::Four`, not `{Self}`",
    label = "not a count of samples"
)]
pub trait Sampled: sealed::Sealed {
    /// The count it is.
    const SAMPLES: Samples;
}

impl Sampled for samples::One {
    const SAMPLES: Samples = Samples::One;
}

impl Sampled for samples::Four {
    const SAMPLES: Samples = Samples::Four;
}

/// A kind of colour target that holds `N` samples of each pixel: floats and `Rgba8` hold one or four, and whole
/// numbers one, as WebGPU multisamples none.
#[diagnostic::on_unimplemented(
    message = "a target of `{Self}` does not hold `{N}`",
    label = "not a count of samples this kind of target holds",
    note = "a target of whole numbers holds `samples::One`, as WebGPU multisamples none"
)]
pub trait HoldsSamples<N: Sampled>: Colour {}

impl<N: Sampled> HoldsSamples<N> for Float {}

impl<N: Sampled> HoldsSamples<N> for Rgba8 {}

impl HoldsSamples<samples::One> for Uint {}

/// One colour attachment specification for [`FrameBuilder::draw_mrt`]: a colour kind (cleared to black) or [`Zero`]
/// wrapping a colour kind (cleared to all zeros).
pub trait MrtColour<N: Sampled> {
    /// The underlying colour target kind.
    type Kind: HoldsSamples<N>;

    /// The clear load operation for this attachment.
    const LOAD: Load;
}

impl<N: Sampled, K: HoldsSamples<N>> MrtColour<N> for K {
    type Kind = K;

    const LOAD: Load = Load::Clear;
}

impl<N: Sampled, K: HoldsSamples<N>> MrtColour<N> for Zero<K> {
    type Kind = K;

    const LOAD: Load = Load::ClearZero;
}

/// A tuple of 1..=4 colour attachment specs for [`FrameBuilder::draw_mrt`].
pub trait MrtSpec<S: Scaled, N: Sampled> {
    /// The tuple of typed target handles returned by the pass.
    type Targets;

    /// Appends the targets at `size` to `targets` and returns their attachments and typed handles.
    fn make(self, size: TargetSize, targets: &mut Vec<TargetSpec>) -> (Vec<Attachment>, Self::Targets);
}

impl<S: Scaled, N: Sampled, A: MrtColour<N>> MrtSpec<S, N> for (A,) {
    type Targets = (Target<A::Kind, S, N>,);

    fn make(self, size: TargetSize, targets: &mut Vec<TargetSpec>) -> (Vec<Attachment>, Self::Targets) {
        let a = Target::at(next(targets, TargetSpec { kind: A::Kind::KIND, size, samples: N::SAMPLES }));
        let into = vec![Attachment { target: a.named(), load: A::LOAD }];

        (into, (a,))
    }
}

impl<S: Scaled, N: Sampled, A: MrtColour<N>, B: MrtColour<N>> MrtSpec<S, N> for (A, B) {
    type Targets = (Target<A::Kind, S, N>, Target<B::Kind, S, N>);

    fn make(self, size: TargetSize, targets: &mut Vec<TargetSpec>) -> (Vec<Attachment>, Self::Targets) {
        let a = Target::at(next(targets, TargetSpec { kind: A::Kind::KIND, size, samples: N::SAMPLES }));
        let b = Target::at(next(targets, TargetSpec { kind: B::Kind::KIND, size, samples: N::SAMPLES }));
        let into =
            vec![Attachment { target: a.named(), load: A::LOAD }, Attachment { target: b.named(), load: B::LOAD }];

        (into, (a, b))
    }
}

impl<S: Scaled, N: Sampled, A: MrtColour<N>, B: MrtColour<N>, C: MrtColour<N>> MrtSpec<S, N> for (A, B, C) {
    type Targets = (Target<A::Kind, S, N>, Target<B::Kind, S, N>, Target<C::Kind, S, N>);

    fn make(self, size: TargetSize, targets: &mut Vec<TargetSpec>) -> (Vec<Attachment>, Self::Targets) {
        let a = Target::at(next(targets, TargetSpec { kind: A::Kind::KIND, size, samples: N::SAMPLES }));
        let b = Target::at(next(targets, TargetSpec { kind: B::Kind::KIND, size, samples: N::SAMPLES }));
        let c = Target::at(next(targets, TargetSpec { kind: C::Kind::KIND, size, samples: N::SAMPLES }));
        let into = vec![
            Attachment { target: a.named(), load: A::LOAD },
            Attachment { target: b.named(), load: B::LOAD },
            Attachment { target: c.named(), load: C::LOAD },
        ];

        (into, (a, b, c))
    }
}

impl<S: Scaled, N: Sampled, A: MrtColour<N>, B: MrtColour<N>, C: MrtColour<N>, D: MrtColour<N>> MrtSpec<S, N>
    for (A, B, C, D)
{
    type Targets = (Target<A::Kind, S, N>, Target<B::Kind, S, N>, Target<C::Kind, S, N>, Target<D::Kind, S, N>);

    fn make(self, size: TargetSize, targets: &mut Vec<TargetSpec>) -> (Vec<Attachment>, Self::Targets) {
        let a = Target::at(next(targets, TargetSpec { kind: A::Kind::KIND, size, samples: N::SAMPLES }));
        let b = Target::at(next(targets, TargetSpec { kind: B::Kind::KIND, size, samples: N::SAMPLES }));
        let c = Target::at(next(targets, TargetSpec { kind: C::Kind::KIND, size, samples: N::SAMPLES }));
        let d = Target::at(next(targets, TargetSpec { kind: D::Kind::KIND, size, samples: N::SAMPLES }));
        let into = vec![
            Attachment { target: a.named(), load: A::LOAD },
            Attachment { target: b.named(), load: B::LOAD },
            Attachment { target: c.named(), load: C::LOAD },
            Attachment { target: d.named(), load: D::LOAD },
        ];

        (into, (a, b, c, d))
    }
}

/// A tuple of 1..=4 existing colour targets of one scale `S` and sample count `N` for [`FrameBuilder::draw_over_mrt`].
pub trait MrtExisting<S: Scaled, N: Sampled>: Copy {
    /// The attachments naming these targets with [`Load::Keep`].
    fn keep_attachments(self) -> Vec<Attachment>;

    /// The index of the first target in `CreateFrame::targets`, used to resolve the pass's [`TargetSize`].
    fn first_index(self) -> u32;
}

impl<S: Scaled, N: Sampled, A: Colour> MrtExisting<S, N> for (Target<A, S, N>,) {
    fn keep_attachments(self) -> Vec<Attachment> {
        vec![Attachment::keep(self.0.named())]
    }

    fn first_index(self) -> u32 {
        self.0.at
    }
}

impl<S: Scaled, N: Sampled, A: Colour, B: Colour> MrtExisting<S, N> for (Target<A, S, N>, Target<B, S, N>) {
    fn keep_attachments(self) -> Vec<Attachment> {
        vec![Attachment::keep(self.0.named()), Attachment::keep(self.1.named())]
    }

    fn first_index(self) -> u32 {
        self.0.at
    }
}

impl<S: Scaled, N: Sampled, A: Colour, B: Colour, C: Colour> MrtExisting<S, N>
    for (Target<A, S, N>, Target<B, S, N>, Target<C, S, N>)
{
    fn keep_attachments(self) -> Vec<Attachment> {
        vec![Attachment::keep(self.0.named()), Attachment::keep(self.1.named()), Attachment::keep(self.2.named())]
    }

    fn first_index(self) -> u32 {
        self.0.at
    }
}

impl<S: Scaled, N: Sampled, A: Colour, B: Colour, C: Colour, D: Colour> MrtExisting<S, N>
    for (Target<A, S, N>, Target<B, S, N>, Target<C, S, N>, Target<D, S, N>)
{
    fn keep_attachments(self) -> Vec<Attachment> {
        vec![
            Attachment::keep(self.0.named()),
            Attachment::keep(self.1.named()),
            Attachment::keep(self.2.named()),
            Attachment::keep(self.3.named()),
        ]
    }

    fn first_index(self) -> u32 {
        self.0.at
    }
}

/// A target of the frame being built, of the kind `K`, the scale `S`, and `N` samples of each pixel: the output of the
/// pass that drew it, which a later pass reads, tests, or draws over.
pub struct Target<K, S = scale::Full, N = samples::One> {
    at: u32,
    kind: Typed<K, S, N>,
}

/// What a target's handle is typed by, holding none of it.
type Typed<K, S, N> = PhantomData<fn() -> (K, S, N)>;

/// A depth target of the kind `K` ([`Depth32`] by default, or [`Depth16`]), scale `S`, and `N` samples, written by
/// the pass that returned it.
pub type DepthTarget<S = scale::Full, N = samples::One, K = Depth32> = Target<K, S, N>;

impl<K, S, N> Clone for Target<K, S, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K, S, N> Copy for Target<K, S, N> {}

impl<K, S, N> Debug for Target<K, S, N> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Target").field(&self.at).finish()
    }
}

impl<K, S, N> Target<K, S, N> {
    /// The target at `at` of the frame's targets.
    const fn at(at: u32) -> Self {
        Self { at, kind: PhantomData }
    }

    /// The target, as a pass names it.
    const fn named(self) -> super::Target {
        super::Target::Texture(self.at)
    }

    /// The target's index in `CreateFrame::targets`.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.at
    }
}

/// How a draw pass uses depth: [`depth::Off`], [`depth::Write`], [`depth::Write16`], or [`depth::Test`].
pub mod depth {
    use super::{Depth32, DepthTarget, samples, scale};

    /// It uses none.
    #[derive(Debug, Clone, Copy)]
    pub struct Off;

    /// It writes a 32-bit float depth target of its own, cleared to the far plane, which it returns beside its colour.
    #[derive(Debug, Clone, Copy)]
    pub struct Write;

    /// It writes a 16-bit normalised depth target of its own, cleared to the far plane, which it returns beside its
    /// colour.
    #[derive(Debug, Clone, Copy)]
    pub struct Write16;

    /// It tests the depth an earlier pass wrote, of the scale and the samples of the target it draws into.
    #[derive(Debug, Clone, Copy)]
    pub struct Test<'a, S = scale::Full, N = samples::One, K = Depth32>(pub &'a DepthTarget<S, N, K>);
}

/// Keeps [`DepthArg`] to the uses this module gives, [`Scaled`] to its four scales, and [`Sampled`] to its two counts
/// of samples.
mod sealed {
    pub trait Sealed {}
}

impl sealed::Sealed for depth::Off {}

impl sealed::Sealed for depth::Write {}

impl sealed::Sealed for depth::Write16 {}

impl<S, N, K> sealed::Sealed for depth::Test<'_, S, N, K> {}

/// How a draw pass into a target of the scale `S` and `N` samples uses depth, and what it returns: its colour target,
/// and with [`depth::Write`] or [`depth::Write16`] the depth target it wrote, of the same scale and samples, as a
/// pass's targets are all of one size and one count of samples.
#[diagnostic::on_unimplemented(
    message = "a pass into a target of `{S}` and `{N}` uses depth as `depth::Off`, `depth::Write`, `depth::Write16`, \
               or `depth::Test(&depth)` of a depth target of `{S}` and `{N}`, not `{Self}`",
    label = "not a use of depth at this target's scale and samples"
)]
pub trait DepthArg<S: Scaled, N: Sampled>: sealed::Sealed {
    /// What the pass returns of a colour target of the kind `K`.
    type Out<K>;

    /// What a multi-target pass returns of its colour targets `T`.
    type ManyOut<T>;

    /// The use, adding any written depth target at `size` to the frame's `targets`, and what the pass that drew
    /// `colour` returns.
    fn drawn<K>(
        self,
        colour: Target<K, S, N>,
        size: TargetSize,
        targets: &mut Vec<TargetSpec>,
    ) -> (DepthUse, Self::Out<K>);

    /// The use for a multi-target pass, adding any written depth target at `size` and returning `colours` (or
    /// `(colours, depth)`).
    fn drawn_many<T>(self, colours: T, size: TargetSize, targets: &mut Vec<TargetSpec>)
    -> (DepthUse, Self::ManyOut<T>);
}

impl<S: Scaled, N: Sampled> DepthArg<S, N> for depth::Off {
    type Out<K> = Target<K, S, N>;

    type ManyOut<T> = T;

    fn drawn<K>(self, colour: Target<K, S, N>, _: TargetSize, _: &mut Vec<TargetSpec>) -> (DepthUse, Target<K, S, N>) {
        (DepthUse::Off, colour)
    }

    fn drawn_many<T>(self, colours: T, _: TargetSize, _: &mut Vec<TargetSpec>) -> (DepthUse, T) {
        (DepthUse::Off, colours)
    }
}

impl<S: Scaled, N: Sampled> DepthArg<S, N> for depth::Write {
    type Out<K> = (Target<K, S, N>, DepthTarget<S, N>);

    type ManyOut<T> = (T, DepthTarget<S, N>);

    fn drawn<K>(
        self,
        colour: Target<K, S, N>,
        size: TargetSize,
        targets: &mut Vec<TargetSpec>,
    ) -> (DepthUse, Self::Out<K>) {
        let at = next(targets, TargetSpec { kind: TargetKind::Depth, size, samples: N::SAMPLES });

        (DepthUse::Write(super::Target::Texture(at)), (colour, Target::at(at)))
    }

    fn drawn_many<T>(
        self,
        colours: T,
        size: TargetSize,
        targets: &mut Vec<TargetSpec>,
    ) -> (DepthUse, Self::ManyOut<T>) {
        let at = next(targets, TargetSpec { kind: TargetKind::Depth, size, samples: N::SAMPLES });

        (DepthUse::Write(super::Target::Texture(at)), (colours, Target::at(at)))
    }
}

impl<S: Scaled, N: Sampled> DepthArg<S, N> for depth::Write16 {
    type Out<K> = (Target<K, S, N>, DepthTarget<S, N, Depth16>);

    type ManyOut<T> = (T, DepthTarget<S, N, Depth16>);

    fn drawn<K>(
        self,
        colour: Target<K, S, N>,
        size: TargetSize,
        targets: &mut Vec<TargetSpec>,
    ) -> (DepthUse, Self::Out<K>) {
        let at = next(targets, TargetSpec { kind: TargetKind::Depth16, size, samples: N::SAMPLES });

        (DepthUse::Write(super::Target::Texture(at)), (colour, Target::at(at)))
    }

    fn drawn_many<T>(
        self,
        colours: T,
        size: TargetSize,
        targets: &mut Vec<TargetSpec>,
    ) -> (DepthUse, Self::ManyOut<T>) {
        let at = next(targets, TargetSpec { kind: TargetKind::Depth16, size, samples: N::SAMPLES });

        (DepthUse::Write(super::Target::Texture(at)), (colours, Target::at(at)))
    }
}

impl<S: Scaled, N: Sampled, D: DepthKind> DepthArg<S, N> for depth::Test<'_, S, N, D> {
    type Out<K> = Target<K, S, N>;

    type ManyOut<T> = T;

    fn drawn<K>(self, colour: Target<K, S, N>, _: TargetSize, _: &mut Vec<TargetSpec>) -> (DepthUse, Target<K, S, N>) {
        (DepthUse::Test(super::Target::Texture(self.0.at)), colour)
    }

    fn drawn_many<T>(self, colours: T, _: TargetSize, _: &mut Vec<TargetSpec>) -> (DepthUse, T) {
        (DepthUse::Test(super::Target::Texture(self.0.at)), colours)
    }
}

/// Adds `spec` to `targets`, and answers its place.
fn next(targets: &mut Vec<TargetSpec>, spec: TargetSpec) -> u32 {
    // A frame has a handful of targets, far below what a `u32` counts.
    let at = u32::try_from(targets.len()).unwrap_or(u32::MAX);
    targets.push(spec);

    at
}

/// A target a pass may read: one of floats or normalised bytes of any samples, read as the one they were resolved to,
/// or one of whole numbers or of depth of one sample, as a depth of four is never read.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a target a pass reads",
    label = "a depth of four samples is tested and written, and never read",
    note = "write the depth a pass reads at `samples::One`, in a pass of its own"
)]
pub trait Readable {
    /// The kind of target it is, as a pass reads it.
    type Kind;

    /// The target, as a pass names it.
    fn named(self) -> super::Target;
}

impl<S, N> Readable for Target<Float, S, N> {
    type Kind = Float;

    fn named(self) -> super::Target {
        Self::named(self)
    }
}

impl<S, N> Readable for Target<Rgba8, S, N> {
    type Kind = Float;

    fn named(self) -> super::Target {
        Self::named(self)
    }
}

impl<S> Readable for Target<Uint, S, samples::One> {
    type Kind = Uint;

    fn named(self) -> super::Target {
        Self::named(self)
    }
}

impl<S> Readable for Target<Depth32, S, samples::One> {
    type Kind = Depth32;

    fn named(self) -> super::Target {
        Self::named(self)
    }
}

impl<S> Readable for Target<Depth16, S, samples::One> {
    type Kind = Depth16;

    fn named(self) -> super::Target {
        Self::named(self)
    }
}

/// Targets a pass reads, in order, as a tuple of up to eight, `()` for none: what earlier passes returned, so a pass
/// reads only what an earlier pass wrote.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not targets a pass reads",
    label = "a pass reads a tuple of up to eight targets earlier passes returned",
    note = "write what it reads as a tuple: `()`, `(scene,)`, `(scene, depth)`"
)]
pub trait ReadTargets {
    /// The kinds of the targets, in order: `(Float, Depth32)`.
    type Kinds;

    /// The targets, as a pass names them.
    fn named(self) -> Vec<super::Target>;
}

impl ReadTargets for () {
    type Kinds = ();

    fn named(self) -> Vec<super::Target> {
        Vec::new()
    }
}

impl<A: Readable> ReadTargets for (A,) {
    type Kinds = (A::Kind,);

    fn named(self) -> Vec<super::Target> {
        vec![self.0.named()]
    }
}

impl<A: Readable, B: Readable> ReadTargets for (A, B) {
    type Kinds = (A::Kind, B::Kind);

    fn named(self) -> Vec<super::Target> {
        vec![self.0.named(), self.1.named()]
    }
}

impl<A: Readable, B: Readable, C: Readable> ReadTargets for (A, B, C) {
    type Kinds = (A::Kind, B::Kind, C::Kind);

    fn named(self) -> Vec<super::Target> {
        vec![self.0.named(), self.1.named(), self.2.named()]
    }
}

impl<A: Readable, B: Readable, C: Readable, D: Readable> ReadTargets for (A, B, C, D) {
    type Kinds = (A::Kind, B::Kind, C::Kind, D::Kind);

    fn named(self) -> Vec<super::Target> {
        vec![self.0.named(), self.1.named(), self.2.named(), self.3.named()]
    }
}

impl<A: Readable, B: Readable, C: Readable, D: Readable, E: Readable> ReadTargets for (A, B, C, D, E) {
    type Kinds = (A::Kind, B::Kind, C::Kind, D::Kind, E::Kind);

    fn named(self) -> Vec<super::Target> {
        vec![self.0.named(), self.1.named(), self.2.named(), self.3.named(), self.4.named()]
    }
}

impl<A: Readable, B: Readable, C: Readable, D: Readable, E: Readable, F: Readable> ReadTargets for (A, B, C, D, E, F) {
    type Kinds = (A::Kind, B::Kind, C::Kind, D::Kind, E::Kind, F::Kind);

    fn named(self) -> Vec<super::Target> {
        vec![self.0.named(), self.1.named(), self.2.named(), self.3.named(), self.4.named(), self.5.named()]
    }
}

impl<A: Readable, B: Readable, C: Readable, D: Readable, E: Readable, F: Readable, G: Readable> ReadTargets
    for (A, B, C, D, E, F, G)
{
    type Kinds = (A::Kind, B::Kind, C::Kind, D::Kind, E::Kind, F::Kind, G::Kind);

    fn named(self) -> Vec<super::Target> {
        vec![
            self.0.named(),
            self.1.named(),
            self.2.named(),
            self.3.named(),
            self.4.named(),
            self.5.named(),
            self.6.named(),
        ]
    }
}

impl<A: Readable, B: Readable, C: Readable, D: Readable, E: Readable, F: Readable, G: Readable, H: Readable> ReadTargets
    for (A, B, C, D, E, F, G, H)
{
    type Kinds = (A::Kind, B::Kind, C::Kind, D::Kind, E::Kind, F::Kind, G::Kind, H::Kind);

    fn named(self) -> Vec<super::Target> {
        vec![
            self.0.named(),
            self.1.named(),
            self.2.named(),
            self.3.named(),
            self.4.named(),
            self.5.named(),
            self.6.named(),
            self.7.named(),
        ]
    }
}

/// Targets of the kinds an effect reads, `R`, in its order: `(Target<Float>, Target<Uint>)` for `(Float, Uint)`.
#[diagnostic::on_unimplemented(
    message = "the effect reads `{R}`, and these targets are `{Self}`",
    label = "targets of other kinds than the effect reads",
    note = "an effect takes a tuple of targets of the kinds it was made to read, in the order it reads them"
)]
pub trait ReadsAs<R> {
    /// The targets, as a pass names them.
    fn named(self) -> Vec<super::Target>;
}

impl<T: ReadTargets> ReadsAs<T::Kinds> for T {
    fn named(self) -> Vec<super::Target> {
        ReadTargets::named(self)
    }
}

/// An effect drawn by a pass: the effect, the targets it reads, and what it binds besides.
#[derive(Debug, Clone)]
pub struct Effect<R> {
    drawn: EffectId<R>,
    reads: Vec<super::Target>,
    bindings: Vec<Bind>,
}

impl<R: Reads> Effect<R> {
    /// `effect`, reading `reads`, targets of the kinds it was made to read, in its order, and binding nothing besides.
    #[must_use]
    pub fn new(effect: &EffectId<R>, reads: impl ReadsAs<R>) -> Self {
        Self { drawn: *effect, reads: reads.named(), bindings: Vec::new() }
    }

    /// The effect, binding `bindings` in the groups after its first, as a placement binds what its program binds.
    #[must_use]
    pub fn bound(self, bindings: Vec<Bind>) -> Self {
        Self { bindings, ..self }
    }

    /// The pass, drawing into `into`.
    fn does(self, into: super::Target) -> Does {
        Does::Effect { program: self.drawn.program(), reads: self.reads, into, bindings: self.bindings }
    }
}

/// A draw onto the frame's end, the last pass, using depth as `D` says, a depth of the end's own size and of one
/// sample, as the end holds one, and reading the targets `T`, `()` for none.
#[derive(Debug, Clone, Copy)]
pub struct Onto<D, T = ()>(pub D, pub T);

/// A depth-only draw onto an [`Ends::Depth`] frame's end, clearing depth to the far plane (`1.0`) with zero colour
/// attachments, and reading the targets `T`, `()` for none.
#[derive(Debug, Clone, Copy)]
pub struct OntoDepth<T = ()>(pub T);

/// What writes a frame's end, its last pass: an [`Effect`], a draw [`Onto`] its colour end, or [`OntoDepth`] onto its
/// depth end.
#[diagnostic::on_unimplemented(
    message = "a frame ends with an `Effect`, `Onto`, or `OntoDepth`, not `{Self}`",
    label = "not a pass that writes the end"
)]
pub trait Last {
    /// The pass, adding what it needs to the frame's `targets`.
    fn does(self, targets: &mut Vec<TargetSpec>) -> Does;
}

impl<R: Reads> Last for Effect<R> {
    fn does(self, _: &mut Vec<TargetSpec>) -> Does {
        Self::does(self, super::Target::End)
    }
}

impl<D: DepthArg<scale::Full, samples::One>, T: ReadTargets> Last for Onto<D, T> {
    fn does(self, targets: &mut Vec<TargetSpec>) -> Does {
        // The end is no target of the frame's, and nothing reads what the last pass returns.
        let (depth, _) = self.0.drawn(
            Target::<Float, scale::Full, samples::One>::at(u32::MAX),
            TargetSize::Scaled(Scale::Full),
            targets,
        );

        Does::Draw { into: vec![Attachment::clear(super::Target::End)], depth, reads: self.1.named() }
    }
}

impl<T: ReadTargets> Last for OntoDepth<T> {
    fn does(self, _: &mut Vec<TargetSpec>) -> Does {
        Does::Depth { depth: DepthUse::Write(super::Target::End), reads: self.0.named() }
    }
}

/// A compute pass of the frame being built, as [`FrameBuilder::compute`] answers it: what [`FrameBuilder::reads_last`]
/// is told of. One no pass reads the last cycle through needs no name.
#[derive(Debug, Clone, Copy)]
pub struct ComputePass {
    at: u32,
    name: PassName,
}

/// The targets a compute pass reads as the last cycle left them.
#[derive(Debug)]
struct ReadsLast {
    pass: ComputePass,
    reads: Vec<super::Target>,
}

/// A frame's description, built a pass at a time, the last by [`FrameBuilder::finish`].
#[derive(Debug)]
pub struct FrameBuilder {
    ends: Ends,
    targets: Vec<TargetSpec>,
    passes: Vec<PassSpec>,
    last: Vec<ReadsLast>,
}

impl FrameBuilder {
    /// A frame that ends as `ends` says, with no passes yet.
    #[must_use]
    pub const fn on(ends: Ends) -> Self {
        Self { ends, targets: Vec::new(), passes: Vec::new(), last: Vec::new() }
    }

    /// A compute-only frame (`Ends::Compute`) with no render target or window, finished with
    /// [`finish_compute`](Self::finish_compute).
    #[must_use]
    pub const fn compute_only() -> Self {
        Self::on(Ends::Compute)
    }

    /// A pass, `P`, the placements that join it drawing into a new target of `K` at the scale `S` holding `N` samples
    /// of each pixel, cleared, using depth as `depth` says, and reading `reads`, targets earlier passes returned, in
    /// order. Answers the target, and with [`depth::Write`] the depth it wrote, of the same scale and samples.
    pub fn draw<P: Pass, K: HoldsSamples<N>, S: Scaled, N: Sampled, D: DepthArg<S, N>>(
        &mut self,
        _: P,
        _: K,
        size: S,
        _: N,
        depth: D,
        reads: impl ReadTargets,
    ) -> D::Out<K> {
        let target_size = size.target_size();
        let spec = TargetSpec { kind: K::KIND, size: target_size, samples: N::SAMPLES };
        let colour = Target::at(next(&mut self.targets, spec));
        let (used, out) = depth.drawn(colour, target_size, &mut self.targets);
        let into = vec![Attachment::clear(colour.named())];
        self.add::<P>(Does::Draw { into, depth: used, reads: reads.named() });

        out
    }

    /// A pass, `P`, the placements that join it drawing into 1..=4 new colour targets specified by `colours` (for
    /// example `(Float, Rgba8, Rgba8)` or `(Zero(Float), Float)`) at scale `S` and sample count `N`, using `depth` and
    /// reading `reads`. Answers the tuple of targets, and with [`depth::Write`] the depth it wrote beside them.
    pub fn draw_mrt<P: Pass, S: Scaled, N: Sampled, C: MrtSpec<S, N>, D: DepthArg<S, N>>(
        &mut self,
        _: P,
        colours: C,
        size: S,
        _: N,
        depth: D,
        reads: impl ReadTargets,
    ) -> D::ManyOut<C::Targets> {
        let target_size = size.target_size();
        let (into, made) = colours.make(target_size, &mut self.targets);
        let (used, out) = depth.drawn_many(made, target_size, &mut self.targets);
        self.add::<P>(Does::Draw { into, depth: used, reads: reads.named() });

        out
    }

    /// A pass, `P`, the placements that join it drawing over what earlier passes drew into `target`, using depth as
    /// `depth` says, and reading `reads`. Answers the target as this pass leaves it, and with [`depth::Write`] the
    /// depth it wrote.
    pub fn draw_over<P: Pass, K: Colour, S: Scaled, N: Sampled, D: DepthArg<S, N>>(
        &mut self,
        _: P,
        target: Target<K, S, N>,
        depth: D,
        reads: impl ReadTargets,
    ) -> D::Out<K> {
        let target_size =
            self.targets.get(target.at as usize).map_or(TargetSize::Scaled(Scale::Full), |spec| spec.size);
        let (used, out) = depth.drawn(target, target_size, &mut self.targets);
        let into = vec![Attachment::keep(target.named())];
        self.add::<P>(Does::Draw { into, depth: used, reads: reads.named() });

        out
    }

    /// A pass, `P`, the placements that join it drawing over 1..=4 existing colour targets `targets` of the same scale
    /// `S` and sample count `N` (preserving their prior contents with [`Load::Keep`]), using `depth` and reading
    /// `reads`.
    pub fn draw_over_mrt<P: Pass, S: Scaled, N: Sampled, C: MrtExisting<S, N>, D: DepthArg<S, N>>(
        &mut self,
        _: P,
        targets: C,
        depth: D,
        reads: impl ReadTargets,
    ) -> D::ManyOut<C> {
        let target_size =
            self.targets.get(targets.first_index() as usize).map_or(TargetSize::Scaled(Scale::Full), |spec| spec.size);
        let into = targets.keep_attachments();
        let (used, out) = depth.drawn_many(targets, target_size, &mut self.targets);
        self.add::<P>(Does::Draw { into, depth: used, reads: reads.named() });

        out
    }

    /// A depth-only pass, `P`, writing into a new depth target of `K` ([`Depth32`] or [`Depth16`]) at the size `size`
    /// holding `N` samples of each pixel, cleared to the far plane, with no colour target, and reading `reads`.
    /// Suitable for shadow maps and depth prepasses; picking is skipped automatically. Answers the depth target.
    pub fn depth<P: Pass, K: DepthKind, S: Scaled, N: Sampled>(
        &mut self,
        _: P,
        _: K,
        size: S,
        _: N,
        reads: impl ReadTargets,
    ) -> Target<K, S, N> {
        let at = next(&mut self.targets, TargetSpec { kind: K::KIND, size: size.target_size(), samples: N::SAMPLES });
        let mut pass =
            PassSpec::of::<P>(Does::Depth { depth: DepthUse::Write(super::Target::Texture(at)), reads: reads.named() });
        pass.picking = super::PassPicking::Skipped;
        self.passes.push(pass);

        Target::at(at)
    }

    /// A depth-only pass, `P`, drawing further geometry into an existing depth target `target` without clearing it,
    /// with no colour target, and reading `reads`. Picking is skipped automatically. Answers the depth target.
    pub fn depth_over<P: Pass, K: DepthKind, S: Scaled, N: Sampled>(
        &mut self,
        _: P,
        target: Target<K, S, N>,
        reads: impl ReadTargets,
    ) -> Target<K, S, N> {
        let mut pass = PassSpec::of::<P>(Does::Depth {
            depth: DepthUse::Test(super::Target::Texture(target.at)),
            reads: reads.named(),
        });
        pass.picking = super::PassPicking::Skipped;
        self.passes.push(pass);

        target
    }

    /// A compute pass, `P`, which runs every dispatch that joins it and draws into nothing: what they write is read by
    /// the passes after it in the same `Render` (ADR-0026). Finish a compute-only frame with
    /// [`finish_compute`](Self::finish_compute) and a drawn frame with [`finish`](Self::finish).
    ///
    /// It reads `reads`, targets earlier passes returned, in order, as a draw does, `()` for none: each as this cycle's
    /// passes before it leave it. Answers the pass, which [`reads_last`](Self::reads_last) has read what the last cycle
    /// left as well.
    pub fn compute<P: Pass>(&mut self, _: P, reads: impl ReadTargets) -> ComputePass {
        // A frame has a handful of passes, far below what a `u32` counts.
        let at = u32::try_from(self.passes.len()).unwrap_or(u32::MAX);
        self.add::<P>(Does::Compute { reads: reads.named() });

        ComputePass { at, name: PassName::of::<P>() }
    }

    /// Has the compute pass `pass` read `reads`, targets passes after it return, as the last cycle that drew the frame
    /// left them, where what [`compute`](Self::compute) is given it reads as this cycle's earlier passes leave it
    /// (ADR-0026). A target no cycle has drawn into since it was made, in the frame's first cycle and the first after
    /// its end changes size, reads as zeros, for depth the near plane.
    ///
    /// It binds them at group 0 after what `compute` was given, which begins at binding 0, in the order they are given
    /// here, over as many calls as there are. The frame is refused as it is finished when an earlier pass than `pass`
    /// writes one, as the pass would read this cycle's drawing, or when the pass reads one twice.
    pub fn reads_last(&mut self, pass: ComputePass, reads: impl ReadTargets) {
        self.last.push(ReadsLast { pass, reads: reads.named() });
    }

    /// A pass, `P`, drawing `effect` over a new target of `K` at the scale `S`, of one sample, as an effect draws one
    /// sample a pixel. Answers the target.
    pub fn effect<P: Pass, R: Reads, K: Colour, S: Scaled>(
        &mut self,
        _: P,
        effect: Effect<R>,
        _: K,
        size: S,
    ) -> Target<K, S> {
        let into =
            next(&mut self.targets, TargetSpec { kind: K::KIND, size: size.target_size(), samples: Samples::One });
        self.add::<P>(effect.does(super::Target::Texture(into)));

        Target::at(into)
    }

    /// The frame, its last pass, `P`, writing its end as `last` says: refused at once, before anything is sent, when
    /// two of its passes are of one type, or a compute pass is to read what it cannot.
    ///
    /// # Errors
    ///
    /// [`FrameRefused::Repeated`], naming the later of two passes of one type; and [`FrameRefused::Pass`], naming a
    /// compute pass, with [`PassRefused::Overwritten`] when it is to read what the last cycle left in a target an
    /// earlier pass writes, [`PassRefused::ReadsTwice`] when it reads one target twice, and [`PassRefused::NotCompute`]
    /// when another builder's pass was given to read it.
    pub fn finish<P: Pass>(mut self, _: P, last: impl Last) -> Result<CreateFrame, FrameRefused> {
        let does = last.does(&mut self.targets);
        let is_depth = matches!(does, Does::Depth { .. });
        self.add::<P>(does);
        if is_depth {
            self.unpicked();
        }
        for (pass, at) in self.passes.iter().zip(0..) {
            let repeated = self.passes[..at as usize].iter().any(|before| before.repeats(pass));
            if repeated {
                return Err(FrameRefused::Repeated { pass: at });
            }
        }
        self.read_last()?;

        Ok(CreateFrame { ends: self.ends, targets: self.targets, passes: self.passes })
    }

    /// Finishes a compute-only frame (`Ends::Compute`), refusing empty frames, targets, non-compute passes, or
    /// repeated pass types at once before sending.
    ///
    /// # Errors
    ///
    /// Returns [`FrameRefused::Empty`], [`FrameRefused::Targets`], [`FrameRefused::Unended`],
    /// [`FrameRefused::Repeated`], or [`FrameRefused::Pass`] with [`PassRefused::ComputeOnly`] or, for what a pass
    /// reads, as [`finish`](Self::finish) refuses it.
    pub fn finish_compute(mut self) -> Result<CreateFrame, FrameRefused> {
        if self.ends != Ends::Compute {
            return Err(FrameRefused::Unended);
        }
        if self.passes.is_empty() {
            return Err(FrameRefused::Empty);
        }
        if !self.targets.is_empty() {
            return Err(FrameRefused::Targets);
        }
        for (pass, at) in self.passes.iter().zip(0..) {
            if self.passes[..at as usize].iter().any(|before| before.repeats(pass)) {
                return Err(FrameRefused::Repeated { pass: at });
            }
            if !matches!(pass.does, Does::Compute { .. }) {
                return Err(FrameRefused::Pass { pass: at, why: PassRefused::ComputeOnly });
            }
        }
        self.read_last()?;

        Ok(CreateFrame { ends: self.ends, targets: self.targets, passes: self.passes })
    }

    /// Marks the most recently added pass [`PassPicking::Skipped`](super::PassPicking::Skipped) so purely visual FX
    /// draw passes (such as additive bloom sprites or motion-blur trails) do not interfere with picking or inspection.
    pub fn unpicked(&mut self) -> &mut Self {
        if let Some(last) = self.passes.last_mut() {
            last.picking = super::PassPicking::Skipped;
        }
        self
    }

    /// Adds what each compute pass reads as the last cycle left it after what it reads besides, and checks that it does:
    /// that no pass before it writes any of it, and that no compute pass reads one target twice.
    fn read_last(&mut self) -> Result<(), FrameRefused> {
        for ReadsLast { pass: ComputePass { at, name }, reads: last } in mem::take(&mut self.last) {
            let refused = |why| FrameRefused::Pass { pass: at, why };
            let overwritten = self.passes.iter().take(at as usize).any(|before| {
                last.iter().any(|read| match read {
                    super::Target::Texture(target) => before.does.writes_texture(*target),
                    super::Target::End => false,
                })
            });
            let reads = match self.passes.get_mut(at as usize) {
                Some(PassSpec { name: found, does: Does::Compute { reads }, .. }) if *found == name => reads,
                Some(_) | None => return Err(refused(PassRefused::NotCompute)),
            };
            if overwritten {
                return Err(refused(PassRefused::Overwritten));
            }
            reads.extend(last);
        }
        for (pass, at) in self.passes.iter().zip(0..) {
            if pass.does.computes_twice() {
                return Err(FrameRefused::Pass { pass: at, why: PassRefused::ReadsTwice });
            }
        }

        Ok(())
    }

    /// Adds the pass `P`, doing as `does` says.
    fn add<P: Pass>(&mut self, does: Does) {
        self.passes.push(PassSpec::of::<P>(does));
    }
}

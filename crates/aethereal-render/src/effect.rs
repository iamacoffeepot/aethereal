//! Effects: programs drawn once over a whole target in an effect pass, reading targets earlier passes of the frame
//! wrote (ADR-0025), or none, as a sky or a ray tracer that begins a frame reads none. An effect is a fragment stage
//! alone; the renderer draws one triangle over the target with a vertex stage of its own.

use crate::frame::builder::{Depth16, Depth32, Float, Rgba8, Uint};
use crate::program::{Binding, BindingKind, Blend, ProgramId, ProgramRefused};
use crate::shape::Shape;
use aethereal_actor::Bytes;
use aethereal_data::{
    Bare, Bound, Boundary, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Str, Writer,
};
use core::fmt::{self, Debug, Formatter};
use core::marker::PhantomData;

/// Asks the renderer for an effect: the fragment stage `fragment` of the WGSL the blob `wgsl` holds as UTF-8, drawn
/// over the whole of a target of the shape `shape`, which holds no depth and one colour target, blending by `blend`. It
/// reads the targets `reads` names, the first at `@group(0) @binding(0)`, the next at binding 1, and binds what
/// `bindings` lists in the groups after. Group 0 is its reads' whatever their count: one that reads none binds
/// nothing there, and what it lists still begins at group 1. Answered with [`Effected`].
///
/// Its fragment stage may read the target's pixel, `@builtin(position)`, and where it is across the target from its
/// top left, `@location(0) uv: vec2<f32>`, from zero to one. Targets of a frame may be of other sizes (ADR-0025:
/// `Scale`), so `uv` is the same place across a target of any size, and a target read through a sampler at `uv` is
/// read at the place shaded whatever its size. A pixel of one is the same pixel of another only when both are of one
/// scale: an effect that reads a target of another scale with `textureLoad` scales the pixel itself, by
/// `textureDimensions`, as WebGPU answers a load past a texture's edge with zero or with a texel inside it, never an
/// error. The WGSL travels as a blob, as a program's does.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.render.create_effect")]
pub struct CreateEffect {
    pub wgsl: Bytes,
    pub fragment: Str,
    pub reads: Vec<Read>,
    pub bindings: Vec<Binding>,
    pub blend: Blend,
    pub shape: Shape,
}

impl CreateEffect {
    /// Starts an opaque full-screen effect from `wgsl` and `fragment` targeting `shape`, with no pass reads or extra
    /// bindings yet.
    #[must_use]
    pub fn new(wgsl: Bytes, fragment: Str, shape: Shape) -> Self {
        Self { wgsl, fragment, reads: Vec::new(), bindings: Vec::new(), blend: Blend::Opaque, shape }
    }

    /// Sets the frame targets read at group 0.
    #[must_use]
    pub fn with_reads(mut self, reads: Vec<Read>) -> Self {
        self.reads = reads;
        self
    }

    /// Replaces the extra bindings (group 1 and above) with `bindings`.
    #[must_use]
    pub fn with_bindings(mut self, bindings: Vec<Binding>) -> Self {
        self.bindings = bindings;
        self
    }

    /// Appends one extra binding (group 1 and above).
    #[must_use]
    pub fn with_binding(mut self, group: u32, binding: u32, kind: BindingKind) -> Self {
        self.bindings.push(Binding { group, binding, kind });
        self
    }

    /// Sets the effect's blend mode.
    #[must_use]
    pub const fn with_blend(mut self, blend: Blend) -> Self {
        self.blend = blend;
        self
    }
}

/// What an effect, a draw program, or a compute program reads of a target, and how its shader declares it. A target of
/// four samples is read as its resolved one, and a depth of four samples is never read (ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.read")]
pub enum Read {
    /// A target of floats or normalised bytes, `texture_2d<f32>`.
    Float,
    /// A target of whole numbers, `texture_2d<u32>`.
    Uint,
    /// A depth target, `texture_depth_2d`.
    Depth,
}

/// An effect the renderer made: the program an effect pass names, and what it reads, in order.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.made_effect")]
pub struct MadeEffect {
    pub(crate) program: ProgramId,
    pub(crate) reads: Vec<Read>,
}

impl MadeEffect {
    /// The program an effect pass names.
    #[must_use]
    pub const fn program(&self) -> ProgramId {
        self.program
    }

    /// What it reads, in order.
    #[must_use]
    pub fn reads(&self) -> &[Read] {
        &self.reads
    }
}

/// What the renderer answers [`CreateEffect`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.effected")]
pub enum Effected {
    Made(MadeEffect),
    Refused(ProgramRefused),
}

/// A kind of target an effect reads: [`Float`], [`Rgba8`], [`Uint`], [`Depth32`], or [`Depth16`].
#[diagnostic::on_unimplemented(
    message = "an effect reads targets of `Float`, `Rgba8`, `Uint`, `Depth32`, or `Depth16`, not `{Self}`",
    label = "not a kind of target"
)]
pub trait ReadKind {
    /// How it is read.
    const READ: Read;
}

impl ReadKind for Float {
    const READ: Read = Read::Float;
}

impl ReadKind for Rgba8 {
    const READ: Read = Read::Float;
}

impl ReadKind for Uint {
    const READ: Read = Read::Uint;
}

impl ReadKind for Depth32 {
    const READ: Read = Read::Depth;
}

impl ReadKind for Depth16 {
    const READ: Read = Read::Depth;
}

/// What an effect reads, in order, as a tuple of the kinds of its targets: `(Float, Uint)`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not what an effect reads",
    label = "an effect reads a tuple of up to eight kinds of target",
    note = "use a tuple of `Float`, `Rgba8`, `Uint`, `Depth32`, `Depth16`: `()`, `(Float,)`, `(Float, Uint)`"
)]
pub trait Reads: 'static {
    /// How each is read, in order.
    const READS: &'static [Read];
}

/// An effect that reads no target: one that begins a frame, as a sky or a ray tracer does.
impl Reads for () {
    const READS: &'static [Read] = &[];
}

impl<A: ReadKind + 'static> Reads for (A,) {
    const READS: &'static [Read] = &[A::READ];
}

impl<A: ReadKind + 'static, B: ReadKind + 'static> Reads for (A, B) {
    const READS: &'static [Read] = &[A::READ, B::READ];
}

impl<A: ReadKind + 'static, B: ReadKind + 'static, C: ReadKind + 'static> Reads for (A, B, C) {
    const READS: &'static [Read] = &[A::READ, B::READ, C::READ];
}

impl<A: ReadKind + 'static, B: ReadKind + 'static, C: ReadKind + 'static, D: ReadKind + 'static> Reads
    for (A, B, C, D)
{
    const READS: &'static [Read] = &[A::READ, B::READ, C::READ, D::READ];
}

impl<A: ReadKind + 'static, B: ReadKind + 'static, C: ReadKind + 'static, D: ReadKind + 'static, E: ReadKind + 'static>
    Reads for (A, B, C, D, E)
{
    const READS: &'static [Read] = &[A::READ, B::READ, C::READ, D::READ, E::READ];
}

impl<
    A: ReadKind + 'static,
    B: ReadKind + 'static,
    C: ReadKind + 'static,
    D: ReadKind + 'static,
    E: ReadKind + 'static,
    F: ReadKind + 'static,
> Reads for (A, B, C, D, E, F)
{
    const READS: &'static [Read] = &[A::READ, B::READ, C::READ, D::READ, E::READ, F::READ];
}

impl<
    A: ReadKind + 'static,
    B: ReadKind + 'static,
    C: ReadKind + 'static,
    D: ReadKind + 'static,
    E: ReadKind + 'static,
    F: ReadKind + 'static,
    G: ReadKind + 'static,
> Reads for (A, B, C, D, E, F, G)
{
    const READS: &'static [Read] = &[A::READ, B::READ, C::READ, D::READ, E::READ, F::READ, G::READ];
}

impl<
    A: ReadKind + 'static,
    B: ReadKind + 'static,
    C: ReadKind + 'static,
    D: ReadKind + 'static,
    E: ReadKind + 'static,
    F: ReadKind + 'static,
    G: ReadKind + 'static,
    H: ReadKind + 'static,
> Reads for (A, B, C, D, E, F, G, H)
{
    const READS: &'static [Read] = &[A::READ, B::READ, C::READ, D::READ, E::READ, F::READ, G::READ, H::READ];
}

/// An effect, typed by what it reads, `EffectId<(Float, Uint)>`: what a frame's builder takes targets of those kinds
/// for and no others. It is made only from the renderer's answer, when the answer reads what `R` says. On the wire it
/// is the program's id alone, as a guest names it; the renderer checks what an effect pass reads against what the
/// effect was made to read, whatever a sender claims.
pub struct EffectId<R> {
    program: ProgramId,
    reads: PhantomData<fn() -> R>,
}

impl<R: Reads> EffectId<R> {
    /// The effect `made`, when it reads what `R` says: none when it reads anything else.
    #[must_use]
    pub fn of(made: &MadeEffect) -> Option<Self> {
        let reads_as = made.reads == R::READS;

        reads_as.then_some(Self { program: made.program, reads: PhantomData })
    }
}

impl<R> EffectId<R> {
    /// The program an effect pass names.
    #[must_use]
    pub const fn program(&self) -> ProgramId {
        self.program
    }
}

impl<R> Clone for EffectId<R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<R> Copy for EffectId<R> {}

impl<R> Debug for EffectId<R> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("EffectId").field("program", &self.program).finish()
    }
}

impl<R> PartialEq for EffectId<R> {
    fn eq(&self, other: &Self) -> bool {
        self.program == other.program
    }
}

impl<R> Eq for EffectId<R> {}

/// Written as its program's id: what it reads is its type's, and the renderer's to check.
impl<R> Schema for EffectId<R> {
    const SHAPE: aethereal_data::Shape = ProgramId::SHAPE;
}

impl<R, B: Boundary> Encode<B> for EffectId<R> {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.program.encode(out)
    }
}

impl<R, B: Boundary> Decode<B> for EffectId<R> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self { program: ProgramId::decode(input)?, reads: PhantomData })
    }
}

impl<R> Plain for EffectId<R> where Self: Encode<Bare> + Decode<Bare> {}

impl<R, B: Boundary> Element<B> for EffectId<R> {}

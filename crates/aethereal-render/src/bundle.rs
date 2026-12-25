//! Atomic multi-resource GPU creation bundles and safe reverse-dependency teardown (ADR-0021, ADR-0025).
//!
//! Instead of chaining a multi-step CPS waterfall of `CreateUniforms` -> `CreateMesh` -> `CreateProgram` ->
//! `CreateEffect` -> `CreateFrame` -> `Place` asks, an actor builds a [`CreateBundle`] with [`BundleBuilder`], wiring
//! later steps to earlier steps through typed [`Slot`] handles. The renderer validates and creates every step
//! atomically in one turn, rolling back all earlier allocations on any refusal so zero GPU memory or slots leak, and
//! answers with [`BundleHandles`] supporting safe reverse-dependency teardown via [`BundleHandles::releases`] and
//! [`BundleHandles::release_all`].

use crate::compute::{ComputeId, CreateCompute};
use crate::dispatch::{CreateDispatch, Dispatch, DispatchId, DispatchRefused, Invocations, Runs};
use crate::effect::{CreateEffect, EffectId, MadeEffect, Reads};
use crate::frame::{
    Attachment, CreateFrame, DepthUse, Does, Ends, Frame, FrameId, FrameRefused, PassPicking, PassSpec, Target,
    TargetSpec,
};
use crate::instances::{CreateInstances, InstancesId, InstancesRefused};
use crate::mesh::{CreateMesh, FullscreenQuad, MeshId, MeshRefused};
use crate::pass::{Pass, PassName};
use crate::placement::{
    Bind, ComparisonSampling, Drawn, Join, Place, PlacementId, PlacementRefused, Resource, Sampling,
};
use crate::program::{CreateProgram, ProgramId, ProgramRefused};
use crate::rendering::Release;
use crate::storage::{CreateStorage, CreateZeroedStorage, StorageId, StorageRefused};
use crate::texture::{CreateTexture, CreateTexture3d, Texture3dId, Texture3dRefused, TextureId, TextureRefused};
use crate::uniforms::{CreateUniforms, UniformsId, UniformsRefused};
use aethereal_actor::{Reachable, Reaches, Refused, Seated, Turn};
use aethereal_data::{
    Bare, Bound, Boundary, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Str, Writer,
};
use aethereal_window::WindowId;
use core::fmt::{self, Debug, Formatter};
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;

/// Asks the renderer to create a sequence of interdependent GPU resources atomically in one turn.
///
/// Later steps may reference earlier steps' outputs via [`BundleRef::Slot`]. If any step is refused, every resource
/// created by earlier steps in this bundle is rolled back so zero GPU memory or slots leak. Answered with [`Bundled`].
#[derive(Bound)]
#[kind(name = "aether.render.create_bundle")]
pub struct CreateBundle {
    pub steps: Vec<BundleStep>,
}

/// One synchronous GPU resource creation step inside a [`CreateBundle`].
#[derive(Bound)]
#[kind(name = "aether.render.bundle_step")]
pub enum BundleStep {
    Uniforms(CreateUniforms),
    Storage(CreateStorage),
    ZeroedStorage(CreateZeroedStorage),
    Mesh(CreateMesh),
    Instances(CreateInstances),
    Texture(CreateTexture),
    Texture3d(CreateTexture3d),
    Program(CreateProgram),
    Effect(CreateEffect),
    Compute(CreateCompute),
    Frame(BundleFrame),
    Place(BundlePlace),
    Dispatch(BundleDispatch),
}

/// A compile-time typed handle to one step inside a [`CreateBundle`], returned by [`BundleBuilder`].
///
/// On the wire a slot encodes as its zero-based `u32` step index, so actors can store slots directly in their `Plain`
/// request context and read back typed resource IDs from [`BundleHandles`] when [`Bundled::Made`] arrives.
pub struct Slot<K> {
    index: u32,
    kind: PhantomData<fn() -> K>,
}

impl<K> Slot<K> {
    /// Creates a typed slot at zero-based step `index`.
    #[must_use]
    pub const fn new(index: u32) -> Self {
        Self { index, kind: PhantomData }
    }

    /// Zero-based step index inside the [`CreateBundle`].
    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }
}

impl Slot<FrameId> {
    /// References the output 2D texture produced by an `Ends::Texture` or `Ends::Follows` frame step as a
    /// [`BundleResource::Texture`].
    #[must_use]
    pub const fn texture_resource(self) -> BundleResource {
        BundleResource::Texture(BundleRef::Slot(self.index))
    }

    /// References this frame step as a [`BundleFrameRef::Texture`].
    #[must_use]
    pub const fn as_texture_frame(self) -> BundleFrameRef {
        BundleFrameRef::Texture(BundleRef::Slot(self.index))
    }

    /// References this frame step as a [`BundleFrameRef::Compute`].
    #[must_use]
    pub const fn as_compute_frame(self) -> BundleFrameRef {
        BundleFrameRef::Compute(BundleRef::Slot(self.index))
    }
}

impl<K> Clone for Slot<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Slot<K> {}

impl<K> Debug for Slot<K> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Slot").field(&self.index).finish()
    }
}

impl<K> PartialEq for Slot<K> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<K> Eq for Slot<K> {}

impl<K> Hash for Slot<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl<K> Schema for Slot<K> {
    const SHAPE: aethereal_data::Shape = u32::SHAPE;
}

impl<K, B: Boundary> Encode<B> for Slot<K> {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.index.encode(out)
    }
}

impl<K, B: Boundary> Decode<B> for Slot<K> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let index = u32::decode(input)?;

        Ok(Self { index, kind: PhantomData })
    }
}

impl<K> Plain for Slot<K> where Self: Encode<Bare> + Decode<Bare> {}

impl<K, B: Boundary> Element<B> for Slot<K> {}

/// A reference to an already-existing resource ID (`Existing`) or to the output of an earlier step (`Slot`) inside the
/// same [`CreateBundle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
pub enum BundleRef<T> {
    Existing(T),
    Slot(u32),
}

impl<T> From<T> for BundleRef<T> {
    fn from(id: T) -> Self {
        Self::Existing(id)
    }
}

impl<T> From<Slot<T>> for BundleRef<T> {
    fn from(slot: Slot<T>) -> Self {
        Self::Slot(slot.index())
    }
}

impl From<Slot<MadeEffect>> for BundleRef<ProgramId> {
    fn from(slot: Slot<MadeEffect>) -> Self {
        Self::Slot(slot.index())
    }
}

/// One resource binding inside a [`CreateBundle`], matching [`Bind`] while allowing slot references.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_bind")]
pub struct BundleBind {
    pub group: u32,
    pub binding: u32,
    pub to: BundleResource,
}

impl BundleBind {
    /// Binds `to` at `@group(group) @binding(binding)`.
    #[must_use]
    pub fn new(group: u32, binding: u32, to: impl Into<BundleResource>) -> Self {
        Self { group, binding, to: to.into() }
    }
}

impl From<Bind> for BundleBind {
    fn from(bind: Bind) -> Self {
        Self { group: bind.group, binding: bind.binding, to: bind.to.into() }
    }
}

/// What a [`BundleBind`] binds at one group/binding slot, matching [`Resource`] while allowing earlier bundle slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_resource")]
pub enum BundleResource {
    Uniforms(BundleRef<UniformsId>),
    Storage(BundleRef<StorageId>),
    Texture(BundleRef<TextureId>),
    Texture3d(BundleRef<Texture3dId>),
    Sampler(Sampling),
    ComparisonSampler(ComparisonSampling),
}

impl From<Resource> for BundleResource {
    fn from(resource: Resource) -> Self {
        match resource {
            Resource::Uniforms(id) => Self::Uniforms(BundleRef::Existing(id)),
            Resource::Storage(id) => Self::Storage(BundleRef::Existing(id)),
            Resource::Texture(id) => Self::Texture(BundleRef::Existing(id)),
            Resource::Texture3d(id) => Self::Texture3d(BundleRef::Existing(id)),
            Resource::Sampler(sampling) => Self::Sampler(sampling),
            Resource::ComparisonSampler(sampling) => Self::ComparisonSampler(sampling),
        }
    }
}

impl From<UniformsId> for BundleResource {
    fn from(id: UniformsId) -> Self {
        Self::Uniforms(BundleRef::Existing(id))
    }
}

impl From<Slot<UniformsId>> for BundleResource {
    fn from(slot: Slot<UniformsId>) -> Self {
        Self::Uniforms(slot.into())
    }
}

impl From<StorageId> for BundleResource {
    fn from(id: StorageId) -> Self {
        Self::Storage(BundleRef::Existing(id))
    }
}

impl From<Slot<StorageId>> for BundleResource {
    fn from(slot: Slot<StorageId>) -> Self {
        Self::Storage(slot.into())
    }
}

impl From<TextureId> for BundleResource {
    fn from(id: TextureId) -> Self {
        Self::Texture(BundleRef::Existing(id))
    }
}

impl From<Slot<TextureId>> for BundleResource {
    fn from(slot: Slot<TextureId>) -> Self {
        Self::Texture(slot.into())
    }
}

impl From<Texture3dId> for BundleResource {
    fn from(id: Texture3dId) -> Self {
        Self::Texture3d(BundleRef::Existing(id))
    }
}

impl From<Slot<Texture3dId>> for BundleResource {
    fn from(slot: Slot<Texture3dId>) -> Self {
        Self::Texture3d(slot.into())
    }
}

impl From<Sampling> for BundleResource {
    fn from(sampling: Sampling) -> Self {
        Self::Sampler(sampling)
    }
}

impl From<ComparisonSampling> for BundleResource {
    fn from(sampling: ComparisonSampling) -> Self {
        Self::ComparisonSampler(sampling)
    }
}

/// Frame specification inside a [`CreateBundle`], matching [`CreateFrame`] while letting effect passes reference
/// earlier bundle slots.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_frame")]
pub struct BundleFrame {
    pub ends: Ends,
    pub targets: Vec<TargetSpec>,
    pub passes: Vec<BundlePassSpec>,
}

impl BundleFrame {
    /// Builds a frame step from its end, intermediate targets, and ordered passes.
    #[must_use]
    pub const fn new(ends: Ends, targets: Vec<TargetSpec>, passes: Vec<BundlePassSpec>) -> Self {
        Self { ends, targets, passes }
    }
}

impl From<CreateFrame> for BundleFrame {
    fn from(frame: CreateFrame) -> Self {
        let passes = frame.passes.into_iter().map(BundlePassSpec::from).collect();

        Self { ends: frame.ends, targets: frame.targets, passes }
    }
}

/// One pass of a [`BundleFrame`], matching [`PassSpec`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_pass_spec")]
pub struct BundlePassSpec {
    pub name: PassName,
    pub label: Str,
    pub does: BundleDoes,
    pub picking: PassPicking,
}

impl BundlePassSpec {
    /// Builds a pass named and labelled by `P`, doing `does`.
    #[must_use]
    pub fn of<P: Pass>(does: BundleDoes) -> Self {
        Self { name: PassName::of::<P>(), label: Str::copy_str(P::NAME.as_str()), does, picking: PassPicking::Picked }
    }

    /// Marks this pass [`PassPicking::Skipped`] so its draws do not participate in pointer picking or inspection.
    #[must_use]
    pub const fn unpicked(mut self) -> Self {
        self.picking = PassPicking::Skipped;
        self
    }
}

impl From<PassSpec> for BundlePassSpec {
    fn from(pass: PassSpec) -> Self {
        Self { name: pass.name, label: pass.label, does: pass.does.into(), picking: pass.picking }
    }
}

/// What one pass of a [`BundleFrame`] does, matching [`Does`] while letting effect passes reference earlier bundle
/// slots.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_does")]
pub enum BundleDoes {
    Draw { into: Vec<Attachment>, depth: DepthUse, reads: Vec<Target> },
    Depth { depth: DepthUse, reads: Vec<Target> },
    Effect { program: BundleRef<ProgramId>, reads: Vec<Target>, into: Target, bindings: Vec<BundleBind> },
    Compute { reads: Vec<Target> },
}

impl From<Does> for BundleDoes {
    fn from(does: Does) -> Self {
        match does {
            Does::Draw { into, depth, reads } => Self::Draw { into, depth, reads },
            Does::Depth { depth, reads } => Self::Depth { depth, reads },
            Does::Effect { program, reads, into, bindings } => Self::Effect {
                program: BundleRef::Existing(program),
                reads,
                into,
                bindings: bindings.into_iter().map(BundleBind::from).collect(),
            },
            Does::Compute { reads } => Self::Compute { reads },
        }
    }
}

/// Target frame referenced by a [`BundleJoin`] or [`BundleDispatchTarget`], matching [`Frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.bundle_frame_ref")]
pub enum BundleFrameRef {
    Main(WindowId),
    Texture(BundleRef<FrameId>),
    Compute(BundleRef<FrameId>),
}

impl From<Frame> for BundleFrameRef {
    fn from(frame: Frame) -> Self {
        match frame {
            Frame::Main(window) => Self::Main(window),
            Frame::Texture(id) => Self::Texture(BundleRef::Existing(id)),
            Frame::Compute(id) => Self::Compute(BundleRef::Existing(id)),
        }
    }
}

/// Instance draw count inside a [`BundlePlace`], matching [`Drawn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_drawn")]
pub enum BundleDrawn {
    Count(u32),
    Records(BundleRef<InstancesId>),
    Indirect { storage: BundleRef<StorageId>, at: u64 },
}

impl From<Drawn> for BundleDrawn {
    fn from(drawn: Drawn) -> Self {
        match drawn {
            Drawn::Count(count) => Self::Count(count),
            Drawn::Records(instances) => Self::Records(BundleRef::Existing(instances)),
            Drawn::Indirect { storage, at } => Self::Indirect { storage: BundleRef::Existing(storage), at },
        }
    }
}

/// One pass join inside a [`BundlePlace`], matching [`Join`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_join")]
pub struct BundleJoin {
    pub frame: BundleFrameRef,
    pub pass: PassName,
    pub program: BundleRef<ProgramId>,
    pub bindings: Vec<BundleBind>,
}

impl BundleJoin {
    /// Joins pass `P` of `frame`, drawing with `program` and `bindings`.
    #[must_use]
    pub fn to<P: Pass>(
        frame: impl Into<BundleFrameRef>,
        program: impl Into<BundleRef<ProgramId>>,
        bindings: Vec<BundleBind>,
    ) -> Self {
        Self { frame: frame.into(), pass: PassName::of::<P>(), program: program.into(), bindings }
    }
}

impl From<Join> for BundleJoin {
    fn from(join: Join) -> Self {
        Self {
            frame: join.frame.into(),
            pass: join.pass,
            program: BundleRef::Existing(join.program),
            bindings: join.bindings.into_iter().map(BundleBind::from).collect(),
        }
    }
}

/// Placement step inside a [`CreateBundle`], matching [`Place`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_place")]
pub struct BundlePlace {
    pub mesh: BundleRef<MeshId>,
    pub instances: BundleDrawn,
    pub joins: Vec<BundleJoin>,
}

impl BundlePlace {
    /// Builds a placement step from `mesh`, `instances`, and `joins`.
    #[must_use]
    pub fn new(mesh: impl Into<BundleRef<MeshId>>, instances: BundleDrawn, joins: Vec<BundleJoin>) -> Self {
        Self { mesh: mesh.into(), instances, joins }
    }
}

impl From<Place> for BundlePlace {
    fn from(place: Place) -> Self {
        Self {
            mesh: BundleRef::Existing(place.mesh),
            instances: place.instances.into(),
            joins: place.joins.into_iter().map(BundleJoin::from).collect(),
        }
    }
}

/// Invocation grid inside a [`BundleDispatch`], matching [`Invocations`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_invocations")]
pub enum BundleInvocations {
    PerElement(BundleRef<StorageId>),
    Workgroups([u32; 3]),
    Indirect { storage: BundleRef<StorageId>, at: u64 },
}

impl From<Invocations> for BundleInvocations {
    fn from(size: Invocations) -> Self {
        match size {
            Invocations::PerElement(storage) => Self::PerElement(BundleRef::Existing(storage)),
            Invocations::Workgroups(workgroups) => Self::Workgroups(workgroups),
            Invocations::Indirect { storage, at } => Self::Indirect { storage: BundleRef::Existing(storage), at },
        }
    }
}

/// Compute pass target inside a [`BundleDispatch`], matching [`Dispatch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_dispatch_target")]
pub struct BundleDispatchTarget {
    pub frame: BundleFrameRef,
    pub pass: PassName,
    pub compute: BundleRef<ComputeId>,
    pub bindings: Vec<BundleBind>,
}

impl BundleDispatchTarget {
    /// Targets compute pass `P` of `frame`, running `compute` with `bindings`.
    #[must_use]
    pub fn to<P: Pass>(
        frame: impl Into<BundleFrameRef>,
        compute: impl Into<BundleRef<ComputeId>>,
        bindings: Vec<BundleBind>,
    ) -> Self {
        Self { frame: frame.into(), pass: PassName::of::<P>(), compute: compute.into(), bindings }
    }
}

impl From<Dispatch> for BundleDispatchTarget {
    fn from(dispatch: Dispatch) -> Self {
        Self {
            frame: dispatch.frame.into(),
            pass: dispatch.pass,
            compute: BundleRef::Existing(dispatch.compute),
            bindings: dispatch.bindings.into_iter().map(BundleBind::from).collect(),
        }
    }
}

/// Compute dispatch step inside a [`CreateBundle`], matching [`CreateDispatch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_dispatch")]
pub struct BundleDispatch {
    pub join: BundleDispatchTarget,
    pub size: BundleInvocations,
    pub runs: Runs,
}

impl BundleDispatch {
    /// Builds a dispatch step targeting `join` with invocation grid `size` and lifetime `runs`.
    #[must_use]
    pub const fn new(join: BundleDispatchTarget, size: BundleInvocations, runs: Runs) -> Self {
        Self { join, size, runs }
    }
}

impl From<CreateDispatch> for BundleDispatch {
    fn from(dispatch: CreateDispatch) -> Self {
        Self { join: dispatch.join.into(), size: dispatch.size.into(), runs: dispatch.runs }
    }
}

/// The resource handle produced by one step of a [`CreateBundle`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_output")]
pub enum BundleOutput {
    Uniforms(UniformsId),
    Storage(StorageId),
    Mesh(MeshId),
    Instances(InstancesId),
    Texture(TextureId),
    Texture3d(Texture3dId),
    Program(ProgramId),
    Effect(MadeEffect),
    Compute(ComputeId),
    Frame(FrameId),
    TextureFrame { frame: FrameId, texture: TextureId },
    Placement(PlacementId),
    Dispatch(DispatchId),
}

/// Handles created by a successful [`CreateBundle`], indexed by step slot, with typed getters and safe
/// reverse-dependency teardown.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_handles")]
pub struct BundleHandles {
    outputs: Vec<BundleOutput>,
}

impl BundleHandles {
    /// Wraps `outputs`, one per step in a [`CreateBundle`].
    #[must_use]
    pub const fn new(outputs: Vec<BundleOutput>) -> Self {
        Self { outputs }
    }

    /// Number of step outputs in this bundle.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.outputs.len()
    }

    /// Whether this bundle contains zero outputs.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.outputs.is_empty()
    }

    /// Raw slice of all step outputs in creation order.
    #[must_use]
    pub fn outputs(&self) -> &[BundleOutput] {
        &self.outputs
    }

    /// Output at raw step `index`, or `None` if out of bounds.
    #[must_use]
    pub fn output(&self, index: u32) -> Option<&BundleOutput> {
        self.outputs.get(index as usize)
    }

    /// Uniforms handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn uniforms(&self, slot: Slot<UniformsId>) -> Option<UniformsId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Uniforms(id)) => Some(*id),
            _ => None,
        }
    }

    /// Storage handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn storage(&self, slot: Slot<StorageId>) -> Option<StorageId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Storage(id)) => Some(*id),
            _ => None,
        }
    }

    /// Mesh handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn mesh(&self, slot: Slot<MeshId>) -> Option<MeshId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Mesh(id)) => Some(*id),
            _ => None,
        }
    }

    /// Instances handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn instances(&self, slot: Slot<InstancesId>) -> Option<InstancesId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Instances(id)) => Some(*id),
            _ => None,
        }
    }

    /// 2D texture handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn texture(&self, slot: Slot<TextureId>) -> Option<TextureId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Texture(id)) => Some(*id),
            _ => None,
        }
    }

    /// 3D texture handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn texture_3d(&self, slot: Slot<Texture3dId>) -> Option<Texture3dId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Texture3d(id)) => Some(*id),
            _ => None,
        }
    }

    /// Draw program handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn program(&self, slot: Slot<ProgramId>) -> Option<ProgramId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Program(id)) => Some(*id),
            _ => None,
        }
    }

    /// Effect handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn effect(&self, slot: Slot<MadeEffect>) -> Option<&MadeEffect> {
        match self.output(slot.index()) {
            Some(BundleOutput::Effect(made)) => Some(made),
            _ => None,
        }
    }

    /// Typed [`EffectId`] created at `slot`, or `None` if mismatched, out of bounds, or its reads do not match `R`.
    #[must_use]
    pub fn effect_id<R: Reads>(&self, slot: Slot<MadeEffect>) -> Option<EffectId<R>> {
        self.effect(slot).and_then(EffectId::of)
    }

    /// Compute program handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn compute(&self, slot: Slot<ComputeId>) -> Option<ComputeId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Compute(id)) => Some(*id),
            _ => None,
        }
    }

    /// Frame handle created at `slot` (window, compute-only, or texture frame), or `None` if mismatched or out of
    /// bounds.
    #[must_use]
    pub fn frame(&self, slot: Slot<FrameId>) -> Option<FrameId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Frame(id) | BundleOutput::TextureFrame { frame: id, .. }) => Some(*id),
            _ => None,
        }
    }

    /// Output 2D texture handle created by an `Ends::Texture` or `Ends::Follows` frame at `slot`, or `None` if `slot`
    /// is not a texture frame.
    #[must_use]
    pub fn frame_texture(&self, slot: Slot<FrameId>) -> Option<TextureId> {
        match self.output(slot.index()) {
            Some(BundleOutput::TextureFrame { texture, .. }) => Some(*texture),
            _ => None,
        }
    }

    /// Placement handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn placement(&self, slot: Slot<PlacementId>) -> Option<PlacementId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Placement(id)) => Some(*id),
            _ => None,
        }
    }

    /// Dispatch handle created at `slot`, or `None` if mismatched or out of bounds.
    #[must_use]
    pub fn dispatch(&self, slot: Slot<DispatchId>) -> Option<DispatchId> {
        match self.output(slot.index()) {
            Some(BundleOutput::Dispatch(id)) => Some(*id),
            _ => None,
        }
    }

    /// Returns [`Release`] messages for every resource created by this bundle in safe reverse-dependency order:
    /// placements and dispatches first, then frames (which own and release their end textures), then programs, effects,
    /// and compute programs, and finally leaf buffers and textures (meshes, instances, uniforms, storage, 2D/3D
    /// textures).
    #[must_use]
    pub fn releases(&self) -> Vec<Release> {
        let mut out = Vec::with_capacity(self.outputs.len());
        for tier in 0..4_u8 {
            for output in self.outputs.iter().rev() {
                if let Some(release) = release_for_tier(output, tier) {
                    out.push(release);
                }
            }
        }

        out
    }

    /// Sends [`Release`] for every resource created by this bundle to `renderer` in safe reverse-dependency order.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError`] if encoding any release message fails.
    pub fn release_all<Me, R, I>(&self, turn: &mut Turn<'_, Me>, renderer: R) -> Result<(), EncodeError>
    where
        R: Reachable<Me, At = Seated>,
        R::Through: Reaches<Me, Release, I>,
    {
        let mut toward = turn.to(renderer);
        for release in self.releases() {
            toward.send(&release)?;
        }

        Ok(())
    }
}

/// Maps `output` to its [`Release`] message if it belongs to teardown `tier` (`0..=3`).
const fn release_for_tier(output: &BundleOutput, tier: u8) -> Option<Release> {
    match (tier, output) {
        (0, BundleOutput::Placement(id)) => Some(Release::Placement(*id)),
        (0, BundleOutput::Dispatch(id)) => Some(Release::Dispatch(*id)),
        (1, BundleOutput::Frame(id) | BundleOutput::TextureFrame { frame: id, .. }) => Some(Release::Frame(*id)),
        (2, BundleOutput::Program(id)) => Some(Release::Program(*id)),
        (2, BundleOutput::Effect(made)) => Some(Release::Program(made.program())),
        (2, BundleOutput::Compute(id)) => Some(Release::Compute(*id)),
        (3, BundleOutput::Mesh(id)) => Some(Release::Mesh(*id)),
        (3, BundleOutput::Instances(id)) => Some(Release::Instances(*id)),
        (3, BundleOutput::Uniforms(id)) => Some(Release::Uniforms(*id)),
        (3, BundleOutput::Storage(id)) => Some(Release::Storage(*id)),
        (3, BundleOutput::Texture(id)) => Some(Release::Texture(*id)),
        (3, BundleOutput::Texture3d(id)) => Some(Release::Texture3d(*id)),
        _ => None,
    }
}

/// What the renderer answers [`CreateBundle`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundled")]
pub enum Bundled {
    Made(BundleHandles),
    Refused { step: u32, reason: BundleRefused },
}

/// Why one step of a [`CreateBundle`] was refused, causing all earlier steps in the bundle to roll back atomically.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.bundle_refused")]
pub enum BundleRefused {
    /// A [`BundleRef::Slot`] named `slot`, which is out of range, not strictly before this step, or produced a
    /// different resource kind than `expected`.
    InvalidSlot {
        slot: u32,
        expected: SlotKind,
    },
    Uniforms(UniformsRefused),
    Storage(StorageRefused),
    Mesh(MeshRefused),
    Instances(InstancesRefused),
    Texture(TextureRefused),
    Texture3d(Texture3dRefused),
    Program(ProgramRefused),
    Frame(FrameRefused),
    Place(PlacementRefused),
    Dispatch(DispatchRefused),
}

/// The resource kind a [`BundleRef::Slot`] was expected to reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.slot_kind")]
pub enum SlotKind {
    Uniforms,
    Storage,
    Mesh,
    Instances,
    Texture,
    Texture3d,
    Program,
    Compute,
    Frame,
}

/// Declarative builder for a [`CreateBundle`], returning compile-time typed [`Slot`] handles for every step.
#[derive(Default)]
pub struct BundleBuilder {
    steps: Vec<BundleStep>,
}

impl BundleBuilder {
    /// Starts an empty bundle.
    #[must_use]
    pub const fn new() -> Self {
        Self { steps: Vec::new() }
    }

    /// Number of steps queued so far.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.steps.len()
    }

    /// Whether no steps have been added yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Appends a [`CreateUniforms`] step.
    pub fn uniforms(&mut self, create: CreateUniforms) -> Slot<UniformsId> {
        self.push(BundleStep::Uniforms(create))
    }

    /// Appends a [`CreateStorage`] step.
    pub fn storage(&mut self, create: CreateStorage) -> Slot<StorageId> {
        self.push(BundleStep::Storage(create))
    }

    /// Appends a [`CreateZeroedStorage`] step of `bytes` zero-initialised bytes.
    pub fn zeroed_storage(&mut self, bytes: u64) -> Slot<StorageId> {
        self.push(BundleStep::ZeroedStorage(CreateZeroedStorage { bytes }))
    }

    /// Appends a [`CreateMesh`] step.
    pub fn mesh(&mut self, create: CreateMesh) -> Slot<MeshId> {
        self.push(BundleStep::Mesh(create))
    }

    /// Appends a built-in [`FullscreenQuad`] mesh step, storing its vertex and index blobs through `turn`.
    ///
    /// # Errors
    ///
    /// Returns [`Refused`] if storing either blob exceeds the actor's blob budget.
    pub fn fullscreen_quad<Me>(&mut self, turn: &mut Turn<'_, Me>) -> Result<Slot<MeshId>, Refused> {
        let create = FullscreenQuad::create_mesh(turn)?;

        Ok(self.mesh(create))
    }

    /// Appends a [`CreateInstances`] step.
    pub fn instances(&mut self, create: CreateInstances) -> Slot<InstancesId> {
        self.push(BundleStep::Instances(create))
    }

    /// Appends a [`CreateTexture`] step.
    pub fn texture(&mut self, create: CreateTexture) -> Slot<TextureId> {
        self.push(BundleStep::Texture(create))
    }

    /// Appends a [`CreateTexture3d`] step.
    pub fn texture_3d(&mut self, create: CreateTexture3d) -> Slot<Texture3dId> {
        self.push(BundleStep::Texture3d(create))
    }

    /// Appends a [`CreateProgram`] step.
    pub fn program(&mut self, create: CreateProgram) -> Slot<ProgramId> {
        self.push(BundleStep::Program(create))
    }

    /// Appends a [`CreateEffect`] step.
    pub fn effect(&mut self, create: CreateEffect) -> Slot<MadeEffect> {
        self.push(BundleStep::Effect(create))
    }

    /// Appends a [`CreateCompute`] step.
    pub fn compute(&mut self, create: CreateCompute) -> Slot<ComputeId> {
        self.push(BundleStep::Compute(create))
    }

    /// Appends a [`BundleFrame`] (or [`CreateFrame`]) step.
    pub fn frame(&mut self, frame: impl Into<BundleFrame>) -> Slot<FrameId> {
        self.push(BundleStep::Frame(frame.into()))
    }

    /// Appends a [`BundlePlace`] (or [`Place`]) step.
    pub fn place(&mut self, place: impl Into<BundlePlace>) -> Slot<PlacementId> {
        self.push(BundleStep::Place(place.into()))
    }

    /// Appends a [`BundleDispatch`] (or [`CreateDispatch`]) step.
    pub fn dispatch(&mut self, dispatch: impl Into<BundleDispatch>) -> Slot<DispatchId> {
        self.push(BundleStep::Dispatch(dispatch.into()))
    }

    /// Consumes this builder and returns the [`CreateBundle`] request.
    #[must_use]
    pub fn build(self) -> CreateBundle {
        CreateBundle { steps: self.steps }
    }

    /// Pushes `step` and returns its typed zero-based [`Slot`].
    fn push<K>(&mut self, step: BundleStep) -> Slot<K> {
        let index = u32::try_from(self.steps.len()).unwrap_or(u32::MAX);
        self.steps.push(step);

        Slot::new(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_handles_releases_in_safe_reverse_dependency_order_without_double_releasing_frame_textures() {
        // Catches wrong teardown order (releasing buffers/programs before placements/frames) or emitting a redundant
        // `Release::Texture` for a texture frame whose end texture is already released by `Release::Frame`.
        let uniforms = UniformsId { id: 1 };
        let mesh = MeshId { id: 2 };
        let texture = TextureId { id: 3 };
        let texture_3d = Texture3dId::new(4);
        let program = ProgramId { id: 5 };
        let effect_program = ProgramId { id: 6 };
        let compute = ComputeId { id: 7 };
        let frame = FrameId { id: 8 };
        let frame_texture = TextureId { id: 9 };
        let placement = PlacementId { id: 10 };
        let dispatch = DispatchId { id: 11 };

        let handles = BundleHandles::new(vec![
            BundleOutput::Uniforms(uniforms),
            BundleOutput::Mesh(mesh),
            BundleOutput::Texture(texture),
            BundleOutput::Texture3d(texture_3d),
            BundleOutput::Program(program),
            BundleOutput::Effect(MadeEffect { program: effect_program, reads: Vec::new() }),
            BundleOutput::Compute(compute),
            BundleOutput::TextureFrame { frame, texture: frame_texture },
            BundleOutput::Placement(placement),
            BundleOutput::Dispatch(dispatch),
        ]);

        assert_eq!(handles.uniforms(Slot::new(0)), Some(uniforms));
        assert_eq!(handles.mesh(Slot::new(1)), Some(mesh));
        assert_eq!(handles.texture(Slot::new(2)), Some(texture));
        assert_eq!(handles.texture_3d(Slot::new(3)), Some(texture_3d));
        assert_eq!(handles.program(Slot::new(4)), Some(program));
        assert_eq!(handles.effect(Slot::new(5)).map(MadeEffect::program), Some(effect_program));
        assert_eq!(handles.compute(Slot::new(6)), Some(compute));
        assert_eq!(handles.frame(Slot::new(7)), Some(frame));
        assert_eq!(handles.frame_texture(Slot::new(7)), Some(frame_texture));
        assert_eq!(handles.placement(Slot::new(8)), Some(placement));
        assert_eq!(handles.dispatch(Slot::new(9)), Some(dispatch));

        let expected = vec![
            Release::Dispatch(dispatch),
            Release::Placement(placement),
            Release::Frame(frame),
            Release::Compute(compute),
            Release::Program(effect_program),
            Release::Program(program),
            Release::Texture3d(texture_3d),
            Release::Texture(texture),
            Release::Mesh(mesh),
            Release::Uniforms(uniforms),
        ];
        assert_eq!(handles.releases(), expected);
    }
}

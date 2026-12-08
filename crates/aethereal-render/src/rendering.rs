//! The renderer's protocol, release message, and actor shell (ADR-0021).

use crate::compute::{ComputeId, Computed, CreateCompute};
use crate::dispatch::{CreateDispatch, DispatchId, Dispatched};
use crate::draw_list::DrawList;
use crate::effect::{CreateEffect, Effected};
use crate::frame::{CreateFrame, FrameId, Framed, ShapeOf, Shaped};
#[cfg(feature = "host")]
use crate::host::renderer::State;
use crate::instances::{CreateInstances, Instanced, InstancesId, WriteInstances};
use crate::mark::{CreateMark, Marked};
use crate::mesh::{CreateMesh, MeshId, Meshed};
use crate::placement::{Place, Placed, PlacementId};
use crate::program::{CreateProgram, ProgramId, Programmed};
use crate::readback::{Pixels, ReadBack, ReadStorage, StorageContents};
use crate::stats::{
    DescribeGpu, GpuDescribed, SubscribeFrameStats, SubscribeGpuTimes, UnsubscribeFrameStats, UnsubscribeGpuTimes,
};
use crate::storage::{CreateStorage, CreateZeroedStorage, StorageId, Stored, WriteStorage};
use crate::text::{
    CreateFont, CreateGlyphAtlas, CreateText, FontId, FontMade, FontMetrics, GlyphAtlasMade, MoveText, PlaceText,
    ReadMetrics, TextId, TextMade, TextPlaced, WriteText,
};
use crate::texture::{CreateTexture, TextureId, Textured};
use crate::timing::{TimeFrame, Timed};
use crate::uniforms::{CreateUniforms, Uniformed, UniformsId, WriteUniforms};
use aethereal_actor::protocol;
use aethereal_data::{Bound, Plain};

/// The renderer, the one actor that touches the GPU. Actors ask it through [`Rendering`].
#[derive(Bound)]
#[kind(name = "aether.render")]
pub struct Renderer {
    #[cfg(feature = "host")]
    pub(crate) state: State,
}

/// What an actor asks the renderer: to make a mesh, a texture, a program, a compute program, an effect, instances,
/// uniforms, storage, or a frame, to write instances, uniforms, or storage it made, to place what is drawn or dispatch
/// what is computed, until released or once, to list what it draws in order, the shape of a pass it joins,
/// to release what it made, to read back what it draws or storage, to time what it draws, to make a font or read its
/// metrics, to make, write, place, or move a text (ADR-0052), to make a mark of an SVG (ADR-0061), or to be sent each
/// frame's statistics or the GPU's time over its passes, or told the adapter it draws on (ADR-0053).
#[protocol(
    CreateMesh(answers = Meshed),
    CreateTexture(answers = Textured),
    CreateProgram(answers = Programmed),
    CreateCompute(answers = Computed),

    CreateInstances(answers = Instanced),
    WriteInstances,
    CreateUniforms(answers = Uniformed),
    WriteUniforms,
    CreateStorage(answers = Stored),
    CreateZeroedStorage(answers = Stored),
    WriteStorage,

    Place(answers = Placed),
    CreateDispatch(answers = Dispatched),
    DrawList,
    ShapeOf(answers = Shaped),

    CreateEffect(answers = Effected),
    CreateFrame(answers = Framed),

    Release,
    ReadBack(answers = Pixels),
    ReadStorage(answers = StorageContents),
    TimeFrame(answers = Timed),

    CreateFont(answers = FontMade),
    ReadMetrics(answers = FontMetrics),
    CreateGlyphAtlas(answers = GlyphAtlasMade),
    CreateText(answers = TextMade),
    WriteText,
    PlaceText(answers = TextPlaced),
    MoveText,
    CreateMark(answers = Marked),

    SubscribeFrameStats,
    UnsubscribeFrameStats,
    SubscribeGpuTimes,
    UnsubscribeGpuTimes,
    DescribeGpu(answers = GpuDescribed),
)]
pub struct Rendering;

/// Releases what the renderer made before its maker ends. Only its maker may; what another asks is logged and left.
/// A text released takes its placements with it, whoever made them (ADR-0052). A mark is released as the texture it is
/// (ADR-0061).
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

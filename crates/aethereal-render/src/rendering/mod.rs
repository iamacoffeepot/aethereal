//! The renderer's protocol, release message, and actor (ADR-0021): its state, and its handlers, which every build
//! addresses and only a build with `host` runs. Without `host` its state is written erased, holding none of the GPU it
//! holds handles of, so a guest lists `Renderer` in its `depends` and sends and asks it at its typed path with no `wgpu`
//! linked, and names the kind its host runs (ADR-0006, ADR-0059).

#[cfg(test)]
mod tests;

use crate::bundle::{Bundled, CreateBundle};
use crate::compute::{ComputeId, Computed, CreateCompute};
use crate::dispatch::{CreateDispatch, DispatchId, Dispatched};
use crate::draw_list::DrawList;
use crate::effect::{CreateEffect, Effected};
use crate::frame::{CreateFrame, FrameId, Framed, RunFrameOnce, SetFramePaused, ShapeOf, Shaped};
use crate::inspect::{InspectPixel, Inspected};
use crate::instances::{CreateInstances, Instanced, InstancesId, WriteInstances};
use crate::mark::{CreateMark, Marked};
use crate::mesh::{CreateMesh, MeshId, Meshed};
use crate::placement::{Place, Placed, PlacementId};
use crate::program::{CreateProgram, ProgramId, Programmed};
use crate::readback::{Pixels, ReadBack, ReadFrameTarget, ReadStorage, StorageContents, TargetPixels};
use crate::state::{Mapped, Owed, Surfaced, Watch};
use crate::stats::{
    DescribeGpu, GpuDescribed, GpuTimes, SubscribeFrameStats, SubscribeGpuTimes, UnsubscribeFrameStats,
    UnsubscribeGpuTimes,
};
use crate::storage::{CreateStorage, CreateZeroedStorage, StorageId, Stored, WriteStorage};
use crate::text::{
    CreateFont, CreateGlyphAtlas, CreateText, FontId, FontMade, FontMetrics, GlyphAtlasMade, MoveText, PlaceText,
    ReadMetrics, RewrapText, TextId, TextMade, TextPlaced, UpdateText, WriteText,
};
use crate::texture::{CreateTexture, CreateTexture3d, Texture3dId, TextureId, Textured, Textured3d, WriteTexture3d};
use crate::timing::{TimeFrame, Timed};
use crate::uniforms::{CreateUniforms, Uniformed, UniformsId, WriteUniforms};
use aethereal_actor::{Handle, Reply, Subscribers, actor, protocol};
use aethereal_data::{Bound, Plain};
use aethereal_window::Probed;
// What only the running renderer names: the GPU's resources it holds handles of, and what it is made from, brought,
// and reaches, none of which a build without `host` has or needs.
#[cfg(feature = "host")]
use {
    crate::host::mark::generate::{MarkGenerated, MarkGenerator, Marking},
    crate::host::text::generate::{Generating, GlyphGenerator, GlyphsGenerated},
    crate::host::{
        AdoptSharedTexture, Gpu, MarkSharedTextureDirty, RebindSharedTexture, RendererConfig, SharedTextureAdopted,
        SharedTextureRebound, mapping::Mapping, renderer::Kept, surface::Front, surface::Present,
    },
    aethereal_actor::{Answered, Beginning, Controller, Ended, Fault, Render, Source, Turn},
    aethereal_window::Window,
};

/// The renderer, the one actor that touches the GPU, and its state: the GPU, what it made of it, and the front it draws
/// each window's frame into, each its resource; the controllers and sources it speaks with its chassis through; what it
/// owes its askers; and who it tells of each frame and of the GPU's time. Actors ask it through [`Rendering`].
#[aethereal_data::kind(name = "aether.render", erase(without = "host"))]
#[derive(Bound)]
pub struct Renderer {
    pub(crate) gpu: Handle<Gpu>,
    pub(crate) kept: Handle<Kept>,
    pub(crate) front: Handle<Front>,
    pub(crate) presenting: Handle<Controller<Present>>,
    pub(crate) mapping: Handle<Controller<Mapping>>,
    /// Held so the chassis's word of what it mapped is brought here; nothing opens it.
    pub(crate) mapped: Handle<Source<Mapped>>,
    /// Held so the chassis's word of each window it opened or closed while the program runs is brought here; nothing
    /// opens it.
    pub(crate) surfaced: Handle<Source<Surfaced>>,
    pub(crate) owed: Owed,
    /// Who is sent each frame's statistics, and what is counted for them meanwhile (ADR-0053).
    pub(crate) watch: Watch,
    /// Who is sent the GPU's time over each frame's passes (ADR-0053).
    pub(crate) timed: Subscribers<(GpuTimes,)>,
}

/// What an actor asks the renderer: to make a mesh, a texture, a program, a compute program, an effect, instances,
/// uniforms, storage, or a frame, to write instances, uniforms, or storage it made, to place what is drawn or dispatch
/// what is computed, until released or once, to list what it draws in order, the shape of a pass it joins,
/// to pause a frame it made or have it run again,
/// to release what it made, to read back what it draws or storage, to time what it draws, to make a font or read its
/// metrics, to make, write, place, or move a text (ADR-0052), to make a mark of an SVG (ADR-0061), or to be sent each
/// frame's statistics or the GPU's time over its passes, or told the adapter it draws on (ADR-0053).
#[protocol(
    CreateMesh(answers = Meshed),
    CreateTexture(answers = Textured),
    CreateTexture3d(answers = Textured3d),
    WriteTexture3d,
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
    SetFramePaused,
    RunFrameOnce,
    CreateBundle(answers = Bundled),

    Release,
    ReadBack(answers = Pixels),
    ReadStorage(answers = StorageContents),
    TimeFrame(answers = Timed),
    InspectPixel(answers = Inspected),

    CreateFont(answers = FontMade),
    ReadMetrics(answers = FontMetrics),
    CreateGlyphAtlas(answers = GlyphAtlasMade),
    CreateText(answers = TextMade),
    WriteText,
    RewrapText,
    UpdateText,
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
    Texture3d(Texture3dId),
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

/// What the renderer handles, each written in `host`'s renderer: every build reads what it takes and answers from the
/// signatures here, and only a build with `host` runs it.
#[actor(depends(Window), spawns(GlyphGenerator, MarkGenerator), run(with = "host"))]
impl Renderer {
    fn begin(config: RendererConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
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
    fn create_texture_3d(&mut self, create: CreateTexture3d, turn: &mut Turn<'_, Self>) -> Result<Textured3d, Fault> {
        self.handle_create_texture_3d(create, turn)
    }

    #[tell]
    fn write_texture_3d(&mut self, write: WriteTexture3d, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_write_texture_3d(&write, turn)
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
    fn set_frame_paused(&mut self, set: SetFramePaused, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_frame_paused(set, turn)
    }

    #[tell]
    fn run_frame_once(&mut self, run: RunFrameOnce, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_run_frame_once(run, turn)
    }

    #[request]
    fn create_bundle(&mut self, create: CreateBundle, turn: &mut Turn<'_, Self>) -> Result<Bundled, Fault> {
        self.handle_create_bundle(create, turn)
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

    #[request]
    fn inspect_pixel(&mut self, inspect: InspectPixel, turn: &mut Turn<'_, Self>) -> Result<Reply<Inspected>, Fault> {
        self.handle_inspect_pixel(inspect, turn)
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
        self.handle_ended(&ended, turn)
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
    fn create_glyph_atlas(
        &mut self,
        create: CreateGlyphAtlas,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<GlyphAtlasMade>, Fault> {
        self.handle_create_glyph_atlas(&create, turn)
    }

    #[request]
    fn create_text(&mut self, create: CreateText, turn: &mut Turn<'_, Self>) -> Result<Reply<TextMade>, Fault> {
        self.handle_create_text(create, turn)
    }

    #[tell]
    fn write_text(&mut self, write: WriteText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_write_text(&write, turn)
    }

    #[tell]
    fn rewrap_text(&mut self, rewrap: RewrapText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_rewrap_text(rewrap, turn)
    }

    #[tell]
    fn update_text(&mut self, update: UpdateText, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_update_text(&update, turn)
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

    #[request]
    fn create_mark(&mut self, create: CreateMark, turn: &mut Turn<'_, Self>) -> Result<Reply<Marked>, Fault> {
        self.handle_create_mark(create, turn)
    }

    #[answer]
    fn mark_generated(
        &mut self,
        mail: (Answered<MarkGenerated>, Marking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_mark_generated(mail, turn)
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

    #[tell]
    fn probed(&mut self, probed: Probed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_probed(probed, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn adopt_shared_texture(
        &mut self,
        request: AdoptSharedTexture,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SharedTextureAdopted, Fault> {
        self.handle_adopt_shared_texture(request, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn rebind_shared_texture(
        &mut self,
        request: RebindSharedTexture,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SharedTextureRebound, Fault> {
        self.handle_rebind_shared_texture(request, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn mark_shared_texture_dirty(
        &mut self,
        mail: MarkSharedTextureDirty,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_mark_shared_texture_dirty(mail, turn)
    }
}

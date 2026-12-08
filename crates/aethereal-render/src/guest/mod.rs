//! Guest-side `Renderer` handlers (ADR-0021, ADR-0001): provide `PathTo`, `Handles`, and `Carries` implementations for
//! `#[actor(depends(Renderer))]` and `turn.to(path::<Renderer>(()))` without pulling in wgpu or WebGPU browser
//! bindings. The renderer's state is the host's own in every build (`crate::state`), so its kind is the one the host
//! spawns (ADR-0006); only its handlers, and the resources its handles hold (`held`), are stand-ins here, never run
//! or made.

mod held;

pub use held::{Front, Gpu, Kept, Mapping, Present};

use crate::compute::{Computed, CreateCompute};
use crate::dispatch::{CreateDispatch, Dispatched};
use crate::draw_list::DrawList;
use crate::effect::{CreateEffect, Effected};
use crate::frame::{CreateFrame, Framed, ShapeOf, Shaped};
use crate::instances::{CreateInstances, Instanced, WriteInstances};
use crate::mark::{CreateMark, Marked};
use crate::mesh::{CreateMesh, Meshed};
use crate::placement::{Place, Placed};
use crate::program::{CreateProgram, Programmed};
use crate::readback::{Pixels, ReadBack, ReadFrameTarget, ReadStorage, StorageContents, TargetPixels};
use crate::rendering::{Release, Renderer};
use crate::stats::{
    DescribeGpu, GpuDescribed, SubscribeFrameStats, SubscribeGpuTimes, UnsubscribeFrameStats, UnsubscribeGpuTimes,
};
use crate::storage::{CreateStorage, CreateZeroedStorage, Stored, WriteStorage};
use crate::text::{
    CreateFont, CreateGlyphAtlas, CreateText, FontMade, FontMetrics, GlyphAtlasMade, MoveText, PlaceText, ReadMetrics,
    TextMade, TextPlaced, WriteText,
};
use crate::texture::{CreateTexture, Textured};
use crate::timing::{TimeFrame, Timed};
use crate::uniforms::{CreateUniforms, Uniformed, WriteUniforms};
use aethereal_actor::{Beginning, Fault, Reply, Turn, actor};
use aethereal_window::Window;

#[actor(depends(Window))]
impl Renderer {
    fn begin(_: Release, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_mesh(&mut self, _: CreateMesh, _: &mut Turn<'_, Self>) -> Result<Meshed, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_texture(&mut self, _: CreateTexture, _: &mut Turn<'_, Self>) -> Result<Textured, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_program(&mut self, _: CreateProgram, _: &mut Turn<'_, Self>) -> Result<Programmed, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_compute(&mut self, _: CreateCompute, _: &mut Turn<'_, Self>) -> Result<Computed, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_instances(&mut self, _: CreateInstances, _: &mut Turn<'_, Self>) -> Result<Instanced, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn write_instances(&mut self, _: WriteInstances, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_uniforms(&mut self, _: CreateUniforms, _: &mut Turn<'_, Self>) -> Result<Uniformed, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn write_uniforms(&mut self, _: WriteUniforms, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_storage(&mut self, _: CreateStorage, _: &mut Turn<'_, Self>) -> Result<Stored, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_zeroed_storage(&mut self, _: CreateZeroedStorage, _: &mut Turn<'_, Self>) -> Result<Stored, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn write_storage(&mut self, _: WriteStorage, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn place(&mut self, _: Place, _: &mut Turn<'_, Self>) -> Result<Placed, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_dispatch(&mut self, _: CreateDispatch, _: &mut Turn<'_, Self>) -> Result<Dispatched, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn draw_list(&mut self, _: DrawList, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn shape_of(&mut self, _: ShapeOf, _: &mut Turn<'_, Self>) -> Result<Shaped, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_effect(&mut self, _: CreateEffect, _: &mut Turn<'_, Self>) -> Result<Effected, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_frame(&mut self, _: CreateFrame, _: &mut Turn<'_, Self>) -> Result<Framed, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn release(&mut self, _: Release, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn read_back(&mut self, _: ReadBack, _: &mut Turn<'_, Self>) -> Result<Reply<Pixels>, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn read_frame_target(&mut self, _: ReadFrameTarget, _: &mut Turn<'_, Self>) -> Result<Reply<TargetPixels>, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn read_storage(&mut self, _: ReadStorage, _: &mut Turn<'_, Self>) -> Result<Reply<StorageContents>, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn time_frame(&mut self, _: TimeFrame, _: &mut Turn<'_, Self>) -> Result<Reply<Timed>, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_font(&mut self, _: CreateFont, _: &mut Turn<'_, Self>) -> Result<FontMade, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn read_metrics(&mut self, _: ReadMetrics, _: &mut Turn<'_, Self>) -> Result<FontMetrics, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_glyph_atlas(
        &mut self,
        _: CreateGlyphAtlas,
        _: &mut Turn<'_, Self>,
    ) -> Result<Reply<GlyphAtlasMade>, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_text(&mut self, _: CreateText, _: &mut Turn<'_, Self>) -> Result<Reply<TextMade>, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn write_text(&mut self, _: WriteText, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn place_text(&mut self, _: PlaceText, _: &mut Turn<'_, Self>) -> Result<TextPlaced, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn move_text(&mut self, _: MoveText, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn create_mark(&mut self, _: CreateMark, _: &mut Turn<'_, Self>) -> Result<Reply<Marked>, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn subscribe_frame_stats(&mut self, _: SubscribeFrameStats, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn unsubscribe_frame_stats(&mut self, _: UnsubscribeFrameStats, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn subscribe_gpu_times(&mut self, _: SubscribeGpuTimes, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[tell]
    fn unsubscribe_gpu_times(&mut self, _: UnsubscribeGpuTimes, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }

    #[request]
    fn describe_gpu(&mut self, _: DescribeGpu, _: &mut Turn<'_, Self>) -> Result<GpuDescribed, Fault> {
        unreachable!("Renderer runs only with the `host` feature")
    }
}

//! Real-GPU tests for transient render-target aliasing, `StoreOp::Discard` (with `TRANSIENT_ATTACHMENT` on 4x MSAA),
//! `targets_bytes` reduction, and ADR-0048 `ReadFrameTarget` preservation on aliased and discarded targets.

use super::lists::{FRAME_SIDE, adapter_device, frame_pixels, main_list};
use super::*;
use crate::draw_list::{DrawList, Entry, Pointer};
use crate::effect::{CreateEffect, EffectId, Effected, MadeEffect, Read, Reads};
use crate::frame::builder::{Effect, Float, FrameBuilder, Onto, depth, samples, scale};
use crate::frame::{Ends, Frame, FrameId, Framed, Size, TargetKind};
use crate::host::Gpu;
use crate::host::check::mesh;
use crate::host::mapping::Mapping;
use crate::host::renderer::{Renderer, RendererConfig};
use crate::host::surface::Front;
use crate::host::test_gpu;
use crate::mapping::Mapped;
use crate::mesh::{Attribute, CreateMesh, MeshId, Meshed, VertexFormat, VertexLayout};
use crate::pass::Pass;
use crate::placement::{Drawn, Join, Place, Placed, PlacementId};
use crate::program::{Blend, Coverage, CreateProgram, Cull, Depth, Fixed, PerInstance, ProgramId, Programmed};
use crate::readback::{Pixels, ReadBack, ReadFrameTarget, ReadRefused, Readable, Region, TargetPixels};
use crate::rendering::Renderer as RenderRoot;
use crate::shape::{ColourFormat, Colours, DepthFormat, Samples, Shape};
use crate::stats::FrameBudget;
use crate::texture::{TextureFormat, TextureId};
use aethereal_actor::{Answered, Fault, Held, Render, Reply, Requests, Turn, actor, path};
use aethereal_data::{Bound, Plain, text};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Feed, Host, Unbuilt};
use aethereal_window::{Opening, Windows};
use core::any::Any;
use core::time::Duration;

const TEST_SIZE: u32 = 8;

#[derive(Plain)]
#[kind(name = "aether.test.aliasing.stage_a")]
struct StageA;
impl Pass for StageA {}

#[derive(Plain)]
#[kind(name = "aether.test.aliasing.stage_b")]
struct StageB;
impl Pass for StageB {}

#[derive(Plain)]
#[kind(name = "aether.test.aliasing.stage_c")]
struct StageC;
impl Pass for StageC {}

#[derive(Plain)]
#[kind(name = "aether.test.aliasing.stage_end")]
struct StageEnd;
impl Pass for StageEnd {}

/// Draws a full-screen quad at depth `0.25` with solid red `(1.0, 0.0, 0.0, 1.0)`.
const SOLID_RED_DEPTH_WGSL: &str = "
@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.25, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return vec4(1.0, 0.0, 0.0, 1.0);
}
";

/// Draws a full-screen quad at depth `0.5` with solid magenta `(1.0, 0.0, 1.0, 1.0)`.
const SOLID_MAGENTA_WGSL: &str = "
@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return vec4(1.0, 0.0, 1.0, 1.0);
}
";

/// Reads one float target, checks its red channel, and writes green `(0.0, r, 0.0, 1.0)`.
const RED_TO_GREEN_WGSL: &str = "
@group(0) @binding(0) var src: texture_2d<f32>;

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(src, vec2<i32>(pos.xy), 0);
    return vec4(0.0, c.r, 0.0, 1.0);
}
";

/// Reads one float target, checks its green channel, and writes blue `(0.0, 0.0, g, 1.0)`.
const GREEN_TO_BLUE_WGSL: &str = "
@group(0) @binding(0) var src: texture_2d<f32>;

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(src, vec2<i32>(pos.xy), 0);
    return vec4(0.0, 0.0, c.g, 1.0);
}
";

/// Reads one float target and copies it directly to the output.
const PASSTHROUGH_WGSL: &str = "
@group(0) @binding(0) var src: texture_2d<f32>;

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(src, vec2<i32>(pos.xy), 0);
}
";

/// Reads two float targets and outputs `vec4(a.r, b.g, a.b * b.b, 1.0)` so both inputs must remain intact.
const COMBINE_TWO_WGSL: &str = "
@group(0) @binding(0) var first: texture_2d<f32>;
@group(0) @binding(1) var second: texture_2d<f32>;

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let a = textureLoad(first, p, 0);
    let b = textureLoad(second, p, 0);
    return vec4(a.r, b.g, a.b * b.b, 1.0);
}
";

/// Reads one float target and writes cyan `(0.0, c.r, c.b, 1.0)`.
const TO_CYAN_WGSL: &str = "
@group(0) @binding(0) var src: texture_2d<f32>;

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(src, vec2<i32>(pos.xy), 0);
    return vec4(0.0, c.r, c.b, 1.0);
}
";

fn corner_layout() -> VertexLayout {
    VertexLayout { stride: 8, attributes: vec![Attribute { format: VertexFormat::Float32x2, offset: 0, location: 0 }] }
}

fn keep_effect<R: Reads>(device: &wgpu::Device, kept: &mut Kept, colour: ColourFormat, wgsl: &str) -> EffectId<R> {
    let create = CreateEffect {
        wgsl: blob(),
        fragment: text!("shade"),
        reads: R::READS.to_vec(),
        bindings: Vec::new(),
        shape: Shape::flat(colour),
        blend: Blend::Opaque,
    };
    assert_eq!(effect::check(&create, wgsl, &device.limits()), Ok(()));
    let id = kept.ids.next();
    kept.programs.keep(id, MAKER, effect_pipeline(device, &create, wgsl));
    let made = MadeEffect { program: ProgramId { id }, reads: R::READS.to_vec() };

    EffectId::<R>::of(&made).expect("effect reads match")
}

fn fullscreen_quad(gpu: &Gpu, kept: &mut Kept) -> MeshId {
    let corners: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let vertices: Vec<u8> = corners.into_iter().flatten().flat_map(f32::to_ne_bytes).collect();
    let indices: Vec<u8> = [0_u32, 1, 2, 0, 2, 3].into_iter().flat_map(u32::to_ne_bytes).collect();
    let layout = corner_layout();
    let counted = mesh::check(&layout, &vertices, &indices, &gpu.device().limits()).expect("quad mesh is valid");
    let id = kept.ids.next();
    let made = Mesh {
        vertices: upload(gpu, &vertices, wgpu::BufferUsages::VERTEX),
        indices: upload(gpu, &indices, wgpu::BufferUsages::INDEX),
        counted,
        layout,
    };
    kept.meshes.keep(id, MAKER, made);

    MeshId { id }
}

#[test]
fn on_a_gpu_aliased_ping_pong_and_transient_msaa_frame_produces_exact_pixels_with_fewer_target_bytes() {
    // Catches physical slot aliasing corrupting live pass data, `StoreOp::Discard` or `TRANSIENT_ATTACHMENT` breaking
    // 4x MSAA resolve or failing validation on a real GPU, or `targets_bytes` double-counting aliased slots.
    let Some((device, queue, _)) = adapter_device("aliased ping-pong and transient MSAA") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);

    let pass_through = keep_effect::<(Float,)>(&device, &mut kept, ColourFormat::Rgba16Float, PASSTHROUGH_WGSL);
    let to_cyan = keep_effect::<(Float,)>(&device, &mut kept, ColourFormat::Rgba16Float, TO_CYAN_WGSL);
    let combine = keep_effect::<(Float, Float)>(&device, &mut kept, ColourFormat::Bgra8, COMBINE_TWO_WGSL);

    let mut builder = FrameBuilder::on(Ends::Window(window()));
    // Pass 0 (StageA): 4x MSAA colour (target 0) + 4x MSAA depth (target 1) -> both transient + StoreOp::Discard.
    let (msaa_colour, _) = builder.draw(StageA, Float, scale::Full, samples::Four, depth::Write, ());
    // Pass 1 (StageB): reads target 0 (resolved), writes target 2 (1x Float). Target 0's resolved slot dies here.
    let kept_magenta = builder.effect(StageB, Effect::new(&pass_through, (msaa_colour,)), Float, scale::Full);
    // Pass 2 (StageC): reads target 2, writes target 3 (1x Float) -> aliases target 0's dead 1x resolved slot!
    let cyan = builder.effect(StageC, Effect::new(&to_cyan, (kept_magenta,)), Float, scale::Full);
    // Pass 3 (StageEnd): reads target 2 (magenta) and target 3 (cyan) -> writes (1, 1, 1, 1) white to window.
    let frame =
        builder.finish(StageEnd, Effect::new(&combine, (kept_magenta, cyan))).expect("aliased MSAA frame builds");

    assert!(matches!(kept.frame(&device, frame, MAKER), Ok(Framed::Made(_))));

    let create_program = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!("shade"),
        layout: corner_layout(),
        instances: PerInstance::None,
        reads: Vec::new(),
        bindings: Vec::new(),
        shape: Shape {
            colours: Colours::One(ColourFormat::Rgba16Float),
            samples: Samples::Four,
            depth: DepthFormat::Depth32Float,
        },
        state: Fixed::uniform(Blend::Opaque, Depth::TestWrite, Cull::None, Coverage::Off),
    };
    let picked = program::check(&create_program, SOLID_MAGENTA_WGSL, &device.limits()).expect("MSAA program checks");
    let program_id = kept.ids.next();
    let made = pipeline(&gpu, &create_program, &picked, kept.picker.layout());
    kept.programs.keep(program_id, MAKER, made);

    let mesh = fullscreen_quad(&gpu, &mut kept);
    let place = Place {
        mesh,
        instances: Drawn::Count(1),
        joins: vec![Join {
            frame: Frame::Main(window()),
            pass: PassName::of::<StageA>(),
            program: ProgramId { id: program_id },
            bindings: Vec::new(),
        }],
    };
    let placed = kept.placement(&device, &place).expect("placement is made");
    let placement_id = kept.ids.next();
    kept.placements.keep(placement_id, MAKER, placed);
    assert_eq!(kept.listed(main_list(&[PlacementId { id: placement_id }]), MAKER), Ok(()));

    let pixels = frame_pixels(&gpu, &mut kept);
    assert!(gpu.drain_errors().is_empty(), "zero GPU validation errors with TRANSIENT_ATTACHMENT + StoreOp::Discard");

    let walk = main(&kept);
    // 4 logical targets (5 unaliased textures: 4x Float, 1x Float resolved, 4x Depth, 1x Float, 1x Float)
    // collapse to 4 physical slots (1x resolved shares with target 3), allocated lazily in `ScratchPool`.
    assert_eq!(walk.physical_slot_count(), 4);
    assert_eq!(walk.targets_bytes(), 0, "transient slots are owned by ScratchPool, not privately by Walk");
    let single_float_bytes = u64::from(FRAME_SIDE) * u64::from(FRAME_SIDE) * 8;
    let unaliased_bytes = single_float_bytes * 9;
    let pooled_bytes = kept.scratch.resident_bytes();
    assert!(
        pooled_bytes > 0 && pooled_bytes < unaliased_bytes,
        "pooled targets_bytes ({pooled_bytes}) must be non-zero and strictly less than unaliased ({unaliased_bytes})",
    );
    assert_eq!(pooled_bytes, kept.scratch.resident_bytes_counted());
    assert_eq!(pixels[0], [255, 255, 255, 255], "magenta + aliased cyan combine to white");
}

#[derive(Default)]
struct ReadbackKept {
    skipped: bool,
    device: Option<wgpu::Device>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

desk!(
    struct ReadbackDesk(ReadbackKept);
);

impl Bootstrap<ReadbackDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, ReadbackDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<ReadbackDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, ReadbackDesk, Self>) -> Result<(), Unbuilt> {
        let (device, queue, skipped) =
            if let Some((device, queue, _)) = test_gpu::primary("aliased ReadFrameTarget test") {
                (device, queue, false)
            } else {
                let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
                (device, queue, true)
            };
        cx.host().skipped = skipped;
        let gpu = cx.hand(Gpu::new(device.clone(), queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mappings) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        cx.begin(
            &(),
            RendererConfig {
                gpu,
                front,
                presenting,
                windows: Vec::new(),
                mapping,
                mapped,
                surfaced,
                roots: Vec::new(),
            },
        )?;
        let host = cx.host();
        host.device = Some(device);
        host.mappings = Some(mappings);
        host.mapped = Some(mapped_feed);
        host.ends.extend([Box::new(fronting) as Box<dyn Any>, Box::new(presents), Box::new(surfaced_feed)]);

        Ok(())
    }
}

#[derive(Plain)]
#[kind(name = "aether.test.aliasing.driver_config")]
struct DriverConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.aliasing.read_scenario")]
enum ReadScenario {
    AliasedPingPong,
    DiscardedDepth,
}

#[derive(Plain)]
#[kind(name = "aether.test.aliasing.build_scene")]
struct BuildScene(ReadScenario);

#[derive(Debug, Plain)]
#[kind(name = "aether.test.aliasing.scene_ready")]
struct SceneReady {
    frame: FrameId,
    texture: TextureId,
}

#[derive(Plain)]
#[kind(name = "aether.test.aliasing.driver_step")]
enum DriverStep {
    Mesh,
    Program,
    EffectA,
    EffectB,
    EffectEnd,
    Frame,
    Place,
}

#[derive(Bound)]
#[kind(name = "aether.test.aliasing.driver_phase")]
enum DriverPhase {
    Idle,
    MakingMesh { scenario: ReadScenario, held: Held<SceneReady> },
    MakingProgram { scenario: ReadScenario, mesh: MeshId, held: Held<SceneReady> },
    MakingEffectA { mesh: MeshId, program: ProgramId, held: Held<SceneReady> },
    MakingEffectB { mesh: MeshId, program: ProgramId, fx_a: ProgramId, held: Held<SceneReady> },
    MakingEffectEnd { mesh: MeshId, program: ProgramId, fx_a: ProgramId, fx_b: ProgramId, held: Held<SceneReady> },
    MakingFrame { mesh: MeshId, program: ProgramId, held: Held<SceneReady> },
    Placing { frame: FrameId, texture: TextureId, held: Held<SceneReady> },
    Ready,
}

#[derive(Bound)]
#[kind(name = "aether.test.aliasing.driver")]
struct AliasDriver {
    phase: DriverPhase,
}

fn put_bytes(turn: &mut Turn<'_, AliasDriver>, bytes: Vec<u8>) -> aethereal_actor::Bytes {
    turn.put(bytes).unwrap_or_else(|error| panic!("put blob failed: {error:?}"))
}

fn make_effect_msg(wgsl: &str, colour: ColourFormat, turn: &mut Turn<'_, AliasDriver>) -> CreateEffect {
    CreateEffect {
        wgsl: put_bytes(turn, wgsl.as_bytes().to_vec()),
        fragment: text!("shade"),
        reads: vec![Read::Float],
        bindings: Vec::new(),
        shape: Shape::flat(colour),
        blend: Blend::Opaque,
    }
}

#[actor(depends(RenderRoot))]
impl AliasDriver {
    fn begin(_: DriverConfig) -> Result<Self, Fault> {
        Ok(Self { phase: DriverPhase::Idle })
    }

    #[request]
    fn build(
        &mut self,
        BuildScene(scenario): BuildScene,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SceneReady>, Fault> {
        let (held, later) = turn.hold();
        self.phase = DriverPhase::MakingMesh { scenario, held };

        let corners: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
        let vertices: Vec<u8> = corners.into_iter().flatten().flat_map(f32::to_ne_bytes).collect();
        let indices: Vec<u8> = [0_u32, 1, 2, 0, 2, 3].into_iter().flat_map(u32::to_ne_bytes).collect();
        let mesh = CreateMesh {
            vertices: put_bytes(turn, vertices),
            indices: put_bytes(turn, indices),
            layout: corner_layout(),
        };
        turn.to(path::<RenderRoot>(())).ask(&mesh, &DriverStep::Mesh)?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn meshed(
        &mut self,
        (answered, _): (Answered<Meshed>, DriverStep),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Meshed::Made(mesh)) = answered else {
            panic!("mesh failed: {answered:?}")
        };
        let DriverPhase::MakingMesh { scenario, held } = core::mem::replace(&mut self.phase, DriverPhase::Idle) else {
            unreachable!();
        };
        self.phase = DriverPhase::MakingProgram { scenario, mesh, held };

        let (colour_fmt, depth_fmt, depth_mode) = match scenario {
            ReadScenario::AliasedPingPong => (ColourFormat::Rgba16Float, DepthFormat::None, Depth::Off),
            ReadScenario::DiscardedDepth => (ColourFormat::Rgba8, DepthFormat::Depth32Float, Depth::TestWrite),
        };
        let program = CreateProgram {
            wgsl: put_bytes(turn, SOLID_RED_DEPTH_WGSL.as_bytes().to_vec()),
            vertex: text!("place"),
            fragment: text!("shade"),
            layout: corner_layout(),
            instances: PerInstance::None,
            reads: Vec::new(),
            bindings: Vec::new(),
            shape: Shape { colours: Colours::One(colour_fmt), samples: Samples::One, depth: depth_fmt },
            state: Fixed::uniform(Blend::Opaque, depth_mode, Cull::None, Coverage::Off),
        };
        turn.to(path::<RenderRoot>(())).ask(&program, &DriverStep::Program)?;

        Ok(())
    }

    #[answer]
    fn programmed(
        &mut self,
        (answered, _): (Answered<Programmed>, DriverStep),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Programmed::Made(program)) = answered else {
            panic!("program failed: {answered:?}")
        };
        let DriverPhase::MakingProgram { scenario, mesh, held } =
            core::mem::replace(&mut self.phase, DriverPhase::Idle)
        else {
            unreachable!();
        };

        match scenario {
            ReadScenario::AliasedPingPong => {
                self.phase = DriverPhase::MakingEffectA { mesh, program, held };
                let fx_a = make_effect_msg(RED_TO_GREEN_WGSL, ColourFormat::Rgba16Float, turn);
                turn.to(path::<RenderRoot>(())).ask(&fx_a, &DriverStep::EffectA)?;
            }
            ReadScenario::DiscardedDepth => {
                self.phase = DriverPhase::MakingFrame { mesh, program, held };
                let ends =
                    Ends::Texture { size: Size { width: TEST_SIZE, height: TEST_SIZE }, format: TextureFormat::Rgba8 };
                let frame = FrameBuilder::on(ends).finish(StageA, Onto(depth::Write, ())).expect("depth frame builds");
                turn.to(path::<RenderRoot>(())).ask(&frame, &DriverStep::Frame)?;
            }
        }

        Ok(())
    }

    #[answer]
    fn effected(
        &mut self,
        (answered, step): (Answered<Effected>, DriverStep),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Effected::Made(MadeEffect { program: fx_id, .. })) = answered else {
            panic!("effect failed: {answered:?}");
        };
        match (step, core::mem::replace(&mut self.phase, DriverPhase::Idle)) {
            (DriverStep::EffectA, DriverPhase::MakingEffectA { mesh, program, held }) => {
                self.phase = DriverPhase::MakingEffectB { mesh, program, fx_a: fx_id, held };
                let fx_b = make_effect_msg(GREEN_TO_BLUE_WGSL, ColourFormat::Rgba16Float, turn);
                turn.to(path::<RenderRoot>(())).ask(&fx_b, &DriverStep::EffectB)?;
            }
            (DriverStep::EffectB, DriverPhase::MakingEffectB { mesh, program, fx_a, held }) => {
                self.phase = DriverPhase::MakingEffectEnd { mesh, program, fx_a, fx_b: fx_id, held };
                let fx_end = make_effect_msg(PASSTHROUGH_WGSL, ColourFormat::Rgba8, turn);
                turn.to(path::<RenderRoot>(())).ask(&fx_end, &DriverStep::EffectEnd)?;
            }
            (DriverStep::EffectEnd, DriverPhase::MakingEffectEnd { mesh, program, fx_a, fx_b, held }) => {
                self.phase = DriverPhase::MakingFrame { mesh, program, held };
                let fx_a =
                    EffectId::<(Float,)>::of(&MadeEffect { program: fx_a, reads: vec![Read::Float] }).expect("fx_a");
                let fx_b =
                    EffectId::<(Float,)>::of(&MadeEffect { program: fx_b, reads: vec![Read::Float] }).expect("fx_b");
                let fx_end =
                    EffectId::<(Float,)>::of(&MadeEffect { program: fx_id, reads: vec![Read::Float] }).expect("fx_end");
                let ends =
                    Ends::Texture { size: Size { width: TEST_SIZE, height: TEST_SIZE }, format: TextureFormat::Rgba8 };
                let mut builder = FrameBuilder::on(ends);
                let t0 = builder.draw(StageA, Float, scale::Full, samples::One, depth::Off, ());
                let t1 = builder.effect(StageB, Effect::new(&fx_a, (t0,)), Float, scale::Full);
                let t2 = builder.effect(StageC, Effect::new(&fx_b, (t1,)), Float, scale::Full);
                let frame = builder.finish(StageEnd, Effect::new(&fx_end, (t2,))).expect("frame builds");
                turn.to(path::<RenderRoot>(())).ask(&frame, &DriverStep::Frame)?;
            }
            _ => unreachable!(),
        }

        Ok(())
    }

    #[answer]
    fn framed(
        &mut self,
        (answered, _): (Answered<Framed>, DriverStep),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Framed::Texture { frame, texture }) = answered else {
            panic!("frame failed: {answered:?}")
        };
        let DriverPhase::MakingFrame { mesh, program, held } = core::mem::replace(&mut self.phase, DriverPhase::Idle)
        else {
            unreachable!();
        };
        self.phase = DriverPhase::Placing { frame, texture, held };
        let place = Place {
            mesh,
            instances: Drawn::Count(1),
            joins: vec![Join {
                frame: Frame::Texture(frame),
                pass: PassName::of::<StageA>(),
                program,
                bindings: Vec::new(),
            }],
        };
        turn.to(path::<RenderRoot>(())).ask(&place, &DriverStep::Place)?;

        Ok(())
    }

    #[answer]
    fn placed(
        &mut self,
        (answered, _): (Answered<Placed>, DriverStep),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Placed::Made(placement)) = answered else {
            panic!("placement failed: {answered:?}")
        };
        let DriverPhase::Placing { frame, texture, held } = core::mem::replace(&mut self.phase, DriverPhase::Ready)
        else {
            unreachable!();
        };
        let list = DrawList { entries: vec![Entry::Draw { placement, pointer: Pointer::Ignores }] };
        turn.to(path::<RenderRoot>(())).send(&list)?;
        turn.answer(held, &SceneReady { frame, texture })?;

        Ok(())
    }
}

impl Bootstrap<ReadbackDesk> for AliasDriver {
    const SECTION: &'static str = "alias_driver";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, ReadbackDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), DriverConfig)?;

        Ok(())
    }
}

fn boot_readback_harness() -> Result<Option<Harness<ReadbackDesk>>, Unheard> {
    let program =
        ReadbackDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<AliasDriver>();
    let mut harness = Harness::of(program)?;
    harness.settle();
    if harness.host().kept().skipped {
        return Ok(None);
    }

    Ok(Some(harness))
}

fn pump_mappings(harness: &mut Harness<ReadbackDesk>) {
    let requests = harness.host().kept().mappings.as_ref().expect("mappings").take();
    let feed = harness.host().kept().mapped.as_ref().expect("mapped").clone();
    for mapping in requests {
        let feed = feed.clone();
        mapping.start(move |done| {
            let _ = feed.push(done);
        });
    }
    let _ = harness.host().kept().device.as_ref().expect("device").poll(wgpu::PollType::wait_indefinitely());
    harness.settle();
}

fn decode_f16_rgba(bytes: &[u8]) -> [f32; 4] {
    let half = |bits: u16| -> f32 {
        let sign = f32::from_bits(u32::from(bits & 0x8000) << 16);
        let exp = (bits >> 10) & 0x1f;
        let frac = bits & 0x03ff;
        let val = if exp == 0 {
            f32::from(frac) * 2.0_f32.powi(-24)
        } else if exp == 31 {
            if frac == 0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        } else {
            (1.0 + f32::from(frac) / 1024.0) * 2.0_f32.powi(i32::from(exp) - 15)
        };
        if sign.is_sign_negative() {
            -val
        } else {
            val
        }
    };
    let read_u16 = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    [half(read_u16(0)), half(read_u16(2)), half(read_u16(4)), half(read_u16(6))]
}

#[test]
fn on_a_gpu_read_frame_target_returns_exact_early_pixels_of_aliased_target_before_overwrite() -> Result<(), Unheard> {
    // Catches ADR-0048 `ReadFrameTarget` returning a later aliased target's overwritten pixels instead of capturing
    // the early logical target inline right after its last writing pass.
    let Some(mut harness) = boot_readback_harness()? else {
        return Ok(());
    };
    let driver = harness.root::<AliasDriver>();
    let renderer = harness.root::<Renderer>();

    let ready_ask = harness.ask(driver, &BuildScene(ReadScenario::AliasedPingPong))?;
    harness.settle();
    let scene = match harness.answer(ready_ask)? {
        Answered::Yes(ready) => ready,
        Answered::No(why) => panic!("scene build failed: {why:?}"),
    };
    let SceneReady { frame, texture } = scene;

    // Run one Render cycle so the frame draws: t0 (red) -> t1 (green) -> t2 (blue, overwrites t0's slot) -> End (blue).
    harness.advance(Duration::from_millis(16));
    harness.settle();

    // Verify final output texture is blue (proving the full chain executed cleanly).
    let end_ask = harness.ask(renderer, &ReadBack { of: Readable::Texture(texture) })?;
    harness.settle();
    pump_mappings(&mut harness);
    let end_blob = match harness.answer(end_ask)? {
        Answered::Yes(Pixels::Read { pixels, .. }) => pixels,
        other => panic!("end readback failed: {other:?}"),
    };
    let end_bytes = harness.read(&end_blob).expect("end blob");
    assert_eq!(&end_bytes[..4], &[0, 0, 255, 255], "final output is blue");

    let patch = Region { x: 2, y: 2, width: 1, height: 1 };

    // Reading t2 (last writer to shared slot 0) is preserved and answers immediately without another Render!
    let t2_ask = harness.ask(renderer, &ReadFrameTarget { frame: Frame::Texture(frame), target: 2, region: patch })?;
    harness.settle();
    pump_mappings(&mut harness);
    let t2_blob = match harness.answer(t2_ask)? {
        Answered::Yes(TargetPixels::Read { kind: TargetKind::Float, pixels, .. }) => pixels,
        other => panic!("t2 readback failed: {other:?}"),
    };
    let t2_bytes = harness.read(&t2_blob).expect("t2 blob");
    assert_eq!(decode_f16_rgba(t2_bytes), [0.0, 0.0, 1.0, 1.0], "t2 holds blue");

    // Reading t0 (early aliased target whose slot was overwritten by t2 with blue!) queues an inline capture right
    // after pass 0 on the next Render and must return exact RED, never t2's blue.
    let t0_ask = harness.ask(renderer, &ReadFrameTarget { frame: Frame::Texture(frame), target: 0, region: patch })?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();
    pump_mappings(&mut harness);
    let t0_blob = match harness.answer(t0_ask)? {
        Answered::Yes(TargetPixels::Read { kind: TargetKind::Float, pixels, .. }) => pixels,
        other => panic!("t0 readback failed: {other:?}"),
    };
    let t0_bytes = harness.read(&t0_blob).expect("t0 blob");
    assert_eq!(
        decode_f16_rgba(t0_bytes),
        [1.0, 0.0, 0.0, 1.0],
        "aliased early target t0 must return red (its own pass output), not t2's overwritten blue",
    );

    // Out-of-bounds target index is still refused immediately.
    let bad_ask = harness.ask(renderer, &ReadFrameTarget { frame: Frame::Texture(frame), target: 9, region: patch })?;
    harness.settle();
    assert!(matches!(harness.answer(bad_ask)?, Answered::Yes(TargetPixels::Refused(ReadRefused::Target))));

    Ok(())
}

#[test]
fn on_a_gpu_read_frame_target_overrides_discarded_depth_store_to_return_exact_depth() -> Result<(), Unheard> {
    // Catches an unread 1x depth target whose normal `StoreOp::Discard` would yield garbage on ADR-0048
    // `ReadFrameTarget`, proving inline capture forces `StoreOp::Store` and copies the exact depth value.
    let Some(mut harness) = boot_readback_harness()? else {
        return Ok(());
    };
    let driver = harness.root::<AliasDriver>();
    let renderer = harness.root::<Renderer>();

    let ready_ask = harness.ask(driver, &BuildScene(ReadScenario::DiscardedDepth))?;
    harness.settle();
    let frame = match harness.answer(ready_ask)? {
        Answered::Yes(SceneReady { frame, .. }) => frame,
        Answered::No(why) => panic!("depth scene build failed: {why:?}"),
    };

    harness.advance(Duration::from_millis(16));
    harness.settle();

    let patch = Region { x: 3, y: 3, width: 1, height: 1 };
    let depth_ask =
        harness.ask(renderer, &ReadFrameTarget { frame: Frame::Texture(frame), target: 0, region: patch })?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();
    pump_mappings(&mut harness);

    let depth_blob = match harness.answer(depth_ask)? {
        Answered::Yes(TargetPixels::Read { kind: TargetKind::Depth, pixels, .. }) => pixels,
        other => panic!("depth readback failed: {other:?}"),
    };
    let depth_bytes = harness.read(&depth_blob).expect("depth blob");
    let depth = f32::from_le_bytes([depth_bytes[0], depth_bytes[1], depth_bytes[2], depth_bytes[3]]);
    assert!((depth - 0.25).abs() < 1e-4, "expected depth 0.25 from overridden StoreOp::Store, got {depth}");

    Ok(())
}

#[test]
fn on_a_gpu_bloom_frame_reduces_targets_bytes_at_1080p_and_4k() {
    // Catches regressions in physical target aliasing or `targets_bytes` accounting on a 14-target / 13-pass MSAA +
    // bloom frame matching the production stage pipeline.
    let Some((device, queue, _adapter)) = adapter_device("bloom frame target bytes measurement") else {
        return;
    };
    let mut kept = kept(&device);
    let make_fx = |kept: &mut Kept, reads: &[Read], colour: ColourFormat| -> ProgramId {
        let mut bindings = String::new();
        for (index, read) in reads.iter().enumerate() {
            let ty = match read {
                Read::Float => "texture_2d<f32>",
                Read::Uint => "texture_2d<u32>",
                Read::Depth => "texture_depth_2d",
            };
            bindings.push_str(&format!("@group(0) @binding({index}) var t{index}: {ty};\n"));
        }
        let wgsl = format!(
            "{bindings}\n@fragment fn shade(@builtin(position) _p: vec4<f32>) -> @location(0) vec4<f32> {{ return vec4(1.0); }}"
        );
        let create = CreateEffect {
            wgsl: blob(),
            fragment: text!("shade"),
            reads: reads.to_vec(),
            bindings: Vec::new(),
            shape: Shape::flat(colour),
            blend: Blend::Opaque,
        };
        assert_eq!(effect::check(&create, &wgsl, &device.limits()), Ok(()));
        let id = kept.ids.next();
        kept.programs.keep(id, MAKER, effect_pipeline(&device, &create, &wgsl));
        ProgramId { id }
    };

    let fx_inked = make_fx(&mut kept, &[Read::Float, Read::Uint, Read::Depth], ColourFormat::Rgba16Float);
    let fx_glare = make_fx(&mut kept, &[Read::Float, Read::Float], ColourFormat::Rgba16Float);
    let fx_soften = make_fx(&mut kept, &[Read::Float], ColourFormat::Rgba16Float);
    let fx_glow = make_fx(&mut kept, &[Read::Float, Read::Uint], ColourFormat::Rgba16Float);
    let fx_halo = make_fx(&mut kept, &[Read::Float, Read::Float, Read::Float], ColourFormat::Rgba16Float);
    let fx_compose = make_fx(&mut kept, &[Read::Float, Read::Float, Read::Float, Read::Float], ColourFormat::Bgra8);

    let spec = |kind, scale, samples| TargetSpec { kind, size: crate::frame::TargetSize::Scaled(scale), samples };
    let draw = |pass: PassSpec| pass.unpicked();
    crate::pass! {
        struct P0 = "aether.test.aliasing.bloom.p0";
        struct P1 = "aether.test.aliasing.bloom.p1";
        struct P2 = "aether.test.aliasing.bloom.p2";
        struct P3 = "aether.test.aliasing.bloom.p3";
        struct P4 = "aether.test.aliasing.bloom.p4";
        struct P5 = "aether.test.aliasing.bloom.p5";
        struct P6 = "aether.test.aliasing.bloom.p6";
        struct P7 = "aether.test.aliasing.bloom.p7";
        struct P8 = "aether.test.aliasing.bloom.p8";
        struct P9 = "aether.test.aliasing.bloom.p9";
        struct P10 = "aether.test.aliasing.bloom.p10";
        struct P11 = "aether.test.aliasing.bloom.p11";
        struct P12 = "aether.test.aliasing.bloom.p12";
    }

    let create = CreateFrame {
        ends: Ends::Window(window()),
        targets: vec![
            spec(TargetKind::Uint, Scale::Full, Samples::One),
            spec(TargetKind::Depth, Scale::Full, Samples::One),
            spec(TargetKind::Float, Scale::Full, Samples::Four),
            spec(TargetKind::Depth, Scale::Full, Samples::Four),
            spec(TargetKind::Float, Scale::Full, Samples::One),
            spec(TargetKind::Float, Scale::Full, Samples::One),
            spec(TargetKind::Float, Scale::Half, Samples::One),
            spec(TargetKind::Float, Scale::Quarter, Samples::One),
            spec(TargetKind::Float, Scale::Quarter, Samples::One),
            spec(TargetKind::Float, Scale::Quarter, Samples::One),
            spec(TargetKind::Float, Scale::Eighth, Samples::One),
            spec(TargetKind::Float, Scale::Eighth, Samples::One),
            spec(TargetKind::Float, Scale::Eighth, Samples::One),
            spec(TargetKind::Float, Scale::Quarter, Samples::One),
        ],
        passes: vec![
            draw(PassSpec::of::<P0>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(0))],
                depth: DepthUse::Write(Target::Texture(1)),
                reads: Vec::new(),
            })),
            draw(PassSpec::of::<P1>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(2))],
                depth: DepthUse::Write(Target::Texture(3)),
                reads: vec![Target::Texture(0), Target::Texture(1)],
            })),
            PassSpec::of::<P2>(Does::Effect {
                program: fx_inked,
                reads: vec![Target::Texture(2), Target::Texture(0), Target::Texture(1)],
                into: Target::Texture(4),
                bindings: Vec::new(),
            }),
            draw(PassSpec::of::<P3>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(5))],
                depth: DepthUse::Test(Target::Texture(1)),
                reads: vec![Target::Texture(4), Target::Texture(0)],
            })),
            PassSpec::of::<P4>(Does::Effect {
                program: fx_glare,
                reads: vec![Target::Texture(4), Target::Texture(5)],
                into: Target::Texture(6),
                bindings: Vec::new(),
            }),
            PassSpec::of::<P5>(Does::Effect {
                program: fx_soften,
                reads: vec![Target::Texture(6)],
                into: Target::Texture(7),
                bindings: Vec::new(),
            }),
            PassSpec::of::<P6>(Does::Effect {
                program: fx_soften,
                reads: vec![Target::Texture(7)],
                into: Target::Texture(8),
                bindings: Vec::new(),
            }),
            PassSpec::of::<P7>(Does::Effect {
                program: fx_glow,
                reads: vec![Target::Texture(4), Target::Texture(0)],
                into: Target::Texture(9),
                bindings: Vec::new(),
            }),
            PassSpec::of::<P8>(Does::Effect {
                program: fx_soften,
                reads: vec![Target::Texture(9)],
                into: Target::Texture(10),
                bindings: Vec::new(),
            }),
            PassSpec::of::<P9>(Does::Effect {
                program: fx_soften,
                reads: vec![Target::Texture(10)],
                into: Target::Texture(11),
                bindings: Vec::new(),
            }),
            PassSpec::of::<P10>(Does::Effect {
                program: fx_soften,
                reads: vec![Target::Texture(11)],
                into: Target::Texture(12),
                bindings: Vec::new(),
            }),
            PassSpec::of::<P11>(Does::Effect {
                program: fx_halo,
                reads: vec![Target::Texture(9), Target::Texture(11), Target::Texture(12)],
                into: Target::Texture(13),
                bindings: Vec::new(),
            }),
            PassSpec::of::<P12>(Does::Effect {
                program: fx_compose,
                reads: vec![Target::Texture(4), Target::Texture(5), Target::Texture(8), Target::Texture(13)],
                into: Target::End,
                bindings: Vec::new(),
            }),
        ],
    };
    assert_eq!(frame::check(&create, &kept), Ok(()));
    assert!(matches!(kept.frame(&device, create, MAKER), Ok(Framed::Made(_))));

    let transient_saves = device.adapter_info().transient_saves_memory == Some(true);
    kept.scratch.set_idle_cycles(1);

    // Fitting alone does not allocate transient scratch targets until a frame actually runs.
    kept.fit(&device, window(), Size { width: 1920, height: 1080 });
    assert_eq!(main(&kept).physical_slot_count(), 12);
    assert_eq!(kept.scratch.resident_bytes(), 0);

    // 1920x1080: unaliased 15 textures = 174,960,000 B.
    drawn_at(&device, &queue, &mut kept, (1920, 1080));
    let expected_1080p = if transient_saves {
        57_542_400
    } else {
        157_075_200
    };
    assert_eq!(kept.scratch.resident_bytes(), expected_1080p);
    assert_eq!(kept.scratch.resident_bytes_counted(), expected_1080p);

    // 3840x2160 (4K): unaliased 15 textures = 699,840,000 B; idle 1080p slots expire on sweep.
    drawn_at(&device, &queue, &mut kept, (3840, 2160));
    let expected_4k = if transient_saves {
        230_169_600
    } else {
        628_300_800
    };
    assert_eq!(kept.scratch.resident_bytes(), expected_4k);
    assert_eq!(kept.scratch.resident_bytes_counted(), expected_4k);
}

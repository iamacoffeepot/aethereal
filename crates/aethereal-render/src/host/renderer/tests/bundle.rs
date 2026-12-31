//! Real-GPU and atomic-rollback verification for [`CreateBundle`], [`BundleBuilder`], [`BundleHandles::release_all`],
//! [`FullscreenQuad`], [`GpuWriter`], `pass!`, and `prelude` (ADR-0021, ADR-0025).

use crate::host::Gpu;
use crate::host::mapping::Mapping;
use crate::host::renderer::RendererConfig;
use crate::host::surface::Front;
use crate::host::test_gpu;
use crate::prelude::*;
use crate::state::Mapped;
use aethereal_actor::{Answered, Beginning, Fault, Render, Requests, Turn, actor, path};
use aethereal_data::{Plain, text};
use aethereal_math::Vec4;
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Feed, Host, Unbuilt};
use aethereal_window::{Opening, Windows};
use core::any::Any;
use core::time::Duration;

crate::pass! {
    struct BundleScene = "aether.test.bundle.scene";
    struct BundleComposite = "aether.test.bundle.composite";
    struct BundleCompute = "aether.test.bundle.compute";
    struct BundleVolumeShow = "aether.test.bundle.volume_show";
}

/// Draws a full-screen quad coloured by the `tint` uniform.
const SCENE_WGSL: &str = "
@group(0) @binding(0) var<uniform> tint: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(corner, 0.5, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return tint;
}
";

/// Combines the intermediate scene target (group 0 binding 0) with a 2D texture (group 1 binding 0).
const COMPOSITE_WGSL: &str = "
@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(1) @binding(0) var tint_tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

@fragment
fn composite(@builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let base = textureLoad(scene_tex, vec2<i32>(pos.xy), 0);
    let extra = textureSampleLevel(tint_tex, samp, uv, 0.0);
    return vec4<f32>(base.rgb + extra.rgb, 1.0);
}
";

/// Compute shader filling a 2x2x2 `rgba16float` 3D volume with a constant colour.
const WRITE_VOL_WGSL: &str = "
@group(0) @binding(0) var vol: texture_storage_3d<rgba16float, write>;

@compute @workgroup_size(2, 2, 2)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
    textureStore(vol, vec3<i32>(id), vec4<f32>(0.5, 0.25, 0.75, 1.0));
}
";

/// Effect sampling the center of the 3D volume.
const SAMPLE_VOL_WGSL: &str = "
@group(1) @binding(0) var vol: texture_3d<f32>;
@group(1) @binding(1) var samp: sampler;

@fragment
fn shade(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return textureSampleLevel(vol, samp, vec3<f32>(uv, 0.5), 0.0);
}
";

desk!(
    struct BundleGpuDesk(BundleGpuKept);
);

#[derive(Default)]
struct BundleGpuKept {
    skipped: bool,
    device: Option<wgpu::Device>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<BundleGpuDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, BundleGpuDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<BundleGpuDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, BundleGpuDesk, Self>) -> Result<(), Unbuilt> {
        let (device, queue, skipped) =
            if let Some((device, queue, _)) = test_gpu::primary("atomic CreateBundle pipelines") {
                (device, queue, false)
            } else {
                let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
                (device, queue, true)
            };
        cx.host().skipped = skipped;
        let gpu = cx.hand(Gpu::new(device.clone(), queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        cx.host().ends.push(Box::new(fronting));
        let (presenting, presents) = cx.controller();
        let (mapping, mappings) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        cx.host().device = Some(device);
        cx.host().mappings = Some(mappings);
        cx.host().mapped = Some(mapped_feed);
        cx.host().ends.push(Box::new(presents));
        cx.host().ends.push(Box::new(surfaced_feed));
        let config = RendererConfig {
            gpu,
            front,
            presenting,
            windows: Vec::new(),
            mapping,
            mapped,
            surfaced,
            roots: Vec::new(),
        };
        cx.begin(&(), config)?;

        Ok(())
    }
}

fn pump_mappings(harness: &mut Harness<BundleGpuDesk>) {
    let Some(device) = harness.host().kept().device.clone() else {
        panic!("device kept");
    };
    let Some(feed) = harness.host().kept().mapped.clone() else {
        panic!("mapped feed kept");
    };
    let pending = harness.host().kept().mappings.as_ref().map_or_else(Vec::new, Requests::take);
    for mapping in pending {
        let feed = feed.clone();
        mapping.start(move |mapped| {
            let _ = feed.push(mapped);
        });
    }
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    harness.settle();
}

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.bundle.driver_config")]
struct BundleDriverConfig;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.bundle.run_pipeline")]
struct RunPipeline;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.bundle.run_rollback")]
struct RunRollback;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.bundle.run_invalid_slots")]
struct RunInvalidSlots;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.bundle.run_compute_bundle")]
struct RunComputeBundle;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.bundle.read_output")]
struct ReadOutput;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.bundle.teardown")]
struct Teardown;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.bundle.ctx")]
enum BundleCtx {
    Pipeline {
        uniforms: Slot<UniformsId>,
        mesh: Slot<MeshId>,
        texture: Slot<TextureId>,
        effect: Slot<MadeEffect>,
        frame: Slot<FrameId>,
        program: Slot<ProgramId>,
        placement: Slot<PlacementId>,
    },
    Rollback,
    InvalidSelf,
    InvalidForward,
    InvalidWrongKind,
    ComputeBundle {
        frame: Slot<FrameId>,
        dispatch: Slot<DispatchId>,
    },
    Read,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.bundle.driver_phase")]
enum DriverPhase {
    Idle,
    Live { handles: BundleHandles, end_texture: TextureId },
    Released,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.bundle.driver")]
struct BundleDriver {
    phase: DriverPhase,
    pixels: Vec<u8>,
    refusals: Vec<(u32, BundleRefused)>,
    stats: Vec<FrameStats>,
    dispatches_ran: u32,
}

fn assert_close_rgba(actual: &[u8], expected: [u8; 4], tolerance: u8, label: &str) {
    assert_eq!(actual.len(), 4, "{label}: expected 4 RGBA bytes");
    for (channel, (&got, want)) in actual.iter().zip(expected).enumerate() {
        assert!(
            got.abs_diff(want) <= tolerance,
            "{label} channel {channel}: got {got}, expected {want} +/- {tolerance} (pixel={actual:?})"
        );
    }
}

impl Bootstrap<BundleGpuDesk> for BundleDriver {
    const SECTION: &'static str = "bundle_driver";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, BundleGpuDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), BundleDriverConfig)?;

        Ok(())
    }
}

#[actor(depends(Renderer))]
impl BundleDriver {
    fn begin(_: BundleDriverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Renderer>(())).send(&SubscribeFrameStats)?;

        Ok(Self {
            phase: DriverPhase::Idle,
            pixels: Vec::new(),
            refusals: Vec::new(),
            stats: Vec::new(),
            dispatches_ran: 0,
        })
    }

    #[tell]
    fn frame_stats(&mut self, stats: FrameStats, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stats.push(stats);

        Ok(())
    }

    #[tell]
    fn dispatch_ran(&mut self, ran: DispatchRan, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(ran, DispatchRan::Ran(_)) {
            self.dispatches_ran += 1;
        }

        Ok(())
    }

    #[tell]
    fn run_pipeline(&mut self, _: RunPipeline, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut writer = GpuWriter::new();
        writer.put(&Vec4::new(0.25, 0.5, 0.0, 1.0));
        let Ok(uniform_bytes) = turn.put(writer.into_bytes()) else {
            panic!("uniform blob put");
        };
        let mut blue_texels = GpuWriter::with_capacity(16);
        for _ in 0..4 {
            blue_texels.put_unorm8x4([0.0, 0.0, 1.0, 1.0]);
        }
        let Ok(texture_bytes) = turn.put(blue_texels.into_bytes()) else {
            panic!("texture blob put");
        };
        let Ok(scene_wgsl) = turn.put(SCENE_WGSL.as_bytes().to_vec()) else {
            panic!("scene wgsl blob put");
        };
        let Ok(composite_wgsl) = turn.put(COMPOSITE_WGSL.as_bytes().to_vec()) else {
            panic!("composite wgsl blob put");
        };

        let mut bundle = BundleBuilder::new();
        let uniforms = bundle.uniforms(CreateUniforms { bytes: uniform_bytes });
        let Ok(mesh) = bundle.fullscreen_quad(turn) else {
            panic!("fullscreen quad blob put");
        };
        let texture =
            bundle.texture(CreateTexture { width: 2, height: 2, format: TextureFormat::Rgba8, pixels: texture_bytes });
        let effect = bundle.effect(
            CreateEffect::new(composite_wgsl, text!("composite"), Shape::flat(ColourFormat::Rgba8))
                .with_reads(vec![Read::Float])
                .with_binding(1, 0, BindingKind::Texture)
                .with_binding(1, 1, BindingKind::Sampler),
        );
        let frame = bundle.frame(BundleFrame::new(
            Ends::Texture { size: Size { width: 4, height: 4 }, format: TextureFormat::Rgba8 },
            vec![TargetSpec {
                kind: TargetKind::Float,
                size: crate::frame::TargetSize::Scaled(Scale::Full),
                samples: Samples::One,
            }],
            vec![
                BundlePassSpec::of::<BundleScene>(BundleDoes::Draw {
                    into: vec![Attachment::clear(Target::Texture(0))],
                    depth: DepthUse::Off,
                    reads: Vec::new(),
                }),
                BundlePassSpec::of::<BundleComposite>(BundleDoes::Effect {
                    program: effect.into(),
                    reads: vec![Target::Texture(0)],
                    into: Target::End,
                    bindings: vec![
                        BundleBind::new(1, 0, texture),
                        BundleBind::new(1, 1, Sampling { filter: Filter::Nearest, wrap: Wrap::Clamp }),
                    ],
                }),
            ],
        ));
        let program = bundle.program(
            CreateProgram::new(
                scene_wgsl,
                text!("place"),
                text!("shade"),
                FullscreenQuad::layout(),
                Shape::flat(ColourFormat::Rgba16Float),
            )
            .with_binding(0, 0, BindingKind::Uniform { bytes: 16 }),
        );
        let placement = bundle.place(BundlePlace::new(
            mesh,
            BundleDrawn::Count(1),
            vec![BundleJoin::to::<BundleScene>(
                frame.as_texture_frame(),
                program,
                vec![BundleBind::new(0, 0, uniforms)],
            )],
        ));

        let request = bundle.build();
        let ctx = BundleCtx::Pipeline { uniforms, mesh, texture, effect, frame, program, placement };
        turn.to(path::<Renderer>(())).ask(&request, &ctx)?;

        Ok(())
    }

    #[tell]
    fn run_rollback(&mut self, _: RunRollback, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(uniform_bytes) = turn.put(pack_gpu_bytes(&Vec4::new(1.0, 0.0, 0.0, 1.0))) else {
            panic!("uniform blob put");
        };
        let Ok(texture_bytes) = turn.put(vec![255_u8; 2 * 2 * 4]) else {
            panic!("texture blob put");
        };
        let Ok(broken_wgsl) = turn.put(b"fn broken( -> !!!".to_vec()) else {
            panic!("broken wgsl blob put");
        };

        let mut bundle = BundleBuilder::new();
        let _uniforms = bundle.uniforms(CreateUniforms { bytes: uniform_bytes });
        let Ok(_quad) = bundle.fullscreen_quad(turn) else {
            panic!("quad blob put");
        };
        let _texture =
            bundle.texture(CreateTexture { width: 2, height: 2, format: TextureFormat::Rgba8, pixels: texture_bytes });
        let _broken = bundle.program(CreateProgram::new(
            broken_wgsl,
            text!("place"),
            text!("shade"),
            FullscreenQuad::layout(),
            Shape::flat(ColourFormat::Rgba8),
        ));

        let request = bundle.build();
        turn.to(path::<Renderer>(())).ask(&request, &BundleCtx::Rollback)?;

        Ok(())
    }

    #[tell]
    fn run_invalid_slots(&mut self, _: RunInvalidSlots, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let self_ref = CreateBundle {
            steps: vec![BundleStep::Place(BundlePlace::new(BundleRef::Slot(0), BundleDrawn::Count(1), Vec::new()))],
        };
        turn.to(path::<Renderer>(())).ask(&self_ref, &BundleCtx::InvalidSelf)?;

        let Ok(quad) = FullscreenQuad::create_mesh(turn) else {
            panic!("quad blob put");
        };
        let forward_ref = CreateBundle {
            steps: vec![
                BundleStep::Place(BundlePlace::new(BundleRef::Slot(1), BundleDrawn::Count(1), Vec::new())),
                BundleStep::Mesh(quad),
            ],
        };
        turn.to(path::<Renderer>(())).ask(&forward_ref, &BundleCtx::InvalidForward)?;

        let Ok(uniform_bytes) = turn.put(pack_gpu_bytes(&[1.0_f32; 4])) else {
            panic!("uniform blob put");
        };
        let wrong_kind = CreateBundle {
            steps: vec![
                BundleStep::Uniforms(CreateUniforms { bytes: uniform_bytes }),
                BundleStep::Place(BundlePlace::new(BundleRef::Slot(0), BundleDrawn::Count(1), Vec::new())),
            ],
        };
        turn.to(path::<Renderer>(())).ask(&wrong_kind, &BundleCtx::InvalidWrongKind)?;

        Ok(())
    }

    #[tell]
    fn run_compute_bundle(&mut self, _: RunComputeBundle, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(empty) = turn.put(Vec::new()) else {
            panic!("empty blob put");
        };
        let Ok(compute_wgsl) = turn.put(WRITE_VOL_WGSL.as_bytes().to_vec()) else {
            panic!("compute wgsl put");
        };
        let Ok(sample_wgsl) = turn.put(SAMPLE_VOL_WGSL.as_bytes().to_vec()) else {
            panic!("sample wgsl put");
        };

        let mut bundle = BundleBuilder::new();
        let volume = bundle.texture_3d(CreateTexture3d {
            width: 2,
            height: 2,
            depth: 2,
            format: TextureFormat::Rgba16Float,
            writable: true,
            pixels: empty,
        });
        let compute_prog = bundle.compute(CreateCompute::new(compute_wgsl, text!("fill")).with_binding(
            0,
            0,
            BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba16Float },
        ));
        let compute_frame = bundle.frame(BundleFrame::new(
            Ends::Compute,
            Vec::new(),
            vec![BundlePassSpec::of::<BundleCompute>(BundleDoes::Compute { reads: Vec::new() })],
        ));
        let dispatch = bundle.dispatch(BundleDispatch::new(
            BundleDispatchTarget::to::<BundleCompute>(
                compute_frame.as_compute_frame(),
                compute_prog,
                vec![BundleBind::new(0, 0, volume)],
            ),
            BundleInvocations::Workgroups([1, 1, 1]),
            Runs::Once,
        ));
        let show_effect = bundle.effect(
            CreateEffect::new(sample_wgsl, text!("shade"), Shape::flat(ColourFormat::Rgba8))
                .with_binding(1, 0, BindingKind::Texture3d)
                .with_binding(1, 1, BindingKind::Sampler),
        );
        let show_frame = bundle.frame(BundleFrame::new(
            Ends::Texture { size: Size { width: 2, height: 2 }, format: TextureFormat::Rgba8 },
            Vec::new(),
            vec![BundlePassSpec::of::<BundleVolumeShow>(BundleDoes::Effect {
                program: show_effect.into(),
                reads: Vec::new(),
                into: Target::End,
                bindings: vec![
                    BundleBind::new(1, 0, volume),
                    BundleBind::new(1, 1, Sampling { filter: Filter::Nearest, wrap: Wrap::Clamp }),
                ],
            })],
        ));

        let request = bundle.build();
        let ctx = BundleCtx::ComputeBundle { frame: show_frame, dispatch };
        turn.to(path::<Renderer>(())).ask(&request, &ctx)?;

        Ok(())
    }

    #[tell]
    fn read_output(&mut self, _: ReadOutput, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let DriverPhase::Live { end_texture, .. } = &self.phase else {
            return Ok(());
        };
        let read = ReadBack { of: Readable::Texture(*end_texture) };
        turn.to(path::<Renderer>(())).ask(&read, &BundleCtx::Read)?;

        Ok(())
    }

    #[tell]
    fn teardown(&mut self, _: Teardown, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let DriverPhase::Live { handles, .. } = &self.phase else {
            return Ok(());
        };
        handles.release_all(turn, path::<Renderer>(()))?;
        self.phase = DriverPhase::Released;

        Ok(())
    }

    #[answer]
    fn bundled(
        &mut self,
        (answer, ctx): (Answered<Bundled>, BundleCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(bundled) = answer else {
            panic!("bundle request unanswered: {answer:?}");
        };
        match (bundled, ctx) {
            (
                Bundled::Made(handles),
                BundleCtx::Pipeline { uniforms, mesh, texture, effect, frame, program, placement },
            ) => {
                assert!(handles.uniforms(uniforms).is_some());
                assert!(handles.mesh(mesh).is_some());
                assert!(handles.texture(texture).is_some());
                assert!(handles.effect(effect).is_some());
                assert!(handles.frame(frame).is_some());
                assert!(handles.program(program).is_some());
                let Some(end_texture) = handles.frame_texture(frame) else {
                    panic!("expected output texture from Ends::Texture frame");
                };
                let Some(placement_id) = handles.placement(placement) else {
                    panic!("expected placement id");
                };
                let list =
                    DrawList { entries: vec![Entry::Draw { placement: placement_id, pointer: Pointer::Ignores }] };
                turn.to(path::<Renderer>(())).send(&list)?;
                self.phase = DriverPhase::Live { handles, end_texture };
            }
            (Bundled::Made(handles), BundleCtx::ComputeBundle { frame, dispatch }) => {
                let Some(end_texture) = handles.frame_texture(frame) else {
                    panic!("expected output texture from show frame");
                };
                let Some(dispatch_id) = handles.dispatch(dispatch) else {
                    panic!("expected dispatch id");
                };
                let list = DrawList { entries: vec![Entry::Run(dispatch_id)] };
                turn.to(path::<Renderer>(())).send(&list)?;
                self.phase = DriverPhase::Live { handles, end_texture };
            }
            (Bundled::Refused { step, reason }, _) => {
                self.refusals.push((step, reason));
            }
            (other, ctx) => panic!("unexpected bundle answer {other:?} for {ctx:?}"),
        }

        Ok(())
    }

    #[answer]
    fn read_pixels(
        &mut self,
        (answer, _): (Answered<Pixels>, BundleCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Pixels::Read { pixels, .. }) = answer else {
            panic!("readback failed: {answer:?}");
        };
        self.pixels = turn.read(&pixels).to_vec();

        Ok(())
    }
}

#[test]
fn on_a_gpu_create_bundle_builds_full_pipeline_renders_exact_pixels_and_releases_cleanly() -> Result<(), Unheard> {
    // Catches slot wiring errors across uniforms, FullscreenQuad mesh, 2D texture, effect, offscreen frame, draw
    // program, and placement inside one CreateBundle, or leaked resources after `BundleHandles::release_all`.
    let program =
        BundleGpuDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<BundleDriver>();
    let mut harness = Harness::of(program)?;
    if harness.host().kept().skipped {
        return Ok(());
    }
    let driver = harness.root::<BundleDriver>();

    harness.tell(driver, &RunPipeline)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    harness.tell(driver, &ReadOutput)?;
    harness.settle();
    pump_mappings(&mut harness);

    let active_state = harness.state(driver)?;
    assert_eq!(active_state.pixels.len(), 4 * 4 * 4, "4x4 RGBA8 readback");
    for pixel in active_state.pixels.chunks_exact(4) {
        assert_close_rgba(pixel, [64, 128, 255, 255], 1, "bundled scene + effect composite pixel");
    }
    let Some(live_stats) = active_state.stats.last().copied() else {
        panic!("expected FrameStats while bundle resources are alive");
    };
    assert_eq!(live_stats.alive.meshes, 1);
    assert_eq!(live_stats.alive.textures, 2);
    assert_eq!(live_stats.alive.programs, 2);
    assert_eq!(live_stats.alive.placements, 1);
    assert!(live_stats.memory.meshes_bytes > 0);
    assert!(live_stats.memory.textures_bytes > 0);
    assert!(live_stats.memory.targets_bytes > 0);
    assert!(live_stats.memory.buffers_bytes > 0);

    harness.tell(driver, &Teardown)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    let released_state = harness.state(driver)?;
    let Some(after_stats) = released_state.stats.last().copied() else {
        panic!("expected FrameStats after release_all");
    };
    assert_eq!(after_stats.alive.meshes, 0);
    assert_eq!(after_stats.alive.textures, 0);
    assert_eq!(after_stats.alive.programs, 0);
    assert_eq!(after_stats.alive.placements, 0);
    assert_eq!(after_stats.memory.meshes_bytes, 0);
    assert_eq!(after_stats.memory.textures_bytes, 0);
    assert_eq!(after_stats.memory.targets_bytes, 0);
    assert_eq!(after_stats.memory.buffers_bytes, 0);

    Ok(())
}

#[test]
fn on_a_gpu_create_bundle_rolls_back_all_earlier_resources_when_a_later_step_fails() -> Result<(), Unheard> {
    // Catches partial-creation leaks when a later step (step 3 broken WGSL) fails validation after earlier uniforms,
    // mesh, and texture steps have already allocated GPU buffers and textures.
    let program =
        BundleGpuDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<BundleDriver>();
    let mut harness = Harness::of(program)?;
    if harness.host().kept().skipped {
        return Ok(());
    }
    let driver = harness.root::<BundleDriver>();

    harness.tell(driver, &RunRollback)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    let state = harness.state(driver)?;
    assert_eq!(state.refusals.len(), 1);
    let (step, reason) = &state.refusals[0];
    assert_eq!(*step, 3);
    assert!(
        matches!(reason, BundleRefused::Program(ProgramRefused::Parse { .. })),
        "expected WGSL parse refusal at step 3, got {reason:?}"
    );
    let Some(report) = state.stats.last().copied() else {
        panic!("expected FrameStats after rolled-back bundle");
    };
    assert_eq!(report.alive.meshes, 0);
    assert_eq!(report.alive.textures, 0);
    assert_eq!(report.alive.programs, 0);
    assert_eq!(report.alive.placements, 0);
    assert_eq!(report.memory.meshes_bytes, 0);
    assert_eq!(report.memory.textures_bytes, 0);
    assert_eq!(report.memory.targets_bytes, 0);
    assert_eq!(report.memory.buffers_bytes, 0);

    Ok(())
}

#[test]
fn create_bundle_refuses_self_forward_and_wrong_kind_slot_references_and_rolls_back() -> Result<(), Unheard> {
    // Catches out-of-bounds, self-referential, forward, or wrong-kind slot indices bypassing validation or leaking
    // earlier resources allocated before the invalid slot reference.
    let program =
        BundleGpuDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<BundleDriver>();
    let mut harness = Harness::of(program)?;
    let driver = harness.root::<BundleDriver>();

    harness.tell(driver, &RunInvalidSlots)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    let state = harness.state(driver)?;
    assert_eq!(
        state.refusals,
        vec![
            (0, BundleRefused::InvalidSlot { slot: 0, expected: SlotKind::Mesh }),
            (0, BundleRefused::InvalidSlot { slot: 1, expected: SlotKind::Mesh }),
            (1, BundleRefused::InvalidSlot { slot: 0, expected: SlotKind::Mesh }),
        ]
    );
    let Some(report) = state.stats.last().copied() else {
        panic!("expected FrameStats after invalid slot refusals");
    };
    assert_eq!(report.memory.buffers_bytes, 0);
    assert_eq!(report.alive.meshes, 0);

    Ok(())
}

#[test]
fn on_a_gpu_create_bundle_wires_3d_texture_compute_dispatch_and_sample_frame_in_one_ask() -> Result<(), Unheard> {
    // Catches compute dispatch slot wiring, 3D storage texture binding inside a bundle, cross-frame ordering between
    // bundled Compute and Texture frames, and cleanup of bundled 3D textures and compute pipelines.
    let program =
        BundleGpuDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<BundleDriver>();
    let mut harness = Harness::of(program)?;
    if harness.host().kept().skipped {
        return Ok(());
    }
    let driver = harness.root::<BundleDriver>();

    harness.tell(driver, &RunComputeBundle)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    harness.tell(driver, &ReadOutput)?;
    harness.settle();
    pump_mappings(&mut harness);

    let active_state = harness.state(driver)?;
    assert_eq!(active_state.dispatches_ran, 1);
    assert_eq!(active_state.pixels.len(), 2 * 2 * 4);
    for pixel in active_state.pixels.chunks_exact(4) {
        assert_close_rgba(pixel, [128, 64, 191, 255], 2, "bundled compute 3D volume pixel");
    }

    harness.tell(driver, &Teardown)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    let released_state = harness.state(driver)?;
    let Some(after_stats) = released_state.stats.last().copied() else {
        panic!("expected FrameStats after compute bundle release_all");
    };
    assert_eq!(after_stats.alive.textures, 0);
    assert_eq!(after_stats.alive.programs, 0);
    assert_eq!(after_stats.memory.textures_bytes, 0);
    assert_eq!(after_stats.memory.targets_bytes, 0);

    Ok(())
}

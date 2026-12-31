//! End-to-end real-GPU tests for depth-only shadow passes (`Depth16Unorm` and `Depth32Float`, zero colour targets,
//! vertex-only and alpha-discard fragment shaders), hardware depth bias, and `BindingKind::ComparisonSampler` /
//! `textureSampleCompare` read back via `ReadBack` (ADR-0021, ADR-0025).

use crate::draw_list::{DrawList, Entry, Pointer};
use crate::effect::{CreateEffect, EffectId, Effected, Read};
use crate::frame::builder::{Depth16, Depth32, Effect, FrameBuilder, Onto, OntoDepth, depth, samples, scale};
use crate::frame::{Ends, Frame, FrameId, Framed, Size};
use crate::host::Gpu;
use crate::host::mapping::Mapping;
use crate::host::renderer::{Renderer, RendererConfig};
use crate::host::surface::Front;
use crate::host::test_gpu;
use crate::mapping::Mapped;
use crate::mesh::{Attribute, CreateMesh, MeshId, Meshed, VertexFormat, VertexLayout};
use crate::pass::Pass;
use crate::placement::{Bind, ComparisonSampling, Drawn, Join, Place, Placed, PlacementId, Resource};
use crate::program::{
    Binding, BindingKind, Blend, Coverage, CreateProgram, Cull, Depth, DepthBias, Fixed, PerInstance, ProgramId,
    Programmed,
};
use crate::readback::{Pixels, ReadBack, ReadRefused, Readable};
use crate::rendering::Renderer as RenderRoot;
use crate::shape::{ColourFormat, DepthFormat, Shape};
use crate::stats::FrameBudget;
use crate::texture::{TextureFormat, TextureId};
use aethereal_actor::{Answered, Fault, Render, Requests, Turn, actor, path};
use aethereal_data::{Plain, text};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Feed, Host, Unbuilt};
use aethereal_window::{Opening, Windows};
use core::any::Any;
use core::time::Duration;

/// Shadow map output dimensions (16x16 gives clean interior pixels well away from the 2x2 PCF edge).
const SHADOW_SIZE: u32 = 16;

/// Depth-only shadow caster pass.
#[derive(Plain)]
#[kind(name = "aether.test.shadow_depth.shadow_pass")]
struct ShadowPass;

impl Pass for ShadowPass {}

/// Second pass that reads the depth target with a hardware comparison sampler and writes lit/shadowed pixels.
#[derive(Plain)]
#[kind(name = "aether.test.shadow_depth.lit_pass")]
struct LitPass;

impl Pass for LitPass {}

/// Which end-to-end shadow scenario the headless GPU driver executes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.shadow_depth.scenario")]
enum Scenario {
    /// Vertex-only `Depth16Unorm` depth pass with polygon bias + `Effect` pass sampling via `textureSampleCompare`.
    Depth16VertexOnlyEffect,
    /// Fragment alpha-discard `Depth32Float` depth pass (`targets: &[]`) + `Effect` pass sampling via
    /// `textureSampleCompare`.
    Depth32AlphaDiscardEffect,
    /// Vertex-only `Depth16Unorm` depth pass + `Draw` pass reading `Read::Depth` with `ComparisonSampler`.
    Depth16VertexOnlyDrawPass,
    /// Cross-frame shadow map: frame 1 (`Ends::Depth` `Depth32Float`, vertex-only `OntoDepth`) sampled by frame 2
    /// through `BindingKind::DepthTexture` (`textureLoad` on `texture_depth_2d`), plus `ReadBack` format refusal.
    CrossFrameEndsDepth,
}

/// Vertex-only shadow caster: outputs clip position directly, with no fragment stage.
const SHADOW_VERTEX_ONLY_WGSL: &str = "
@vertex
fn vs_shadow(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return vec4(pos, 1.0);
}
";

/// Alpha-discard depth-only shadow caster: discards the lower half (`uv.y > 0.5`) and declares zero colour outputs.
const SHADOW_ALPHA_DISCARD_WGSL: &str = "
struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_shadow(@location(0) pos: vec3<f32>) -> Out {
    let uv = vec2(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
    return Out(vec4(pos, 1.0), uv);
}

@fragment
fn fs_alpha_depth(input: Out) {
    if (input.uv.y > 0.5) {
        discard;
    }
}
";

/// Fullscreen effect comparing `shadow_map` at reference depth `0.5` with a hardware `sampler_comparison`.
const LIT_EFFECT_WGSL: &str = "
@group(0) @binding(0) var shadow_map: texture_depth_2d;
@group(1) @binding(0) var shadow_sampler: sampler_comparison;

@fragment
fn fs_lit(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let visibility = textureSampleCompare(shadow_map, shadow_sampler, uv, 0.5);
    return vec4(visibility, visibility, visibility, 1.0);
}
";

/// Cross-frame draw program sampling a depth frame's `TextureId` via `BindingKind::DepthTexture` and `textureLoad`.
const CROSS_FRAME_LIT_WGSL: &str = "
@group(0) @binding(0) var shadow_map: texture_depth_2d;

@vertex
fn vs_lit(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return vec4(pos, 1.0);
}

@fragment
fn fs_lit(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let depth = textureLoad(shadow_map, vec2<i32>(pos.xy), 0);
    let lit = select(0.0, 1.0, depth > 0.5);
    return vec4(lit, lit, lit, 1.0);
}
";

/// Draw program reading `shadow_map` at group 0 and binding `sampler_comparison` at group 1.
const LIT_DRAW_WGSL: &str = "
@group(0) @binding(0) var shadow_map: texture_depth_2d;
@group(1) @binding(0) var shadow_sampler: sampler_comparison;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_lit(@location(0) pos: vec3<f32>) -> Out {
    let uv = vec2(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
    return Out(vec4(pos, 1.0), uv);
}

@fragment
fn fs_lit(input: Out) -> @location(0) vec4<f32> {
    let visibility = textureSampleCompare(shadow_map, shadow_sampler, input.uv, 0.5);
    return vec4(visibility, visibility, visibility, 1.0);
}
";

desk!(
    struct ShadowGpuDesk(ShadowGpuKept);
);

#[derive(Default)]
struct ShadowGpuKept {
    skipped: bool,
    device: Option<wgpu::Device>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<ShadowGpuDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, ShadowGpuDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<ShadowGpuDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, ShadowGpuDesk, Self>) -> Result<(), Unbuilt> {
        let (device, queue, skipped) =
            if let Some((device, queue, _)) = test_gpu::primary("depth-only shadow passes and comparison sampler") {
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
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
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

        let host = cx.host();
        host.device = Some(device);
        host.mappings = Some(mapping_requests);
        host.mapped = Some(mapped_feed);
        host.ends.extend([Box::new(fronting) as Box<dyn Any>, Box::new(presents), Box::new(surfaced_feed)]);

        Ok(())
    }
}

#[derive(Plain)]
#[kind(name = "aether.test.shadow_depth.start")]
struct Start {
    scenario: Scenario,
}

#[derive(Plain)]
#[kind(name = "aether.test.shadow_depth.read_result")]
struct ReadResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.shadow_depth.step")]
enum StepCtx {
    ShadowMesh,
    FullscreenMesh,
    ShadowProgram,
    LitEffect,
    LitDrawProgram,
    Frame,
    LitFrame,
    PlaceShadow,
    PlaceLit,
    ReadBackDepth,
    ReadBack,
}

#[derive(Debug, aethereal_data::Bound)]
#[kind(name = "aether.test.shadow_depth.phase")]
enum Phase {
    Idle,
    MakingShadowMesh,
    MakingFullscreenMesh {
        shadow_mesh: MeshId,
    },
    MakingShadowProgram {
        shadow_mesh: MeshId,
        full_mesh: MeshId,
    },
    MakingLitEffect {
        shadow_mesh: MeshId,
        shadow_program: ProgramId,
    },
    MakingLitDrawProgram {
        shadow_mesh: MeshId,
        full_mesh: MeshId,
        shadow_program: ProgramId,
    },
    MakingFrame {
        shadow_mesh: MeshId,
        full_mesh: MeshId,
        shadow_program: ProgramId,
        lit_program: ProgramId,
    },
    MakingLitFrame {
        shadow_frame: FrameId,
        shadow_texture: TextureId,
        shadow_mesh: MeshId,
        full_mesh: MeshId,
        shadow_program: ProgramId,
        lit_program: ProgramId,
    },
    PlacingShadow {
        frame: FrameId,
        lit_frame: FrameId,
        shadow_texture: Option<TextureId>,
        texture: TextureId,
        full_mesh: MeshId,
        lit_program: ProgramId,
    },
    PlacingLit {
        shadow_texture: Option<TextureId>,
        texture: TextureId,
        shadow_placement: PlacementId,
    },
    Ready {
        shadow_texture: Option<TextureId>,
        texture: TextureId,
    },
    CheckingDepthReadBack {
        texture: TextureId,
    },
    Reading,
    Done {
        pixels: Vec<u8>,
    },
}

#[derive(Debug, aethereal_data::Bound)]
#[kind(name = "aether.test.shadow_depth.driver")]
struct ShadowDriver {
    scenario: Scenario,
    phase: Phase,
}

impl Bootstrap<ShadowGpuDesk> for ShadowDriver {
    const SECTION: &'static str = "shadow_driver";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, ShadowGpuDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ReadResult)?;

        Ok(())
    }
}

fn quad_bytes(left: f32, right: f32, bottom: f32, top: f32, z: f32) -> (Vec<u8>, Vec<u8>) {
    let vertices: [[f32; 3]; 4] = [[left, bottom, z], [right, bottom, z], [right, top, z], [left, top, z]];
    let vbytes: Vec<u8> = vertices.into_iter().flatten().flat_map(f32::to_le_bytes).collect();
    let indices: [u32; 6] = [0, 1, 2, 0, 2, 3];
    let ibytes: Vec<u8> = indices.into_iter().flat_map(u32::to_le_bytes).collect();

    (vbytes, ibytes)
}

fn pos3_layout() -> VertexLayout {
    VertexLayout { stride: 12, attributes: vec![Attribute { location: 0, format: VertexFormat::Float32x3, offset: 0 }] }
}

fn put_bytes(turn: &mut Turn<'_, ShadowDriver>, bytes: Vec<u8>) -> aethereal_actor::Bytes {
    turn.put(bytes).unwrap_or_else(|error| panic!("put blob failed: {error:?}"))
}

#[actor(depends(RenderRoot))]
impl ShadowDriver {
    fn begin(_: ReadResult) -> Result<Self, Fault> {
        Ok(Self { scenario: Scenario::Depth16VertexOnlyEffect, phase: Phase::Idle })
    }

    #[tell]
    fn start(&mut self, start: Start, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.scenario = start.scenario;
        let (vbytes, ibytes) = match self.scenario {
            Scenario::Depth16VertexOnlyEffect | Scenario::Depth16VertexOnlyDrawPass | Scenario::CrossFrameEndsDepth => {
                // Occluder covering left half of NDC at z = 0.25.
                quad_bytes(-1.0, 0.0, -1.0, 1.0, 0.25)
            }
            Scenario::Depth32AlphaDiscardEffect => {
                // Full-screen quad at z = 0.25; fragment shader discards lower half (uv.y > 0.5).
                quad_bytes(-1.0, 1.0, -1.0, 1.0, 0.25)
            }
        };
        let create =
            CreateMesh { layout: pos3_layout(), vertices: put_bytes(turn, vbytes), indices: put_bytes(turn, ibytes) };
        self.phase = Phase::MakingShadowMesh;
        turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::ShadowMesh)?;

        Ok(())
    }

    #[tell]
    fn read_result(&mut self, _: ReadResult, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Phase::Ready { shadow_texture, texture } = self.phase else {
            return Ok(());
        };
        if let Some(depth_tex) = shadow_texture {
            self.phase = Phase::CheckingDepthReadBack { texture };
            turn.to(path::<RenderRoot>(()))
                .ask(&ReadBack { of: Readable::Texture(depth_tex) }, &StepCtx::ReadBackDepth)?;
        } else {
            self.phase = Phase::Reading;
            turn.to(path::<RenderRoot>(())).ask(&ReadBack { of: Readable::Texture(texture) }, &StepCtx::ReadBack)?;
        }

        Ok(())
    }

    #[answer]
    fn meshed(&mut self, (answer, ctx): (Answered<Meshed>, StepCtx), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Meshed::Made(mesh)) = answer else {
            panic!("mesh creation failed for {ctx:?}: {answer:?}");
        };
        match (ctx, &self.phase) {
            (StepCtx::ShadowMesh, Phase::MakingShadowMesh) => {
                if matches!(self.scenario, Scenario::Depth16VertexOnlyDrawPass | Scenario::CrossFrameEndsDepth) {
                    let (vbytes, ibytes) = quad_bytes(-1.0, 1.0, -1.0, 1.0, 0.0);
                    let create = CreateMesh {
                        layout: pos3_layout(),
                        vertices: put_bytes(turn, vbytes),
                        indices: put_bytes(turn, ibytes),
                    };
                    self.phase = Phase::MakingFullscreenMesh { shadow_mesh: mesh };
                    turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::FullscreenMesh)?;
                } else {
                    self.ask_shadow_program(mesh, mesh, turn)?;
                }
            }
            (StepCtx::FullscreenMesh, &Phase::MakingFullscreenMesh { shadow_mesh }) => {
                self.ask_shadow_program(shadow_mesh, mesh, turn)?;
            }
            _ => panic!("unexpected mesh answer {ctx:?} in {:?}", self.phase),
        }

        Ok(())
    }

    #[answer]
    fn programmed(
        &mut self,
        (answer, ctx): (Answered<Programmed>, StepCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Programmed::Made(program)) = answer else {
            panic!("program creation failed for {ctx:?}: {answer:?}");
        };
        match (ctx, &self.phase) {
            (StepCtx::ShadowProgram, &Phase::MakingShadowProgram { shadow_mesh, full_mesh }) => {
                if self.scenario == Scenario::CrossFrameEndsDepth {
                    let create = CreateProgram {
                        wgsl: put_bytes(turn, CROSS_FRAME_LIT_WGSL.as_bytes().to_vec()),
                        vertex: text!("vs_lit"),
                        fragment: text!("fs_lit"),
                        layout: pos3_layout(),
                        instances: PerInstance::None,
                        bindings: vec![Binding::depth_texture(0, 0)],
                        reads: Vec::new(),
                        state: Fixed::uniform(Blend::Opaque, Depth::Off, Cull::None, Coverage::Off),
                        shape: Shape::flat(ColourFormat::Rgba8),
                    };
                    self.phase = Phase::MakingLitDrawProgram { shadow_mesh, full_mesh, shadow_program: program };
                    turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::LitDrawProgram)?;
                } else if self.scenario == Scenario::Depth16VertexOnlyDrawPass {
                    let create = CreateProgram {
                        wgsl: put_bytes(turn, LIT_DRAW_WGSL.as_bytes().to_vec()),
                        vertex: text!("vs_lit"),
                        fragment: text!("fs_lit"),
                        layout: pos3_layout(),
                        instances: PerInstance::None,
                        bindings: vec![Binding { group: 1, binding: 0, kind: BindingKind::ComparisonSampler }],
                        reads: vec![Read::Depth],
                        state: Fixed::uniform(Blend::Opaque, Depth::Off, Cull::None, Coverage::Off),
                        shape: Shape::flat(ColourFormat::Rgba8),
                    };
                    self.phase = Phase::MakingLitDrawProgram { shadow_mesh, full_mesh, shadow_program: program };
                    turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::LitDrawProgram)?;
                } else {
                    let create = CreateEffect {
                        wgsl: put_bytes(turn, LIT_EFFECT_WGSL.as_bytes().to_vec()),
                        fragment: text!("fs_lit"),
                        reads: vec![Read::Depth],
                        bindings: vec![Binding { group: 1, binding: 0, kind: BindingKind::ComparisonSampler }],
                        blend: Blend::Opaque,
                        shape: Shape::flat(ColourFormat::Rgba8),
                    };
                    self.phase = Phase::MakingLitEffect { shadow_mesh, shadow_program: program };
                    turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::LitEffect)?;
                }
            }
            (StepCtx::LitDrawProgram, &Phase::MakingLitDrawProgram { shadow_mesh, full_mesh, shadow_program }) => {
                let create = if self.scenario == Scenario::CrossFrameEndsDepth {
                    let ends = Ends::Depth {
                        size: Size { width: SHADOW_SIZE, height: SHADOW_SIZE },
                        format: DepthFormat::Depth32Float,
                    };
                    FrameBuilder::on(ends).finish(ShadowPass, OntoDepth(()))
                } else {
                    let mut builder = FrameBuilder::on(Ends::Texture {
                        size: Size { width: SHADOW_SIZE, height: SHADOW_SIZE },
                        format: TextureFormat::Rgba8,
                    });
                    let shadow = builder.depth(ShadowPass, Depth16, scale::Full, samples::One, ());
                    builder.finish(LitPass, Onto(depth::Off, (shadow,)))
                };
                let Ok(create) = create else {
                    panic!("shadow frame builds: {create:?}");
                };
                self.phase = Phase::MakingFrame { shadow_mesh, full_mesh, shadow_program, lit_program: program };
                turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::Frame)?;
            }
            _ => panic!("unexpected program answer {ctx:?} in {:?}", self.phase),
        }

        Ok(())
    }

    #[answer]
    fn effected(
        &mut self,
        (answer, ctx): (Answered<Effected>, StepCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Effected::Made(made)) = answer else {
            panic!("effect creation failed for {ctx:?}: {answer:?}");
        };
        let Phase::MakingLitEffect { shadow_mesh, shadow_program } = self.phase else {
            panic!("unexpected effect answer in {:?}", self.phase);
        };
        let sampler_bind =
            vec![Bind { group: 1, binding: 0, to: Resource::ComparisonSampler(ComparisonSampling::SHADOW_PCF) }];
        let mut builder = FrameBuilder::on(Ends::Texture {
            size: Size { width: SHADOW_SIZE, height: SHADOW_SIZE },
            format: TextureFormat::Rgba8,
        });
        let create = match self.scenario {
            Scenario::Depth16VertexOnlyEffect => {
                let Some(lit) = EffectId::<(Depth16,)>::of(&made) else {
                    panic!("EffectId::<(Depth16,)> matches Read::Depth");
                };
                let shadow = builder.depth(ShadowPass, Depth16, scale::Full, samples::One, ());
                builder.finish(LitPass, Effect::new(&lit, (shadow,)).bound(sampler_bind))
            }
            Scenario::Depth32AlphaDiscardEffect => {
                let Some(lit) = EffectId::<(Depth32,)>::of(&made) else {
                    panic!("EffectId::<(Depth32,)> matches Read::Depth");
                };
                let shadow = builder.depth(ShadowPass, Depth32, scale::Full, samples::One, ());
                builder.finish(LitPass, Effect::new(&lit, (shadow,)).bound(sampler_bind))
            }
            Scenario::Depth16VertexOnlyDrawPass | Scenario::CrossFrameEndsDepth => {
                panic!("draw pass scenario does not make an effect")
            }
        };
        let Ok(create) = create else {
            panic!("shadow frame builds: {create:?}");
        };
        self.phase =
            Phase::MakingFrame { shadow_mesh, full_mesh: shadow_mesh, shadow_program, lit_program: made.program() };
        turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::Frame)?;

        Ok(())
    }

    #[answer]
    fn framed(&mut self, (answer, ctx): (Answered<Framed>, StepCtx), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Framed::Texture { frame, texture }) = answer else {
            panic!("frame creation failed for {ctx:?}: {answer:?}");
        };
        match (ctx, &self.phase) {
            (StepCtx::Frame, &Phase::MakingFrame { shadow_mesh, full_mesh, shadow_program, lit_program })
                if self.scenario == Scenario::CrossFrameEndsDepth =>
            {
                let ends = Ends::Texture {
                    size: Size { width: SHADOW_SIZE, height: SHADOW_SIZE },
                    format: TextureFormat::Rgba8,
                };
                let Ok(create) = FrameBuilder::on(ends).finish(LitPass, Onto(depth::Off, ())) else {
                    panic!("lit frame builds");
                };
                self.phase = Phase::MakingLitFrame {
                    shadow_frame: frame,
                    shadow_texture: texture,
                    shadow_mesh,
                    full_mesh,
                    shadow_program,
                    lit_program,
                };
                turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::LitFrame)?;
            }
            (StepCtx::Frame, &Phase::MakingFrame { shadow_mesh, full_mesh, shadow_program, lit_program }) => {
                let place = Place {
                    mesh: shadow_mesh,
                    instances: Drawn::Count(1),
                    joins: vec![Join::to::<ShadowPass>(Frame::Texture(frame), shadow_program, Vec::new())],
                };
                self.phase = Phase::PlacingShadow {
                    frame,
                    lit_frame: frame,
                    shadow_texture: None,
                    texture,
                    full_mesh,
                    lit_program,
                };
                turn.to(path::<RenderRoot>(())).ask(&place, &StepCtx::PlaceShadow)?;
            }
            (
                StepCtx::LitFrame,
                &Phase::MakingLitFrame {
                    shadow_frame,
                    shadow_texture,
                    shadow_mesh,
                    full_mesh,
                    shadow_program,
                    lit_program,
                },
            ) => {
                let place = Place {
                    mesh: shadow_mesh,
                    instances: Drawn::Count(1),
                    joins: vec![Join::to::<ShadowPass>(Frame::Texture(shadow_frame), shadow_program, Vec::new())],
                };
                self.phase = Phase::PlacingShadow {
                    frame: shadow_frame,
                    lit_frame: frame,
                    shadow_texture: Some(shadow_texture),
                    texture,
                    full_mesh,
                    lit_program,
                };
                turn.to(path::<RenderRoot>(())).ask(&place, &StepCtx::PlaceShadow)?;
            }
            _ => panic!("unexpected frame answer {ctx:?} in {:?}", self.phase),
        }

        Ok(())
    }

    #[answer]
    fn placed(&mut self, (answer, ctx): (Answered<Placed>, StepCtx), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Placed::Made(placement)) = answer else {
            panic!("placement failed for {ctx:?}: {answer:?}");
        };
        match (ctx, &self.phase) {
            (
                StepCtx::PlaceShadow,
                &Phase::PlacingShadow { lit_frame, shadow_texture, texture, full_mesh, lit_program, .. },
            ) => {
                if self.scenario == Scenario::CrossFrameEndsDepth {
                    let Some(depth_tex) = shadow_texture else {
                        panic!("cross-frame depth texture missing");
                    };
                    let place_lit = Place {
                        mesh: full_mesh,
                        instances: Drawn::Count(1),
                        joins: vec![Join::to::<LitPass>(
                            Frame::Texture(lit_frame),
                            lit_program,
                            vec![Bind { group: 0, binding: 0, to: Resource::Texture(depth_tex) }],
                        )],
                    };
                    self.phase = Phase::PlacingLit { shadow_texture, texture, shadow_placement: placement };
                    turn.to(path::<RenderRoot>(())).ask(&place_lit, &StepCtx::PlaceLit)?;
                } else if self.scenario == Scenario::Depth16VertexOnlyDrawPass {
                    let place_lit = Place {
                        mesh: full_mesh,
                        instances: Drawn::Count(1),
                        joins: vec![Join::to::<LitPass>(
                            Frame::Texture(lit_frame),
                            lit_program,
                            vec![Bind {
                                group: 1,
                                binding: 0,
                                to: Resource::ComparisonSampler(ComparisonSampling::SHADOW_PCF),
                            }],
                        )],
                    };
                    self.phase = Phase::PlacingLit { shadow_texture: None, texture, shadow_placement: placement };
                    turn.to(path::<RenderRoot>(())).ask(&place_lit, &StepCtx::PlaceLit)?;
                } else {
                    self.phase = Phase::Ready { shadow_texture: None, texture };
                    let list = DrawList { entries: vec![Entry::Draw { placement, pointer: Pointer::Ignores }] };
                    turn.to(path::<RenderRoot>(())).send(&list)?;
                }
            }
            (StepCtx::PlaceLit, &Phase::PlacingLit { shadow_texture, texture, shadow_placement }) => {
                self.phase = Phase::Ready { shadow_texture, texture };
                let list = DrawList {
                    entries: vec![
                        Entry::Draw { placement: shadow_placement, pointer: Pointer::Ignores },
                        Entry::Draw { placement, pointer: Pointer::Ignores },
                    ],
                };
                turn.to(path::<RenderRoot>(())).send(&list)?;
            }
            _ => panic!("unexpected placement answer {ctx:?} in {:?}", self.phase),
        }

        Ok(())
    }

    #[answer]
    fn read_back(
        &mut self,
        (answer, ctx): (Answered<Pixels>, StepCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx == StepCtx::ReadBackDepth {
            assert!(
                matches!(answer, Answered::Yes(Pixels::Refused(ReadRefused::Format))),
                "ReadBack on a depth-end texture must refuse with Format, got {answer:?}"
            );
            let Phase::CheckingDepthReadBack { texture } = self.phase else {
                panic!("unexpected depth readback in {:?}", self.phase);
            };
            self.phase = Phase::Reading;
            turn.to(path::<RenderRoot>(())).ask(&ReadBack { of: Readable::Texture(texture) }, &StepCtx::ReadBack)?;
            return Ok(());
        }
        let Answered::Yes(Pixels::Read { width, height, format, pixels }) = answer else {
            panic!("ReadBack failed: {answer:?}");
        };
        assert_eq!((width, height, format), (SHADOW_SIZE, SHADOW_SIZE, TextureFormat::Rgba8));
        let bytes = turn.read(&pixels).to_vec();
        self.phase = Phase::Done { pixels: bytes };

        Ok(())
    }
}

impl ShadowDriver {
    fn ask_shadow_program(
        &mut self,
        shadow_mesh: MeshId,
        full_mesh: MeshId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (wgsl, fragment, depth_format, depth_state) = match self.scenario {
            Scenario::Depth16VertexOnlyEffect | Scenario::Depth16VertexOnlyDrawPass => (
                SHADOW_VERTEX_ONLY_WGSL,
                text!(""),
                DepthFormat::Depth16Unorm,
                Depth::TestWriteBiased(DepthBias::SHADOW),
            ),
            Scenario::Depth32AlphaDiscardEffect => {
                (SHADOW_ALPHA_DISCARD_WGSL, text!("fs_alpha_depth"), DepthFormat::Depth32Float, Depth::TestWrite)
            }
            Scenario::CrossFrameEndsDepth => {
                (SHADOW_VERTEX_ONLY_WGSL, text!(""), DepthFormat::Depth32Float, Depth::TestWrite)
            }
        };
        let create = CreateProgram {
            wgsl: put_bytes(turn, wgsl.as_bytes().to_vec()),
            vertex: text!("vs_shadow"),
            fragment,
            layout: pos3_layout(),
            instances: PerInstance::None,
            bindings: Vec::new(),
            reads: Vec::new(),
            state: Fixed::uniform(Blend::Opaque, depth_state, Cull::None, Coverage::Off),
            shape: Shape::depth_only(depth_format),
        };
        self.phase = Phase::MakingShadowProgram { shadow_mesh, full_mesh };
        turn.to(path::<RenderRoot>(())).ask(&create, &StepCtx::ShadowProgram)?;

        Ok(())
    }
}

fn pump_mappings(harness: &mut Harness<ShadowGpuDesk>) {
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

fn run_scenario(scenario: Scenario) -> Result<Option<Vec<u8>>, Unheard> {
    let program =
        ShadowGpuDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<ShadowDriver>();
    let mut harness = Harness::of(program)?;
    if harness.host().kept().skipped {
        return Ok(None);
    }
    let driver = harness.root::<ShadowDriver>();

    harness.tell(driver, &Start { scenario })?;
    harness.settle();

    harness.advance(Duration::from_millis(16));
    harness.settle();

    harness.tell(driver, &ReadResult)?;
    harness.settle();
    pump_mappings(&mut harness);

    let state = harness.state(driver)?;
    match &state.phase {
        Phase::Done { pixels } => Ok(Some(pixels.clone())),
        other => panic!("expected Phase::Done after ReadBack, got {other:?}"),
    }
}

fn pixel_at(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * SHADOW_SIZE + x) * 4) as usize;
    [pixels[idx], pixels[idx + 1], pixels[idx + 2], pixels[idx + 3]]
}

#[test]
fn depth_only_shadow_map_depth16_vertex_only_and_comparison_sampler_on_gpu() -> Result<(), Unheard> {
    // Catches broken zero-colour-target depth-only render passes, `Depth16Unorm` attachment/format mismatches,
    // polygon depth bias validation issues, or `sampler_comparison` / `textureSampleCompare` misbinding on real GPUs.
    let Some(pixels) = run_scenario(Scenario::Depth16VertexOnlyEffect)? else {
        return Ok(());
    };

    // Left interior (x=2, y=8): occluded at z=0.25, reference 0.5 <= 0.25 is false -> shadowed (0).
    assert_eq!(pixel_at(&pixels, 2, 8), [0, 0, 0, 255]);
    // Right interior (x=13, y=8): cleared to z=1.0, reference 0.5 <= 1.0 is true -> lit (255).
    assert_eq!(pixel_at(&pixels, 13, 8), [255, 255, 255, 255]);

    Ok(())
}

#[test]
fn depth_only_shadow_map_alpha_discard_fragment_stage_on_gpu() -> Result<(), Unheard> {
    // Catches depth-only pipelines with a fragment stage (`targets: &[]`) failing validation, skipping `discard`, or
    // wrongly injecting picking instrumentation into a depth-only fragment shader.
    let Some(pixels) = run_scenario(Scenario::Depth32AlphaDiscardEffect)? else {
        return Ok(());
    };

    // Top interior (x=8, y=2, uv.y < 0.5): kept by fragment shader -> writes z=0.25 -> shadowed (0).
    assert_eq!(pixel_at(&pixels, 8, 2), [0, 0, 0, 255]);
    // Bottom interior (x=8, y=13, uv.y > 0.5): discarded by fragment shader -> cleared z=1.0 -> lit (255).
    assert_eq!(pixel_at(&pixels, 8, 13), [255, 255, 255, 255]);

    Ok(())
}

#[test]
fn draw_pass_reads_depth16_shadow_map_with_comparison_sampler_on_gpu() -> Result<(), Unheard> {
    // Catches draw-pass pipelines failing to bind `Read::Depth` at group 0 alongside a `ComparisonSampler` at group 1
    // and the picking group after it when reading a preceding depth-only pass's `Depth16` target.
    let Some(pixels) = run_scenario(Scenario::Depth16VertexOnlyDrawPass)? else {
        return Ok(());
    };

    assert_eq!(pixel_at(&pixels, 2, 8), [0, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 13, 8), [255, 255, 255, 255]);

    Ok(())
}

#[test]
fn cross_frame_ends_depth_renders_and_samples_via_depth_texture_on_gpu() -> Result<(), Unheard> {
    // Catches `Ends::Depth` frames failing to write depth directly to `Target::End`, cross-frame topological ordering
    // missing `BindingKind::DepthTexture` dependencies, `textureLoad` on a depth-end `TextureId` misbinding, or
    // `ReadBack` failing to refuse depth textures with `ReadRefused::Format`.
    let Some(pixels) = run_scenario(Scenario::CrossFrameEndsDepth)? else {
        return Ok(());
    };

    // Left interior (x=2, y=8): occluded at z=0.25 -> shadowed (0).
    assert_eq!(pixel_at(&pixels, 2, 8), [0, 0, 0, 255]);
    // Right interior (x=13, y=8): cleared to z=1.0 -> lit (255).
    assert_eq!(pixel_at(&pixels, 13, 8), [255, 255, 255, 255]);

    Ok(())
}

//! 3D sampled and compute-storage textures (`CreateTexture3d`, `WriteTexture3d`, `BindingKind::Texture3d`,
//! `BindingKind::StorageTexture3d`): ownership/cleanup on the noop device and real-GPU upload, trilinear lookup,
//! live volume updates, and compute-write -> fragment-sample execution (ADR-0021, ADR-0026).

use super::lists::OTHER;
use super::*;
use crate::compute::{ComputeId, Computed, CreateCompute};
use crate::dispatch::{CreateDispatch, Dispatch, DispatchId, DispatchRan, Dispatched, Invocations, Runs};
use crate::draw_list::{DrawList, Entry};
use crate::effect::{CreateEffect, Effected};
use crate::frame::builder::FrameBuilder;
use crate::frame::{CreateFrame, Does, Ends, Frame, FrameId, Framed, PassSpec, Size, Target};
use crate::host::mapping::Mapping;
use crate::host::renderer::resources::uploaded_3d;
use crate::host::renderer::{Renderer, RendererConfig};
use crate::host::surface::Front;
use crate::host::test_gpu;
use crate::pass::{Compute, Pass};
use crate::placement::{Bind, Filter, Resource, Sampling, Wrap};
use crate::program::{Binding, BindingKind, Blend, StorageTexture3dFormat};
use crate::readback::{Pixels, ReadBack, Readable};
use crate::shape::{ColourFormat, Shape};
use crate::stats::FrameBudget;
use crate::texture::{CreateTexture3d, Texture3dId, TextureFormat, Textured3d, WriteTexture3d};
use aethereal_actor::{Answered, Fault, Render, Requests, Turn, actor, path};
use aethereal_data::{Plain, text};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Feed, Host, Unbuilt};
use aethereal_window::{Opening, Windows};
use core::any::Any;
use core::time::Duration;

const F16_ZERO: u16 = 0x0000;
const F16_ONE: u16 = 0x3c00;

/// Effect pass sampling the 3D volume into a 4x1 RGBA8 strip.
#[derive(Plain)]
#[kind(name = "aether.test.textures_3d.sample")]
struct SampleVolume;

impl Pass for SampleVolume {}

/// Fragment effect sampling four depth slices (`0.125`, `0.875`, `0.5`, `0.375`) along `x = 0..4`.
const SAMPLE_SLICES_WGSL: &str = "
@group(1) @binding(0) var vol: texture_3d<f32>;
@group(1) @binding(1) var samp: sampler;

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let col = u32(pos.x);
    var z = 0.125;
    if col == 1u {
        z = 0.875;
    } else if col == 2u {
        z = 0.5;
    } else if col == 3u {
        z = 0.375;
    }
    return textureSampleLevel(vol, samp, vec3<f32>(0.5, 0.5, z), 0.0);
}
";

/// Fragment effect sampling centers of all four slices (`0.125`, `0.375`, `0.625`, `0.875`) along `x = 0..4`.
const SAMPLE_COMPUTED_WGSL: &str = "
@group(1) @binding(0) var vol: texture_3d<f32>;
@group(1) @binding(1) var samp: sampler;

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let z = (floor(pos.x) + 0.5) / 4.0;
    return textureSampleLevel(vol, samp, vec3<f32>(0.5, 0.5, z), 0.0);
}
";

/// Compute shader filling every voxel of a 4x4x4 `rgba16float` 3D storage texture with a slice-dependent colour.
const WRITE_VOLUME_WGSL: &str = "
@group(0) @binding(0) var vol: texture_storage_3d<rgba16float, write>;

@compute @workgroup_size(4, 4, 4)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
    let slice = f32(id.z) / 3.0;
    let colour = vec4<f32>(slice, 1.0 - slice, 0.5, 1.0);
    textureStore(vol, vec3<i32>(id), colour);
}
";

/// Encodes a 4x4x4 `Rgba16Float` volume where every texel of depth slice `z` holds `slices[z]`.
fn encode_f16_slices(slices: [[u16; 4]; 4]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(4 * 4 * 4 * 8);
    for slice in slices {
        for _ in 0..(4 * 4) {
            for channel in slice {
                bytes.extend_from_slice(&channel.to_le_bytes());
            }
        }
    }

    bytes
}

desk!(
    struct VolumeGpuDesk(VolumeGpuKept);
);

#[derive(Default)]
struct VolumeGpuKept {
    skipped: bool,
    device: Option<wgpu::Device>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<VolumeGpuDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, VolumeGpuDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<VolumeGpuDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, VolumeGpuDesk, Self>) -> Result<(), Unbuilt> {
        let (device, queue, skipped) =
            if let Some((device, queue, _)) = test_gpu::primary("3D sampled and storage textures") {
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

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.textures_3d.config")]
struct DriverConfig;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.textures_3d.start_sampled")]
struct StartSampled;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.textures_3d.update_sampled")]
struct UpdateSampled;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.textures_3d.read_pixels")]
struct ReadPixels;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.textures_3d.start_compute")]
struct StartCompute;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.textures_3d.ctx")]
enum DriverCtx {
    Volume,
    Effect,
    Frame,
    ComputeProgram,
    ComputeFrame,
    Dispatch,
    Read,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.textures_3d.sampled_phase")]
enum SampledPhase {
    Idle,
    MakingVolume,
    MakingEffect { volume: Texture3dId },
    MakingFrame { volume: Texture3dId, effect: ProgramId },
    Ready { volume: Texture3dId, end: TextureId, reads: Vec<Vec<u8>> },
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.textures_3d.sampled_driver")]
struct SampledDriver {
    phase: SampledPhase,
}

impl Bootstrap<VolumeGpuDesk> for SampledDriver {
    const SECTION: &'static str = "sampled_driver";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, VolumeGpuDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), DriverConfig)?;

        Ok(())
    }
}

#[actor(depends(Renderer))]
impl SampledDriver {
    fn begin(_: DriverConfig, _turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { phase: SampledPhase::Idle })
    }

    #[tell]
    fn start(&mut self, _: StartSampled, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let slices = [
            [F16_ONE, F16_ZERO, F16_ZERO, F16_ONE],
            [F16_ZERO, F16_ONE, F16_ZERO, F16_ONE],
            [F16_ZERO, F16_ZERO, F16_ONE, F16_ONE],
            [F16_ONE, F16_ONE, F16_ZERO, F16_ONE],
        ];
        let Ok(pixels) = turn.put(encode_f16_slices(slices)) else {
            panic!("blob put");
        };
        let create = CreateTexture3d {
            width: 4,
            height: 4,
            depth: 4,
            format: TextureFormat::Rgba16Float,
            writable: false,
            pixels,
        };
        turn.to(path::<Renderer>(())).ask(&create, &DriverCtx::Volume)?;
        self.phase = SampledPhase::MakingVolume;

        Ok(())
    }

    #[tell]
    fn update(&mut self, _: UpdateSampled, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let SampledPhase::Ready { volume, .. } = self.phase else {
            return Ok(());
        };
        let slices = [
            [F16_ZERO, F16_ONE, F16_ONE, F16_ONE],
            [F16_ZERO, F16_ONE, F16_ZERO, F16_ONE],
            [F16_ZERO, F16_ZERO, F16_ONE, F16_ONE],
            [F16_ONE, F16_ZERO, F16_ONE, F16_ONE],
        ];
        let Ok(pixels) = turn.put(encode_f16_slices(slices)) else {
            panic!("blob put");
        };
        let write = WriteTexture3d { texture: volume, pixels };
        turn.to(path::<Renderer>(())).send(&write)?;

        Ok(())
    }

    #[tell]
    fn read(&mut self, _: ReadPixels, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let SampledPhase::Ready { end, .. } = self.phase else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).ask(&ReadBack { of: Readable::Texture(end) }, &DriverCtx::Read)?;

        Ok(())
    }

    #[answer]
    fn textured_3d(
        &mut self,
        (answered, _): (Answered<Textured3d>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Textured3d::Made(volume)) = answered else {
            return Ok(());
        };
        let Ok(wgsl) = turn.put(SAMPLE_SLICES_WGSL.as_bytes()) else {
            panic!("blob put");
        };
        let create = CreateEffect {
            wgsl,
            fragment: text!("shade"),
            reads: Vec::new(),
            bindings: vec![
                Binding { group: 1, binding: 0, kind: BindingKind::Texture3d },
                Binding { group: 1, binding: 1, kind: BindingKind::Sampler },
            ],
            blend: Blend::Opaque,
            shape: Shape::flat(ColourFormat::Rgba8),
        };
        turn.to(path::<Renderer>(())).ask(&create, &DriverCtx::Effect)?;
        self.phase = SampledPhase::MakingEffect { volume };

        Ok(())
    }

    #[answer]
    fn effected(
        &mut self,
        (answered, _): (Answered<Effected>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Effected::Made(made)) = answered else {
            return Ok(());
        };
        let SampledPhase::MakingEffect { volume } = self.phase else {
            return Ok(());
        };
        let sampling = Sampling { filter: Filter::Linear, wrap: Wrap::Clamp };
        let frame = CreateFrame {
            ends: Ends::Texture { size: Size { width: 4, height: 1 }, format: TextureFormat::Rgba8 },
            targets: Vec::new(),
            passes: vec![PassSpec::of::<SampleVolume>(Does::Effect {
                program: made.program(),
                reads: Vec::new(),
                into: Target::End,
                bindings: vec![
                    Bind { group: 1, binding: 0, to: Resource::Texture3d(volume) },
                    Bind { group: 1, binding: 1, to: Resource::Sampler(sampling) },
                ],
            })],
        };
        turn.to(path::<Renderer>(())).ask(&frame, &DriverCtx::Frame)?;
        self.phase = SampledPhase::MakingFrame { volume, effect: made.program() };

        Ok(())
    }

    #[answer]
    fn framed(
        &mut self,
        (answered, _): (Answered<Framed>, DriverCtx),
        _turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Framed::Texture { texture, .. }) = answered else {
            return Ok(());
        };
        let SampledPhase::MakingFrame { volume, .. } = self.phase else {
            return Ok(());
        };
        self.phase = SampledPhase::Ready { volume, end: texture, reads: Vec::new() };

        Ok(())
    }

    #[answer]
    fn read_back(
        &mut self,
        (answered, _): (Answered<Pixels>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Pixels::Read { pixels, .. }) = answered else {
            return Ok(());
        };
        let bytes = turn.read(&pixels).to_vec();
        if let SampledPhase::Ready { reads, .. } = &mut self.phase {
            reads.push(bytes);
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.textures_3d.compute_phase")]
enum ComputePhase {
    Idle,
    MakingVolume,
    MakingEffect { volume: Texture3dId },
    MakingReaderFrame { volume: Texture3dId },
    MakingComputeProgram { volume: Texture3dId, end: TextureId },
    MakingComputeFrame { volume: Texture3dId, end: TextureId, compute: ComputeId },
    MakingDispatch { volume: Texture3dId, end: TextureId, compute_frame: FrameId },
    Ready { end: TextureId, ran: Vec<DispatchId>, pixels: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.textures_3d.compute_driver")]
struct ComputeVolumeDriver {
    phase: ComputePhase,
}

impl Bootstrap<VolumeGpuDesk> for ComputeVolumeDriver {
    const SECTION: &'static str = "compute_driver";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, VolumeGpuDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), DriverConfig)?;

        Ok(())
    }
}

#[actor(depends(Renderer))]
impl ComputeVolumeDriver {
    fn begin(_: DriverConfig, _turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { phase: ComputePhase::Idle })
    }

    #[tell]
    fn start(&mut self, _: StartCompute, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(empty) = turn.put(Vec::new()) else {
            panic!("blob put");
        };
        let create = CreateTexture3d {
            width: 4,
            height: 4,
            depth: 4,
            format: TextureFormat::Rgba16Float,
            writable: true,
            pixels: empty,
        };
        turn.to(path::<Renderer>(())).ask(&create, &DriverCtx::Volume)?;
        self.phase = ComputePhase::MakingVolume;

        Ok(())
    }

    #[tell]
    fn read(&mut self, _: ReadPixels, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ComputePhase::Ready { end, .. } = self.phase else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).ask(&ReadBack { of: Readable::Texture(end) }, &DriverCtx::Read)?;

        Ok(())
    }

    #[tell]
    fn dispatch_ran(&mut self, ran: DispatchRan, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let DispatchRan::Ran(id) = ran {
            if let ComputePhase::Ready { ran: list, .. } = &mut self.phase {
                list.push(id);
            }
        }

        Ok(())
    }

    #[answer]
    fn textured_3d(
        &mut self,
        (answered, _): (Answered<Textured3d>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Textured3d::Made(volume)) = answered else {
            return Ok(());
        };
        let Ok(wgsl) = turn.put(SAMPLE_COMPUTED_WGSL.as_bytes()) else {
            panic!("blob put");
        };
        let create = CreateEffect {
            wgsl,
            fragment: text!("shade"),
            reads: Vec::new(),
            bindings: vec![
                Binding { group: 1, binding: 0, kind: BindingKind::Texture3d },
                Binding { group: 1, binding: 1, kind: BindingKind::Sampler },
            ],
            blend: Blend::Opaque,
            shape: Shape::flat(ColourFormat::Rgba8),
        };
        turn.to(path::<Renderer>(())).ask(&create, &DriverCtx::Effect)?;
        self.phase = ComputePhase::MakingEffect { volume };

        Ok(())
    }

    #[answer]
    fn effected(
        &mut self,
        (answered, _): (Answered<Effected>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Effected::Made(made)) = answered else {
            return Ok(());
        };
        let ComputePhase::MakingEffect { volume } = self.phase else {
            return Ok(());
        };
        let sampling = Sampling { filter: Filter::Nearest, wrap: Wrap::Clamp };
        // Reader frame is created BEFORE the compute writer frame to also verify cross-frame topological ordering.
        let frame = CreateFrame {
            ends: Ends::Texture { size: Size { width: 4, height: 1 }, format: TextureFormat::Rgba8 },
            targets: Vec::new(),
            passes: vec![PassSpec::of::<SampleVolume>(Does::Effect {
                program: made.program(),
                reads: Vec::new(),
                into: Target::End,
                bindings: vec![
                    Bind { group: 1, binding: 0, to: Resource::Texture3d(volume) },
                    Bind { group: 1, binding: 1, to: Resource::Sampler(sampling) },
                ],
            })],
        };
        turn.to(path::<Renderer>(())).ask(&frame, &DriverCtx::Frame)?;
        self.phase = ComputePhase::MakingReaderFrame { volume };

        Ok(())
    }

    #[answer]
    fn framed(
        &mut self,
        (answered, ctx): (Answered<Framed>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match (ctx, answered, &self.phase) {
            (
                DriverCtx::Frame,
                Answered::Yes(Framed::Texture { texture, .. }),
                ComputePhase::MakingReaderFrame { volume },
            ) => {
                let volume = *volume;
                let Ok(wgsl) = turn.put(WRITE_VOLUME_WGSL.as_bytes()) else {
                    panic!("blob put");
                };
                let create = CreateCompute {
                    wgsl,
                    entry: text!("fill"),
                    bindings: vec![Binding {
                        group: 0,
                        binding: 0,
                        kind: BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba16Float },
                    }],
                    reads: Vec::new(),
                };
                turn.to(path::<Renderer>(())).ask(&create, &DriverCtx::ComputeProgram)?;
                self.phase = ComputePhase::MakingComputeProgram { volume, end: texture };
            }
            (
                DriverCtx::ComputeFrame,
                Answered::Yes(Framed::Made(compute_frame)),
                ComputePhase::MakingComputeFrame { volume, end, compute },
            ) => {
                let (volume, end, compute) = (*volume, *end, *compute);
                let dispatch = CreateDispatch {
                    join: Dispatch::to::<Compute>(
                        Frame::Compute(compute_frame),
                        compute,
                        vec![Bind { group: 0, binding: 0, to: Resource::Texture3d(volume) }],
                    ),
                    size: Invocations::Workgroups([1, 1, 1]),
                    runs: Runs::Once,
                };
                turn.to(path::<Renderer>(())).ask(&dispatch, &DriverCtx::Dispatch)?;
                self.phase = ComputePhase::MakingDispatch { volume, end, compute_frame };
            }
            _ => {}
        }

        Ok(())
    }

    #[answer]
    fn computed(
        &mut self,
        (answered, _): (Answered<Computed>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Computed::Made(compute)) = answered else {
            return Ok(());
        };
        let ComputePhase::MakingComputeProgram { volume, end } = self.phase else {
            return Ok(());
        };
        let mut builder = FrameBuilder::compute_only();
        builder.compute(Compute, ());
        let Ok(create) = builder.finish_compute() else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).ask(&create, &DriverCtx::ComputeFrame)?;
        self.phase = ComputePhase::MakingComputeFrame { volume, end, compute };

        Ok(())
    }

    #[answer]
    fn dispatched(
        &mut self,
        (answered, _): (Answered<Dispatched>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Dispatched::Made(dispatch)) = answered else {
            return Ok(());
        };
        let ComputePhase::MakingDispatch { end, .. } = self.phase else {
            return Ok(());
        };
        let list = DrawList { entries: vec![Entry::Run(dispatch)] };
        turn.to(path::<Renderer>(())).send(&list)?;
        self.phase = ComputePhase::Ready { end, ran: Vec::new(), pixels: Vec::new() };

        Ok(())
    }

    #[answer]
    fn read_back(
        &mut self,
        (answered, _): (Answered<Pixels>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Pixels::Read { pixels, .. }) = answered else {
            return Ok(());
        };
        let bytes = turn.read(&pixels).to_vec();
        if let ComputePhase::Ready { pixels: kept, .. } = &mut self.phase {
            *kept = bytes;
        }

        Ok(())
    }
}

fn pump_mappings(harness: &mut Harness<VolumeGpuDesk>) {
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

fn assert_rgba_close(actual: &[u8], expected: [u8; 4], tolerance: u8, label: &str) {
    assert_eq!(actual.len(), 4, "{label}: expected 4 RGBA bytes");
    for (channel, (&got, want)) in actual.iter().zip(expected).enumerate() {
        let diff = got.abs_diff(want);
        assert!(diff <= tolerance, "{label} channel {channel}: got {got}, expected {want} (tol {tolerance})");
    }
}

#[test]
fn texture_3d_release_enforces_ownership_weighs_memory_and_cleans_up_on_actor_end() {
    // Catches `Release::Texture3d` allowing another actor to drop a volume, failing to account 3D volume bytes in
    // `FrameStats`, or leaking 3D textures when the owning actor ends.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept_for(&device, &[]);

    let first_id = kept.ids.next();
    let first = uploaded_3d((&device, &queue), (4, 4, 4), TextureFormat::Rgba16Float, true, &[]);
    kept.textures_3d.keep(first_id, MAKER, first);
    let stats = kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn);
    assert_eq!(stats.alive.textures, 1);
    assert_eq!(stats.memory.textures_bytes, 4 * 4 * 4 * 8);

    assert_eq!(kept.release(Release::Texture3d(Texture3dId::new(first_id)), OTHER), Owned::NotOwner);
    assert_eq!(kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn).alive.textures, 1);

    assert_eq!(kept.release(Release::Texture3d(Texture3dId::new(first_id)), MAKER), Owned::Mine(()));
    let stats = kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn);
    assert_eq!(stats.alive.textures, 0);
    assert_eq!(stats.memory.textures_bytes, 0);

    let second_id = kept.ids.next();
    let second = uploaded_3d((&device, &queue), (2, 2, 2), TextureFormat::Rgba8, false, &[0; 32]);
    kept.textures_3d.keep(second_id, MAKER, second);
    assert_eq!(kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn).alive.textures, 1);

    kept.ended(MAKER);
    let stats = kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn);
    assert_eq!(stats.alive.textures, 0);
    assert_eq!(stats.memory.textures_bytes, 0);
}

#[test]
fn on_a_gpu_sampled_3d_texture_upload_trilinear_lookup_and_write_update() -> Result<(), Unheard> {
    // Catches 3D texture row/slice upload stride bugs, `TextureDimension::D3` view binding bugs, trilinear Z
    // interpolation failures, or `WriteTexture3d` failing to update an already-bound 3D volume.
    let program =
        VolumeGpuDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<SampledDriver>();
    let mut harness = Harness::of(program)?;
    if harness.host().kept().skipped {
        return Ok(());
    }
    let driver = harness.root::<SampledDriver>();

    harness.tell(driver, &StartSampled)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    harness.tell(driver, &ReadPixels)?;
    harness.settle();
    pump_mappings(&mut harness);

    harness.tell(driver, &UpdateSampled)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    harness.tell(driver, &ReadPixels)?;
    harness.settle();
    pump_mappings(&mut harness);

    let state = harness.state(driver)?;
    let SampledPhase::Ready { reads, .. } = &state.phase else {
        panic!("driver did not reach Ready phase: {:?}", state.phase);
    };
    assert_eq!(reads.len(), 2, "expected initial and updated readbacks");

    let initial = &reads[0];
    assert_rgba_close(&initial[0..4], [255, 0, 0, 255], 1, "initial z=0.125 (slice 0 red)");
    assert_rgba_close(&initial[4..8], [255, 255, 0, 255], 1, "initial z=0.875 (slice 3 yellow)");
    assert_rgba_close(&initial[8..12], [0, 128, 128, 255], 2, "initial z=0.5 (trilinear mid slices 1 & 2)");
    assert_rgba_close(&initial[12..16], [0, 255, 0, 255], 1, "initial z=0.375 (slice 1 green)");

    let updated = &reads[1];
    assert_rgba_close(&updated[0..4], [0, 255, 255, 255], 1, "updated z=0.125 (slice 0 cyan)");
    assert_rgba_close(&updated[4..8], [255, 0, 255, 255], 1, "updated z=0.875 (slice 3 magenta)");

    Ok(())
}

#[test]
fn on_a_gpu_compute_write_storage_3d_texture_and_fragment_sample() -> Result<(), Unheard> {
    // Catches `STORAGE_BINDING` missing on writable 3D textures, `texture_storage_3d<rgba16float, write>` bind-group
    // mismatches, missing zero-init allocation, or offscreen frame ordering failing to schedule a compute volume
    // writer before an effect reader frame.
    let program = VolumeGpuDesk::program()
        .with_cycle::<(Render,)>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<ComputeVolumeDriver>();
    let mut harness = Harness::of(program)?;
    if harness.host().kept().skipped {
        return Ok(());
    }
    let driver = harness.root::<ComputeVolumeDriver>();

    harness.tell(driver, &StartCompute)?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();

    harness.tell(driver, &ReadPixels)?;
    harness.settle();
    pump_mappings(&mut harness);

    let state = harness.state(driver)?;
    let ComputePhase::Ready { ran, pixels, .. } = &state.phase else {
        panic!("compute driver did not reach Ready phase: {:?}", state.phase);
    };
    assert_eq!(ran.len(), 1, "compute volume writer dispatch ran once");
    assert_eq!(pixels.len(), 16, "4x1 RGBA8 readback");

    assert_rgba_close(&pixels[0..4], [0, 255, 128, 255], 2, "computed slice 0");
    assert_rgba_close(&pixels[4..8], [85, 170, 128, 255], 2, "computed slice 1");
    assert_rgba_close(&pixels[8..12], [170, 85, 128, 255], 2, "computed slice 2");
    assert_rgba_close(&pixels[12..16], [255, 0, 128, 255], 2, "computed slice 3");

    Ok(())
}

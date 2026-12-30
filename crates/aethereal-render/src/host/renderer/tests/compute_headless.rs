//! Compute-only frames (`Ends::Compute`) and ranged `ReadStorage`, verified on a zero-window headless `Renderer`
//! harness with both the noop device and a real GPU adapter (ADR-0025, ADR-0026).

use super::once::{counting, counts, run_once};
use super::runs::{dispatched, runs};
use super::*;
use crate::compute::{ComputeId, Computed, CreateCompute};
use crate::dispatch::{CreateDispatch, Dispatch, DispatchId, DispatchRan, Dispatched, Invocations, Runs, Unrun};
use crate::draw_list::{DrawList, Entry};
use crate::frame::builder::FrameBuilder;
use crate::frame::{
    Attachment, CreateFrame, Does, Ends, Frame, FrameId, Framed, PassSpec, SetFramePaused, Size, Target,
};
use crate::host::mapping::Mapping;
use crate::host::renderer::{Renderer, RendererConfig};
use crate::host::surface::Front;
use crate::host::test_gpu;
use crate::pass::{Compute, Main, Pass};
use crate::placement::{Bind, JoinRefused, Resource};
use crate::program::{Access, Binding, BindingKind};
use crate::readback::{ReadRefused, ReadStorage, StorageContents};
use crate::stats::{FrameBudget, FrameDrawing, FrameStats, SubscribeFrameStats};
use crate::storage::{CreateZeroedStorage, StorageId, Stored};
use crate::texture::TextureFormat;
use aethereal_actor::{Answered, Fault, Render, Requests, Turn, actor, path};
use aethereal_data::{Plain, text};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Feed, Host, Unbuilt};
use aethereal_window::{Opening, Windows};
use core::any::Any;
use core::time::Duration;

/// First compute pass in the two-pass headless pipeline: seeds every element of `field`.
#[derive(Plain)]
#[kind(name = "aether.test.compute_headless.seed")]
struct Seed;

impl Pass for Seed {}

/// Second compute pass in the two-pass headless pipeline: reduces `field[16..64]` into `field[0]`.
#[derive(Plain)]
#[kind(name = "aether.test.compute_headless.reduce")]
struct Reduce;

impl Pass for Reduce {}

/// Seeds `field[i] = i * 10 + 7` for `i in 0..arrayLength(&field)`.
const SEED_WGSL: &str = "
@group(0) @binding(0) var<storage, read_write> field: array<u32>;

@compute @workgroup_size(64)
fn seed(@builtin(global_invocation_id) at: vec3<u32>) {
    let idx = at.x;
    if idx < arrayLength(&field) {
        field[idx] = idx * 10u + 7u;
    }
}
";

/// Sums `field[16..64]` into `field[0]` and writes the count `48u` into `field[1]`.
const REDUCE_WGSL: &str = "
@group(0) @binding(0) var<storage, read_write> field: array<u32>;

@compute @workgroup_size(1)
fn reduce(@builtin(global_invocation_id) at: vec3<u32>) {
    if at.x == 0u {
        var total = 0u;
        for (var idx = 16u; idx < 64u; idx = idx + 1u) {
            total = total + field[idx];
        }
        field[0] = total;
        field[1] = 48u;
    }
}
";

/// Writes `0xCAFE_BABEu` to `field[0]` for verifying an `Ends::Texture` frame also runs with zero windows open.
const STAMP_WGSL: &str = "
@group(0) @binding(0) var<storage, read_write> field: array<u32>;

@compute @workgroup_size(1)
fn stamp(@builtin(global_invocation_id) at: vec3<u32>) {
    if at.x == 0u {
        field[0] = 0xCAFEBABEu;
    }
}
";

desk!(
    struct HeadlessGpuDesk(HeadlessGpuKept);
);

#[derive(Default)]
struct HeadlessGpuKept {
    skipped: bool,
    device: Option<wgpu::Device>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<HeadlessGpuDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessGpuDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<HeadlessGpuDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessGpuDesk, Self>) -> Result<(), Unbuilt> {
        let (device, queue, skipped) =
            if let Some((device, queue, _)) = test_gpu::primary("headless Ends::Compute and ranged ReadStorage") {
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

/// Request telling [`ComputeDriver`] to create a compute-only frame, a texture frame, and their `Runs::Once`
/// dispatches, then list them so the next `Render` cycle runs them with zero windows open.
#[derive(Plain)]
#[kind(name = "aether.test.compute_headless.start")]
struct Start;

/// Request asking [`ComputeDriver`] to issue whole, sliced, and invalid `ReadStorage` requests.
#[derive(Plain)]
#[kind(name = "aether.test.compute_headless.read_all")]
struct ReadAll;

/// Has [`ComputeDriver`] pause both its frames, or have them run again.
#[derive(Plain)]
#[kind(name = "aether.test.compute_headless.pause")]
struct Pause {
    is_paused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.compute_headless.ctx")]
enum DriverCtx {
    ComputeFrame,
    TextureFrame,
    SeedProgram,
    ReduceProgram,
    StampProgram,
    ComputeStorage,
    TextureStorage,
    SeedDispatch,
    ReduceDispatch,
    StampDispatch,
    ReadHeader,
    ReadSlice,
    ReadWhole,
    ReadTextureWhole,
    ReadEmpty,
    ReadMisalignedOffset,
    ReadMisalignedBytes,
    ReadOutOfBounds,
}

#[derive(Debug, Default, aethereal_data::Bound)]
#[kind(name = "aether.test.compute_headless.driver")]
struct ComputeDriver {
    compute_frame: Option<FrameId>,
    texture_frame: Option<FrameId>,
    seed_program: Option<ComputeId>,
    reduce_program: Option<ComputeId>,
    stamp_program: Option<ComputeId>,
    compute_storage: Option<StorageId>,
    texture_storage: Option<StorageId>,
    seed_dispatch: Option<DispatchId>,
    reduce_dispatch: Option<DispatchId>,
    stamp_dispatch: Option<DispatchId>,
    dispatched: bool,
    ran: Vec<DispatchId>,
    header_words: Option<Vec<u32>>,
    slice_words: Option<Vec<u32>>,
    whole_words: Option<Vec<u32>>,
    texture_first_word: Option<u32>,
    refused_ranges: u32,
}

impl Bootstrap<HeadlessGpuDesk> for ComputeDriver {
    const SECTION: &'static str = "compute_driver";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessGpuDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Start)?;

        Ok(())
    }
}

fn decode_u32s(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|chunk| u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])).collect()
}

#[actor(depends(Renderer))]
impl ComputeDriver {
    fn begin(_: Start) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn start(&mut self, _: Start, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut compute_builder = FrameBuilder::compute_only();
        compute_builder.compute(Seed, ());
        compute_builder.compute(Reduce, ());
        let Ok(compute_create) = compute_builder.finish_compute() else {
            panic!("compute-only frame builds");
        };
        let texture_create = CreateFrame {
            ends: Ends::Texture { size: Size { width: 4, height: 4 }, format: TextureFormat::Rgba8 },
            targets: Vec::new(),
            passes: vec![
                PassSpec::of::<Compute>(Does::Compute { reads: Vec::new() }),
                PassSpec::of::<Main>(Does::Draw {
                    into: vec![Attachment::clear(Target::End)],
                    depth: DepthUse::Off,
                    reads: Vec::new(),
                }),
            ],
        };
        let binding =
            vec![Binding { group: 0, binding: 0, kind: BindingKind::Storage { bytes: 4, access: Access::Write } }];
        let Ok(seed_wgsl) = turn.put(SEED_WGSL.as_bytes().to_vec()) else {
            panic!("seed wgsl stored");
        };
        let Ok(reduce_wgsl) = turn.put(REDUCE_WGSL.as_bytes().to_vec()) else {
            panic!("reduce wgsl stored");
        };
        let Ok(stamp_wgsl) = turn.put(STAMP_WGSL.as_bytes().to_vec()) else {
            panic!("stamp wgsl stored");
        };

        turn.to(path::<Renderer>(())).ask(&compute_create, &DriverCtx::ComputeFrame)?;
        turn.to(path::<Renderer>(())).ask(&texture_create, &DriverCtx::TextureFrame)?;
        turn.to(path::<Renderer>(())).ask(
            &CreateCompute { wgsl: seed_wgsl, entry: text!("seed"), bindings: binding.clone(), reads: Vec::new() },
            &DriverCtx::SeedProgram,
        )?;
        turn.to(path::<Renderer>(())).ask(
            &CreateCompute { wgsl: reduce_wgsl, entry: text!("reduce"), bindings: binding.clone(), reads: Vec::new() },
            &DriverCtx::ReduceProgram,
        )?;
        turn.to(path::<Renderer>(())).ask(
            &CreateCompute { wgsl: stamp_wgsl, entry: text!("stamp"), bindings: binding, reads: Vec::new() },
            &DriverCtx::StampProgram,
        )?;
        turn.to(path::<Renderer>(())).ask(&CreateZeroedStorage { bytes: 256 }, &DriverCtx::ComputeStorage)?;
        turn.to(path::<Renderer>(())).ask(&CreateZeroedStorage { bytes: 16 }, &DriverCtx::TextureStorage)?;

        Ok(())
    }

    fn maybe_dispatch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.dispatched {
            return Ok(());
        }
        let (
            Some(compute_frame),
            Some(texture_frame),
            Some(seed_program),
            Some(reduce_program),
            Some(stamp_program),
            Some(compute_storage),
            Some(texture_storage),
        ) = (
            self.compute_frame,
            self.texture_frame,
            self.seed_program,
            self.reduce_program,
            self.stamp_program,
            self.compute_storage,
            self.texture_storage,
        )
        else {
            return Ok(());
        };
        self.dispatched = true;

        let compute_binds = vec![Bind { group: 0, binding: 0, to: Resource::Storage(compute_storage) }];
        let texture_binds = vec![Bind { group: 0, binding: 0, to: Resource::Storage(texture_storage) }];
        turn.to(path::<Renderer>(())).ask(
            &CreateDispatch {
                join: Dispatch::to::<Seed>(Frame::Compute(compute_frame), seed_program, compute_binds.clone()),
                size: Invocations::PerElement(compute_storage),
                runs: Runs::Once,
            },
            &DriverCtx::SeedDispatch,
        )?;
        turn.to(path::<Renderer>(())).ask(
            &CreateDispatch {
                join: Dispatch::to::<Reduce>(Frame::Compute(compute_frame), reduce_program, compute_binds),
                size: Invocations::Workgroups([1, 1, 1]),
                runs: Runs::Once,
            },
            &DriverCtx::ReduceDispatch,
        )?;
        turn.to(path::<Renderer>(())).ask(
            &CreateDispatch {
                join: Dispatch::to::<Compute>(Frame::Texture(texture_frame), stamp_program, texture_binds),
                size: Invocations::Workgroups([1, 1, 1]),
                runs: Runs::Once,
            },
            &DriverCtx::StampDispatch,
        )?;

        Ok(())
    }

    fn maybe_list(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (Some(seed), Some(reduce), Some(stamp)) = (self.seed_dispatch, self.reduce_dispatch, self.stamp_dispatch)
        else {
            return Ok(());
        };
        turn.to(path::<Renderer>(()))
            .send(&DrawList { entries: vec![Entry::Run(seed), Entry::Run(reduce), Entry::Run(stamp)] })?;

        Ok(())
    }

    #[tell]
    fn read_all(&mut self, _: ReadAll, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(storage) = self.compute_storage else {
            return Ok(());
        };
        let Some(texture_storage) = self.texture_storage else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).ask(&ReadStorage::range(storage, 0, 16), &DriverCtx::ReadHeader)?;
        turn.to(path::<Renderer>(())).ask(&ReadStorage::range(storage, 64, 32), &DriverCtx::ReadSlice)?;
        turn.to(path::<Renderer>(())).ask(&ReadStorage::whole(storage), &DriverCtx::ReadWhole)?;
        turn.to(path::<Renderer>(())).ask(&ReadStorage::whole(texture_storage), &DriverCtx::ReadTextureWhole)?;
        turn.to(path::<Renderer>(())).ask(&ReadStorage::range(storage, 0, 0), &DriverCtx::ReadEmpty)?;
        turn.to(path::<Renderer>(())).ask(&ReadStorage::range(storage, 2, 4), &DriverCtx::ReadMisalignedOffset)?;
        turn.to(path::<Renderer>(())).ask(&ReadStorage::range(storage, 4, 6), &DriverCtx::ReadMisalignedBytes)?;
        turn.to(path::<Renderer>(())).ask(&ReadStorage::range(storage, 252, 8), &DriverCtx::ReadOutOfBounds)?;

        Ok(())
    }

    #[tell]
    fn pause(&mut self, pause: Pause, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for frame in [self.compute_frame, self.texture_frame].into_iter().flatten() {
            turn.to(path::<Renderer>(())).send(&SetFramePaused { frame, is_paused: pause.is_paused })?;
        }

        Ok(())
    }

    #[tell]
    fn dispatch_ran(&mut self, ran: DispatchRan) -> Result<(), Fault> {
        if let DispatchRan::Ran(id) = ran {
            self.ran.push(id);
        }

        Ok(())
    }

    #[answer]
    fn framed(
        &mut self,
        (answered, ctx): (Answered<Framed>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match (ctx, answered) {
            (DriverCtx::ComputeFrame, Answered::Yes(Framed::Made(frame))) => self.compute_frame = Some(frame),
            (DriverCtx::TextureFrame, Answered::Yes(Framed::Texture { frame, .. })) => self.texture_frame = Some(frame),
            _ => {}
        }
        self.maybe_dispatch(turn)
    }

    #[answer]
    fn computed(
        &mut self,
        (answered, ctx): (Answered<Computed>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(Computed::Made(id)) = answered {
            match ctx {
                DriverCtx::SeedProgram => self.seed_program = Some(id),
                DriverCtx::ReduceProgram => self.reduce_program = Some(id),
                DriverCtx::StampProgram => self.stamp_program = Some(id),
                _ => {}
            }
        }
        self.maybe_dispatch(turn)
    }

    #[answer]
    fn stored(
        &mut self,
        (answered, ctx): (Answered<Stored>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(Stored::Made(id)) = answered {
            match ctx {
                DriverCtx::ComputeStorage => self.compute_storage = Some(id),
                DriverCtx::TextureStorage => self.texture_storage = Some(id),
                _ => {}
            }
        }
        self.maybe_dispatch(turn)
    }

    #[answer]
    fn dispatched(
        &mut self,
        (answered, ctx): (Answered<Dispatched>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(Dispatched::Made(id)) = answered {
            match ctx {
                DriverCtx::SeedDispatch => self.seed_dispatch = Some(id),
                DriverCtx::ReduceDispatch => self.reduce_dispatch = Some(id),
                DriverCtx::StampDispatch => self.stamp_dispatch = Some(id),
                _ => {}
            }
        }
        self.maybe_list(turn)
    }

    #[answer]
    fn storage_read(
        &mut self,
        (answered, ctx): (Answered<StorageContents>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match (ctx, answered) {
            (DriverCtx::ReadHeader, Answered::Yes(StorageContents::Read { bytes })) => {
                self.header_words = Some(decode_u32s(turn.read(&bytes)));
            }
            (DriverCtx::ReadSlice, Answered::Yes(StorageContents::Read { bytes })) => {
                self.slice_words = Some(decode_u32s(turn.read(&bytes)));
            }
            (DriverCtx::ReadWhole, Answered::Yes(StorageContents::Read { bytes })) => {
                self.whole_words = Some(decode_u32s(turn.read(&bytes)));
            }
            (DriverCtx::ReadTextureWhole, Answered::Yes(StorageContents::Read { bytes })) => {
                self.texture_first_word = decode_u32s(turn.read(&bytes)).first().copied();
            }
            (
                DriverCtx::ReadEmpty
                | DriverCtx::ReadMisalignedOffset
                | DriverCtx::ReadMisalignedBytes
                | DriverCtx::ReadOutOfBounds,
                Answered::Yes(StorageContents::Refused(ReadRefused::Range)),
            ) => {
                self.refused_ranges += 1;
            }
            _ => {}
        }

        Ok(())
    }
}

fn pump_mappings(harness: &mut Harness<HeadlessGpuDesk>) {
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

#[test]
fn ends_compute_frame_allocates_zero_targets_and_notifies_unrun_on_release() {
    // Catches `Ends::Compute` allocating hidden target textures, rejecting `Frame::Compute` dispatches, or failing
    // to report `Unrun::Released` when the compute-only frame is released before running.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept_for(&device, &[]);
    let counting = counting(&gpu, &mut kept, MAKER);

    let mut builder = FrameBuilder::compute_only();
    builder.compute(Compute, ());
    let Ok(create) = builder.finish_compute() else {
        panic!("compute-only frame builds");
    };
    assert_eq!(frame::check(&create, &kept), Ok(()));
    let Ok(Framed::Made(frame)) = kept.frame(&device, create, MAKER) else {
        panic!("compute-only frame is made");
    };

    assert_eq!(kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn).memory.targets_bytes, 0);
    assert_eq!(kept.pass(Frame::Compute(frame), PassName::of::<Compute>()), Err(JoinRefused::Pass));

    let once = dispatched(&device, &mut kept, &run_once(counts(Frame::Compute(frame), counting)), MAKER);
    assert_eq!(kept.listed(runs(&[once]), MAKER), Ok(()));
    assert_eq!(kept.release(Release::Frame(frame), MAKER), Owned::Mine(()));
    assert_eq!(kept.unjoined(), vec![(once, Unrun::Released)]);
}

#[test]
fn on_a_gpu_headless_compute_and_texture_frames_run_once_and_read_storage_ranges_with_zero_windows()
-> Result<(), Unheard> {
    // Catches zero-window `Render` cycles skipping offscreen `Ends::Compute` or `Ends::Texture` frames, `Runs::Once`
    // failing to deliver `DispatchRan`, or ranged `ReadStorage` copying the wrong offset/length or accepting bad slices.
    let program = HeadlessGpuDesk::program()
        .with_cycle::<(Render,)>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<ComputeDriver>();
    let mut harness = Harness::of(program)?;
    if harness.host().kept().skipped {
        return Ok(());
    }
    let driver = harness.root::<ComputeDriver>();

    harness.tell(driver, &Start)?;
    harness.settle();

    // Advance one `Render` cycle with zero windows open: both `Ends::Compute` passes and the `Ends::Texture` pass run.
    harness.advance(Duration::from_millis(16));
    harness.settle();

    let state = harness.state(driver)?;
    assert_eq!(state.ran.len(), 3, "all three Runs::Once dispatches ran with zero windows open: {:?}", state.ran);

    harness.tell(driver, &ReadAll)?;
    harness.settle();
    pump_mappings(&mut harness);

    let state = harness.state(driver)?;
    let expected_sum: u32 = (16..64_u32).map(|idx| idx * 10 + 7).sum();
    let expected_header = vec![expected_sum, 48, 27, 37];
    let expected_slice: Vec<u32> = (16..24_u32).map(|idx| idx * 10 + 7).collect();
    let mut expected_whole: Vec<u32> = (0..64_u32).map(|idx| idx * 10 + 7).collect();
    expected_whole[0] = expected_sum;
    expected_whole[1] = 48;

    assert_eq!(state.header_words.as_deref(), Some(expected_header.as_slice()), "ranged header [0..16)");
    assert_eq!(state.slice_words.as_deref(), Some(expected_slice.as_slice()), "ranged middle slice [64..96)");
    assert_eq!(state.whole_words.as_deref(), Some(expected_whole.as_slice()), "whole buffer [0..256)");
    assert_eq!(state.texture_first_word, Some(0xCAFE_BABE), "Ends::Texture compute ran with zero windows open");
    assert_eq!(state.refused_ranges, 4, "all four invalid slices refused with ReadRefused::Range");

    Ok(())
}

#[test]
fn a_dispatch_waits_in_a_paused_frame_and_runs_as_it_goes_on() -> Result<(), Unheard> {
    // Catches a dispatch that runs in a paused frame, one that is lost there, and one that keeps the renderer drawing
    // every cycle for as long as it waits.
    let program = HeadlessGpuDesk::program()
        .with_cycle::<(Render,)>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<ComputeDriver>();
    let mut harness = Harness::of(program)?;
    let driver = harness.root::<ComputeDriver>();
    let renderer = harness.root::<Renderer>();
    harness.tell(driver, &Start)?;
    harness.settle();
    harness.tell(driver, &Pause { is_paused: true })?;
    harness.tell(renderer, &SubscribeFrameStats)?;
    harness.settle();

    let mut drawn = Vec::new();
    for _ in 0..3 {
        harness.advance(Duration::from_millis(16));
        harness.settle();
        drawn.push(harness.heard::<FrameStats>()?.drawn);
    }
    assert_eq!(drawn.last(), Some(&FrameDrawing::Undrawn), "nothing is left to do");
    assert_eq!(harness.state(driver)?.ran, []);

    harness.tell(driver, &Pause { is_paused: false })?;
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert_eq!(harness.state(driver)?.ran.len(), 3);

    Ok(())
}

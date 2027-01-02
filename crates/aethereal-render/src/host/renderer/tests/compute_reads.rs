//! A compute pass that reads its frame's targets (ADR-0026): on the device that draws nothing, a main frame replaced by
//! one whose pass reads others; and, where the machine has a GPU adapter, the depth an earlier `Render` left.

use super::lists::{FRAME_SIDE, main_list, placed_in_pass, quads_with_shape};
use super::runs::{dispatched, runs};
use super::*;
use crate::dispatch::{CreateDispatch, Dispatch, Invocations, Runs};
use crate::frame::CreateFrame;
use crate::frame::Framed;
use crate::frame::builder::{Float, FrameBuilder, Onto, depth, samples, scale};
use crate::harness::gpu;
use aethereal_data::text;

/// A compute program that keeps the depth it reads one pixel in from the target's top left.
const PROBED: &str = "
@group(0) @binding(0) var depth: texture_depth_2d;
@group(1) @binding(0) var<storage, read_write> probed: array<f32>;

@compute @workgroup_size(1)
fn probe() {
    probed[0] = textureLoad(depth, vec2(1u, 1u), 0);
}
";

/// A program that draws a quad's corners at the depth 0.5, tinted by its uniforms.
const HALFWAY: &str = "
@group(0) @binding(0) var<uniform> tint: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return tint;
}
";

/// A main frame of the window whose compute pass, [`Compute`], reads the depth the last cycle left before [`Main`] draws
/// into floats with that depth, and whose last pass draws onto the window.
fn culling() -> CreateFrame {
    let mut frame = FrameBuilder::on(Ends::Window(window()));
    let cull = frame.compute(Compute, ());
    let (_, depth) = frame.draw(Main, Float, scale::Full, samples::One, depth::Write, ());
    frame.reads_last(cull, (depth,));
    let Ok(create) = frame.finish(Composite, Onto(depth::Off, ())) else {
        panic!("the frame reads the depth a later pass writes, once");
    };

    create
}

/// [`culling`], its compute pass reading nothing.
fn unread() -> CreateFrame {
    let mut create = culling();
    create.passes[0].does = Does::Compute { reads: Vec::new() };

    create
}

/// Makes `create` the window's main frame in `kept`.
fn framed(device: &wgpu::Device, kept: &mut Kept, create: CreateFrame) {
    assert_eq!(frame::check(&create, &*kept), Ok(()));
    let made = kept.frame(device, create, MAKER);
    assert!(matches!(made, Ok(Framed::Made(_))), "the frame is refused: {made:?}");
}

/// The dispatch of [`PROBED`] in the main frame's compute pass, made and kept in `kept`, and the storage it writes.
fn probe(gpu: &Gpu, kept: &mut Kept) -> (u64, StorageId) {
    let create = CreateCompute {
        wgsl: blob(),
        entry: text!("probe"),
        bindings: vec![Binding {
            group: 1,
            binding: 0,
            kind: BindingKind::Storage { bytes: 4, access: Access::Write },
        }],
        reads: vec![Read::Depth],
    };
    let Ok(checked) = compute::check(&create, PROBED, &gpu.device().limits()) else {
        panic!("the probing program is checked");
    };
    let compute = kept.ids.next();
    kept.computes.keep(compute, MAKER, compute_pipeline(gpu.device(), &create, PROBED, checked));
    let storage = kept.ids.next();
    let buffer = upload(gpu, &[0xff; 4], STORAGE_USAGE);
    kept.storage.keep(storage, MAKER, Storage { buffer, size: 4 });

    let storage = StorageId { id: storage };
    let bindings = vec![Bind { group: 1, binding: 0, to: Resource::Storage(storage) }];
    let dispatch = CreateDispatch {
        join: Dispatch::to::<Compute>(Frame::Main(window()), ComputeId { id: compute }, bindings),
        size: Invocations::Workgroups([1, 1, 1]),
        runs: Runs::UntilReleased,
    };

    (dispatched(gpu.device(), kept, &dispatch, MAKER), storage)
}

#[test]
fn a_dispatch_does_not_run_in_a_main_frame_whose_pass_reads_other_targets_and_runs_again_once_one_reads_its_own() {
    // Catches a dispatch matched to its pass by name alone once the main frame is replaced: recorded with the depth it
    // reads unbound, which WebGPU refuses, taking the whole frame's commands with it.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue.clone());
    let mut kept = kept(&device);
    framed(&device, &mut kept, culling());
    let (probe, _) = probe(&gpu, &mut kept);
    assert_eq!(kept.listed(runs(&[probe]), MAKER), Ok(()));
    let unrun = vec![(probe, window(), PassName::of::<Compute>())];

    drawn_at(&device, &queue, &mut kept, (4, 4));
    assert_eq!(kept.unrun(), Vec::new());
    framed(&device, &mut kept, unread());
    drawn_at(&device, &queue, &mut kept, (4, 4));
    assert_eq!(kept.unrun(), unrun);
    framed(&device, &mut kept, culling());
    drawn_at(&device, &queue, &mut kept, (4, 4));
    assert_eq!(kept.unrun(), Vec::new());
}

/// The one float `storage` of `kept` holds, once the GPU has done all it was handed.
fn probed(gpu: &Gpu, kept: &Kept, storage: StorageId) -> f32 {
    let (device, queue) = (gpu.device(), gpu.queue());
    let Some(held) = kept.storage.get(storage.id) else {
        panic!("the storage is kept");
    };
    let readable = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(&held.buffer, 0, &readable, 0, 4);
    queue.submit([encoder.finish()]);
    readable.map_async(wgpu::MapMode::Read, .., |mapped| mapped.expect("the copy maps"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU finishes");
    let read = mapped_bytes(&readable, |bytes| bytes.first_chunk().copied().map(f32::from_le_bytes));
    let Some(Some(depth)) = read else {
        panic!("the copy is read");
    };

    depth
}

#[test]
fn on_a_gpu_a_compute_pass_before_the_draw_reads_the_depth_the_last_render_left_and_zero_when_none_has() {
    // Catches the depth cleared, thrown away, or bound stale between `Render`s: a compute pass that begins the frame
    // would read the clear's 1, or go on reading the targets of the size before once the window is resized, rather than
    // the 0.5 the quad left, and zero in targets no `Render` has drawn into; or a builder that binds it another target.
    let Some((device, queue, adapter)) = gpu::primary("to read the last frame's depth on") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue.clone());
    let mut kept = kept(&device);
    framed(&device, &mut kept, culling());
    let shape = Shape::with_depth(ColourFormat::Rgba16Float);
    let program = quads_with_shape(&gpu, &mut kept, HALFWAY, shape, Depth::TestWrite);
    let drawing = (MAKER, program, PassName::of::<Main>());
    let quad = placed_in_pass(&gpu, &mut kept, drawing, (-1.0, 1.0), [1.0; 4]);
    let (probe, storage) = probe(&gpu, &mut kept);
    let listed = runs(&[probe]).into_iter().chain(main_list(&[quad])).collect();
    assert_eq!(kept.listed(listed, MAKER), Ok(()));

    let side = (FRAME_SIDE, FRAME_SIDE);
    let read: Vec<f32> = [side, side, (8, 8), (8, 8)]
        .into_iter()
        .map(|size| {
            drawn_at(&device, &queue, &mut kept, size);
            probed(&gpu, &kept, storage)
        })
        .collect();

    assert_eq!(read, vec![0.0, 0.5, 0.0, 0.5], "on {adapter}");
}

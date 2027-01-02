//! Renderer-wide `ScratchPool` sharing, steady-state zero bind-group rebuilds, idle TTL expiry, idle byte-ceiling
//! LRU eviction, `TargetSize::Fixed` cross-viewport pooling, private `reads_last` pinning, and shared-slot ADR-0048
//! `ReadFrameTarget` preservation (ADR-0025, ADR-0048).

use super::super::scratch::{ScratchKey, ScratchPool};
use super::lists::{main_list, quads_with_shape};
use super::runs::{dispatched, runs};
use super::*;
use crate::dispatch::{CreateDispatch, Dispatch, Invocations, Runs};
use crate::effect::EffectId;
use crate::frame::builder::{Depth32, Effect, Float, FrameBuilder, Onto, depth, samples, scale};
use crate::frame::{Ends, Frame, FrameId, Framed, Size, TargetKind};
use crate::harness::gpu;
use crate::host::check::readback::{Copied, Order};
use crate::host::renderer::readback::{copy_region, copy_texture, mapped_bytes};
use crate::pass;
use crate::program::{Blend, Cull, Depth, Fixed, PerInstance};
use crate::readback::{ReadRefused, Region};
use crate::shape::{ColourFormat, Colours, DepthFormat, Samples, Shape};
use crate::stats::{FrameBudget, FrameDrawing};
use crate::texture::TextureFormat;
use aethereal_data::text;

pass!(
    struct Shadow = "aether.test.scratch.shadow";
    struct Fill = "aether.test.scratch.fill";
    struct PassThrough = "aether.test.scratch.passthrough";
    struct Finish = "aether.test.scratch.finish";
);

const PASSTHROUGH_WGSL: &str = "
@group(0) @binding(0) var src: texture_2d<f32>;

@fragment
fn shade(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(src, vec2<i32>(pixel.xy), 0);
}
";

const SOLID_FILL_WGSL: &str = "
@group(0) @binding(0) var<uniform> colour: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return colour;
}
";

const DEPTH_WRITE_WGSL: &str = "
@group(0) @binding(0) var<uniform> depth_value: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, depth_value.x, 1.0);
}
";

const READ_FIXED_SHADOW_WGSL: &str = "
@group(0) @binding(0) var shadow_depth: texture_depth_2d;

@fragment
fn shade() -> @location(0) vec4<f32> {
    let dims = textureDimensions(shadow_depth);
    let sample = textureLoad(shadow_depth, vec2<i32>(i32(dims.x / 2u), i32(dims.y / 2u)), 0);
    return vec4(sample, f32(dims.x) / 255.0, f32(dims.y) / 255.0, 1.0);
}
";

const PROBE_LAST_DEPTH_WGSL: &str = "
@group(0) @binding(0) var depth: texture_depth_2d;
@group(1) @binding(0) var<storage, read_write> probed: array<f32>;

@compute @workgroup_size(1)
fn probe() {
    probed[0] = textureLoad(depth, vec2(1u, 1u), 0);
}
";

const SOLID_DEPTH_WGSL: &str = "
@group(0) @binding(0) var<uniform> colour: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, colour.x, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return colour;
}
";

fn corner_layout() -> VertexLayout {
    VertexLayout { stride: 8, attributes: vec![Attribute { location: 0, offset: 0, format: VertexFormat::Float32x2 }] }
}

fn fullscreen_quad(gpu: &Gpu, kept: &mut Kept) -> MeshId {
    let corners: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let vertices: Vec<u8> = corners.into_iter().flatten().flat_map(f32::to_ne_bytes).collect();
    let indices: Vec<u8> = [0_u32, 1, 2, 0, 2, 3].into_iter().flat_map(u32::to_ne_bytes).collect();
    let layout = corner_layout();
    let counted = crate::host::check::mesh::check(&layout, &vertices, &indices, &gpu.device().limits())
        .expect("quad mesh checks");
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

fn keep_effect<R: crate::effect::Reads>(
    device: &wgpu::Device,
    kept: &mut Kept,
    colour: ColourFormat,
    wgsl: &str,
) -> EffectId<R> {
    let create = CreateEffect {
        wgsl: blob(),
        fragment: text!("shade"),
        reads: R::READS.to_vec(),
        bindings: Vec::new(),
        blend: Blend::Opaque,
        shape: Shape::flat(colour),
    };
    assert_eq!(effect::check(&create, wgsl, &device.limits()), Ok(()));
    let id = kept.ids.next();
    kept.programs.keep(id, MAKER, effect_pipeline(device, &create, wgsl));
    let made = crate::effect::MadeEffect { program: ProgramId { id }, reads: R::READS.to_vec() };

    EffectId::of(&made).expect("effect matches requested reads")
}

fn read_rgba8_texture(gpu: &Gpu, kept: &Kept, texture_id: TextureId) -> Vec<[u8; 4]> {
    let (device, queue) = (gpu.device(), gpu.queue());
    let texture = &kept.textures.get(texture_id.id).expect("texture exists").made;
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let reading = copy_texture(device, &mut encoder, texture, TextureFormat::Rgba8, Order::Kept);
    queue.submit([encoder.finish()]);
    let buffer = reading.buffer().clone();
    buffer.map_async(wgpu::MapMode::Read, .., |result| result.expect("texture readback maps"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU finishes readback");
    let copied = Copied::new(texture.width(), texture.height(), 4);
    let raw = mapped_bytes(&buffer, |bytes| copied.unpad(bytes, Order::Kept)).expect("mapped bytes");

    raw.chunks_exact(4).map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]]).collect()
}

fn read_storage_f32(gpu: &Gpu, kept: &Kept, storage: StorageId) -> f32 {
    let (device, queue) = (gpu.device(), gpu.queue());
    let held = kept.storage.get(storage.id).expect("storage exists");
    let readable = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(&held.buffer, 0, &readable, 0, 4);
    queue.submit([encoder.finish()]);
    readable.map_async(wgpu::MapMode::Read, .., |result| result.expect("storage readback maps"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU finishes storage readback");

    mapped_bytes(&readable, |bytes| bytes.first_chunk().copied().map(f32::from_le_bytes))
        .flatten()
        .expect("f32 readback")
}

fn run_headless_cycle(gpu: &Gpu, kept: &mut Kept) {
    let mut encoder = gpu.device().create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let mut tally = Tally::Off;
    kept.run_all(&mut encoder, (gpu.device(), gpu.queue()), &[], None, &mut tally);
    gpu.queue().submit([encoder.finish()]);
    gpu.device().poll(wgpu::PollType::wait_indefinitely()).expect("GPU finishes cycle");
}

#[test]
fn on_a_gpu_two_concurrent_frames_share_scratch_pool_render_distinct_pixels_zero_steady_rebuilds_and_expire_when_paused()
 {
    // Catches two concurrent offscreen frames duplicating transient scratch VRAM, corrupting each other's pixels,
    // rebuilding pass read bind groups on steady-state cycles, or retaining pooled VRAM after both frames pause.
    let Some((device, queue, _)) = gpu::primary("two concurrent frames share ScratchPool") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = Kept::new(&device, Vec::new(), vec![MAKER], Faces::lazy());
    kept.scratch.set_idle_cycles(2);

    let pass_through = keep_effect::<(Float,)>(&device, &mut kept, ColourFormat::Rgba16Float, PASSTHROUGH_WGSL);
    let finish_fx = keep_effect::<(Float,)>(&device, &mut kept, ColourFormat::Rgba8, PASSTHROUGH_WGSL);
    let fill_shape = Shape {
        colours: Colours::One(ColourFormat::Rgba16Float),
        samples: Samples::One,
        depth: DepthFormat::Depth32Float,
    };
    let fill_program = quads_with_shape(&gpu, &mut kept, SOLID_FILL_WGSL, fill_shape, Depth::TestWrite);

    let side = Size { width: 16, height: 16 };
    let build_frame = || {
        let mut builder = FrameBuilder::on(Ends::Texture { size: side, format: TextureFormat::Rgba8 });
        let (scene, _) = builder.draw(Fill, Float, scale::Full, samples::One, depth::Write, ());
        let copied = builder.effect(PassThrough, Effect::new(&pass_through, (scene,)), Float, scale::Full);
        builder.finish(Finish, Effect::new(&finish_fx, (copied,))).expect("offscreen frame builds")
    };

    let (frame_a, tex_a) = match kept.frame(&device, build_frame(), MAKER) {
        Ok(Framed::Texture { frame, texture }) => (frame, texture),
        other => panic!("frame A creation failed: {other:?}"),
    };
    let (frame_b, tex_b) = match kept.frame(&device, build_frame(), MAKER) {
        Ok(Framed::Texture { frame, texture }) => (frame, texture),
        other => panic!("frame B creation failed: {other:?}"),
    };

    // Before first render, ScratchPool holds 0 B (lazy allocation); only the 2 output textures count.
    let output_bytes = u64::from(side.width) * u64::from(side.height) * 4;
    assert_eq!(kept.scratch.resident_bytes(), 0);
    assert_eq!(kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn).memory.targets_bytes, output_bytes * 2,);

    let place_in = |kept: &mut Kept, frame: FrameId, rgba: [f32; 4]| {
        let mesh = fullscreen_quad(&gpu, kept);
        let bytes: Vec<u8> = rgba.into_iter().flat_map(f32::to_ne_bytes).collect();
        let uniforms = kept.ids.next();
        kept.uniforms.keep(
            uniforms,
            MAKER,
            Uniforms { buffer: upload(&gpu, &bytes, wgpu::BufferUsages::UNIFORM), size: 16 },
        );
        let place = Place {
            mesh,
            instances: Drawn::Count(1),
            joins: vec![Join {
                frame: Frame::Texture(frame),
                pass: PassName::of::<Fill>(),
                program: fill_program,
                bindings: vec![Bind { group: 0, binding: 0, to: Resource::Uniforms(UniformsId { id: uniforms }) }],
            }],
        };
        let placed = kept.placement(&device, &place).expect("placement builds");
        let id = kept.ids.next();
        kept.placements.keep(id, MAKER, placed);
        id
    };

    let red_placement = place_in(&mut kept, frame_a, [1.0, 0.0, 0.0, 1.0]);
    let blue_placement = place_in(&mut kept, frame_b, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(
        kept.listed(main_list(&[PlacementId { id: red_placement }, PlacementId { id: blue_placement }]), MAKER),
        Ok(()),
    );

    // Cycle 1: allocates 1x scratch set shared by both frames and renders distinct red/blue outputs.
    run_headless_cycle(&gpu, &mut kept);
    assert!(gpu.drain_errors().is_empty(), "zero GPU errors on shared ScratchPool cycle 1");

    let one_frame_scratch_bytes = u64::from(side.width) * u64::from(side.height) * (8 + 8 + 4);
    assert_eq!(kept.scratch.resident_bytes(), one_frame_scratch_bytes);
    assert_eq!(kept.scratch.resident_bytes_counted(), one_frame_scratch_bytes);
    assert_eq!(
        kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn).memory.targets_bytes,
        one_frame_scratch_bytes + output_bytes * 2,
        "2 concurrent frames share 1x ScratchPool VRAM plus 2 output textures",
    );

    let pixels_a = read_rgba8_texture(&gpu, &kept, tex_a);
    let pixels_b = read_rgba8_texture(&gpu, &kept, tex_b);
    assert_eq!(pixels_a[0], [255, 0, 0, 255], "frame A outputs red");
    assert_eq!(pixels_b[0], [0, 0, 255, 255], "frame B outputs blue");

    // Verify ADR-0048 ownership tracking: frame B ran second so its preserved target 2 is immediately copyable, while
    // frame A's target 2 was overwritten by frame B and falls back to inline capture (`texture == None`).
    let patch = Region { x: 0, y: 0, width: 1, height: 1 };
    let copy_a = kept.copyable(Frame::Texture(frame_a), 2, patch).expect("frame A target 2 copyable");
    let copy_b = kept.copyable(Frame::Texture(frame_b), 2, patch).expect("frame B target 2 copyable");
    assert!(copy_a.texture.is_none(), "frame A's shared slot was overwritten by frame B -> needs inline capture");
    assert!(copy_b.texture.is_some(), "frame B ran last on the shared slot -> immediately readable");

    let rebuilds_a_after_1 = kept.frames.get(frame_a.id).expect("frame A").read_group_rebuilds();
    let rebuilds_b_after_1 = kept.frames.get(frame_b.id).expect("frame B").read_group_rebuilds();
    assert_eq!(rebuilds_a_after_1, 2, "frame A built its 2 read groups once on cycle 1");
    assert_eq!(rebuilds_b_after_1, 2, "frame B built its 2 read groups once on cycle 1");

    // Steady-state cycles 2, 3, 4: ZERO bind-group rebuilds!
    for _ in 0..3 {
        run_headless_cycle(&gpu, &mut kept);
    }
    assert_eq!(
        kept.frames.get(frame_a.id).expect("frame A").read_group_rebuilds(),
        rebuilds_a_after_1,
        "steady-state frames must perform 0 bind-group rebuilds",
    );
    assert_eq!(
        kept.frames.get(frame_b.id).expect("frame B").read_group_rebuilds(),
        rebuilds_b_after_1,
        "steady-state frames must perform 0 bind-group rebuilds",
    );

    // Pause both frames and advance `idle_cycles` (2) idle sweeps -> ScratchPool drops to 0 B!
    assert_eq!(kept.frames.owned(frame_a.id, MAKER, |walk| walk.set_paused(true)), Owned::Mine(true));
    assert_eq!(kept.frames.owned(frame_b.id, MAKER, |walk| walk.set_paused(true)), Owned::Mine(true));
    assert!(!kept.scratch.advance_and_sweep(), "1 idle cycle (< 2) still keeps entries warm");
    assert_eq!(kept.scratch.resident_bytes(), one_frame_scratch_bytes);
    assert!(kept.scratch.advance_and_sweep(), "2 idle cycles (>= 2) evicts all paused scratch entries");
    assert_eq!(kept.scratch.resident_bytes(), 0);
    assert_eq!(kept.scratch.entry_count(), 0);
    assert_eq!(
        kept.frame_stats(0, FrameBudget::UNTOLD, FrameDrawing::Undrawn).memory.targets_bytes,
        output_bytes * 2,
        "after idle expiry, only the 2 frozen output textures remain resident",
    );
}

#[test]
fn scratch_pool_evicts_oldest_idle_entries_past_byte_ceiling_without_evicting_active_entries() {
    // Catches resize-drag VRAM accumulation exceeding `most_idle_bytes` or evicting entries actively borrowed during
    // the current cycle.
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut pool = ScratchPool::new(&device);
    pool.set_idle_cycles(60);
    // Each 16x16 Float target is 2048 B; cap idle bytes at 4096 B.
    pool.set_most_idle_bytes(4096);

    let owner = Frame::Texture(FrameId { id: 1 });
    let key = |side: u32| ScratchKey {
        size: Size { width: side, height: side },
        kind: TargetKind::Float,
        samples: Samples::One,
        transient: false,
    };

    // Simulate resize drag across 5 distinct sizes: 16, 17, 18, 19, 20.
    // 16x16 = 2048 B, 17x17 = 2312 B, 18x18 = 2592 B, 19x19 = 2888 B, 20x20 = 3200 B.
    let mut gens = Vec::new();
    for side in 16..=20 {
        pool.begin_cycle();
        let (_, generation) = pool.borrow(&device, key(side), owner);
        gens.push(generation);
        pool.sweep();
    }

    // Active entry (20x20 = 3200 B) must survive, plus newest idle entry (19x19 = 2888 B <= 4096 B);
    // 18x18 + 19x19 = 5480 B > 4096 B, so 16x16, 17x17, and 18x18 were evicted oldest-first.
    assert!(pool.view_by_generation(gens[4]).is_some(), "active 20x20 entry is never evicted");
    assert!(pool.view_by_generation(gens[3]).is_some(), "newest idle 19x19 entry fits within 4096 B idle cap");
    assert!(pool.view_by_generation(gens[0]).is_none(), "oldest 16x16 idle entry evicted");
    assert!(pool.view_by_generation(gens[1]).is_none(), "17x17 idle entry evicted");
    assert!(pool.view_by_generation(gens[2]).is_none(), "18x18 idle entry evicted");
    assert_eq!(pool.entry_count(), 2);
    assert_eq!(pool.resident_bytes(), 3200 + 2888);
    assert_eq!(pool.resident_bytes(), pool.resident_bytes_counted());

    // Even an active entry larger than `most_idle_bytes` is never evicted on its own cycle.
    pool.set_most_idle_bytes(1024);
    pool.begin_cycle();
    let (_, big_gen) = pool.borrow(&device, key(32), owner);
    pool.sweep();
    assert!(pool.view_by_generation(big_gen).is_some(), "active 32x32 entry (8192 B > 1024 B cap) is never evicted");
    assert_eq!(pool.entry_count(), 1, "all idle entries were evicted down to <= 1024 B");
}

#[test]
fn on_a_gpu_fixed_size_depth_target_pools_across_different_viewport_sizes_and_supports_readback() {
    // Catches `TargetSize::Fixed` resolving against the frame's end size instead of its fixed pixels, failing to pool
    // across frames of different viewport sizes, or `Region::for_target` clipping fixed targets to the viewport size.
    let Some((device, queue, _)) = gpu::primary("fixed-size depth pooled across viewports") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = Kept::new(&device, Vec::new(), vec![MAKER], Faces::lazy());

    let read_shadow_fx = keep_effect::<(Depth32,)>(&device, &mut kept, ColourFormat::Rgba8, READ_FIXED_SHADOW_WGSL);
    let depth_create = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!(""),
        layout: corner_layout(),
        instances: PerInstance::None,
        reads: Vec::new(),
        bindings: vec![Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }],
        shape: Shape::depth_only(DepthFormat::Depth32Float),
        state: Fixed::uniform(Blend::Opaque, Depth::TestWrite, Cull::None, Coverage::Off),
    };
    let checked = program::check(&depth_create, DEPTH_WRITE_WGSL, &device.limits()).expect("depth program checks");
    let depth_program = kept.ids.next();
    kept.programs.keep(depth_program, MAKER, pipeline(&gpu, &depth_create, &checked, kept.picker.layout()));

    let shadow_size = Size { width: 64, height: 48 };
    let build_frame = |viewport: Size| {
        let mut builder = FrameBuilder::on(Ends::Texture { size: viewport, format: TextureFormat::Rgba8 });
        let shadow = builder.depth(Shadow, Depth32, scale::Fixed(shadow_size), samples::One, ());
        builder.finish(Finish, Effect::new(&read_shadow_fx, (shadow,))).expect("fixed-shadow frame builds")
    };

    // Two frames with DIFFERENT viewport sizes (16x16 vs 24x12), both sharing ONE 64x48 fixed depth target.
    let (frame_a, tex_a) = match kept.frame(&device, build_frame(Size { width: 16, height: 16 }), MAKER) {
        Ok(Framed::Texture { frame, texture }) => (frame, texture),
        other => panic!("frame A failed: {other:?}"),
    };
    let (frame_b, tex_b) = match kept.frame(&device, build_frame(Size { width: 24, height: 12 }), MAKER) {
        Ok(Framed::Texture { frame, texture }) => (frame, texture),
        other => panic!("frame B failed: {other:?}"),
    };

    let place_depth = |kept: &mut Kept, frame: FrameId, depth_z: f32| {
        let mesh = fullscreen_quad(&gpu, kept);
        let bytes: Vec<u8> = [depth_z, 0.0, 0.0, 0.0].into_iter().flat_map(f32::to_ne_bytes).collect();
        let uniforms = kept.ids.next();
        kept.uniforms.keep(
            uniforms,
            MAKER,
            Uniforms { buffer: upload(&gpu, &bytes, wgpu::BufferUsages::UNIFORM), size: 16 },
        );
        let place = Place {
            mesh,
            instances: Drawn::Count(1),
            joins: vec![Join {
                frame: Frame::Texture(frame),
                pass: PassName::of::<Shadow>(),
                program: ProgramId { id: depth_program },
                bindings: vec![Bind { group: 0, binding: 0, to: Resource::Uniforms(UniformsId { id: uniforms }) }],
            }],
        };
        let placed = kept.placement(&device, &place).expect("depth placement builds");
        let id = kept.ids.next();
        kept.placements.keep(id, MAKER, placed);
        id
    };

    let p_a = place_depth(&mut kept, frame_a, 0.25);
    let p_b = place_depth(&mut kept, frame_b, 0.75);
    assert_eq!(kept.listed(main_list(&[PlacementId { id: p_a }, PlacementId { id: p_b }]), MAKER), Ok(()));

    run_headless_cycle(&gpu, &mut kept);
    assert!(gpu.drain_errors().is_empty(), "zero GPU errors with fixed-size depth target");

    // Only ONE 64x48 Depth32Float texture (12,288 B) is allocated across both viewports.
    let expected_shadow_bytes = u64::from(shadow_size.width) * u64::from(shadow_size.height) * 4;
    assert_eq!(kept.scratch.entry_count(), 1, "both differently-sized viewports share 1 fixed shadow map");
    assert_eq!(kept.scratch.resident_bytes(), expected_shadow_bytes);

    let px_a = read_rgba8_texture(&gpu, &kept, tex_a)[0];
    let px_b = read_rgba8_texture(&gpu, &kept, tex_b)[0];
    assert!((i16::from(px_a[0]) - 64).abs() <= 1, "frame A sampled depth 0.25 -> ~64, got {px_a:?}");
    assert_eq!((px_a[1], px_a[2]), (64, 48), "frame A saw fixed 64x48 textureDimensions");
    assert!((i16::from(px_b[0]) - 191).abs() <= 1, "frame B sampled depth 0.75 -> ~191, got {px_b:?}");
    assert_eq!((px_b[1], px_b[2]), (64, 48), "frame B saw fixed 64x48 textureDimensions");

    // ADR-0048 `Region::for_target` on a fixed target larger than the viewport (24x12) allows reading pixel (50, 40).
    let far_patch = Region { x: 50, y: 40, width: 1, height: 1 };
    let copyable = kept.copyable(Frame::Texture(frame_b), 0, far_patch).expect("fixed target allows (50, 40)");
    assert_eq!(copyable.region, far_patch);
    let texture = copyable.texture.expect("frame B owns the fixed shadow map after running last");
    let mut encoder = gpu.device().create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let reading = copy_region(gpu.device(), &mut encoder, &texture, copyable.region, copyable.kind);
    gpu.queue().submit([encoder.finish()]);
    let buffer = reading.buffer().clone();
    buffer.map_async(wgpu::MapMode::Read, .., |result| result.expect("depth readback maps"));
    gpu.device().poll(wgpu::PollType::wait_indefinitely()).expect("GPU finishes depth readback");
    let copied = Copied::new(shadow_size.width, shadow_size.height, 4);
    let cut = mapped_bytes(&buffer, |bytes| copied.cut(bytes, far_patch)).expect("cut bytes");
    let depth_read = f32::from_le_bytes([cut[0], cut[1], cut[2], cut[3]]);
    assert!((depth_read - 0.75).abs() < 1e-4, "read back 0.75 at (50, 40), got {depth_read}");

    let outside = Region { x: 64, y: 0, width: 1, height: 1 };
    assert_eq!(kept.copyable(Frame::Texture(frame_b), 0, outside).err(), Some(ReadRefused::Outside));
}

#[test]
fn on_a_gpu_reads_last_targets_remain_private_per_walk_and_never_clobber_across_frames() {
    // Catches `reads_last` cross-frame targets mistakenly entering `ScratchPool`, where a second frame at the same
    // resolution would overwrite the first frame's persisted previous-cycle depth.
    let Some((device, queue, _)) = gpu::primary("reads_last targets stay private per Walk") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = Kept::new(&device, Vec::new(), vec![MAKER], Faces::lazy());

    let compute_create = CreateCompute {
        wgsl: blob(),
        entry: text!("probe"),
        bindings: vec![Binding {
            group: 1,
            binding: 0,
            kind: BindingKind::Storage { bytes: 4, access: Access::Write },
        }],
        reads: vec![Read::Depth],
    };
    let checked = compute::check(&compute_create, PROBE_LAST_DEPTH_WGSL, &device.limits()).expect("compute checks");
    let compute_id = kept.ids.next();
    kept.computes.keep(compute_id, MAKER, compute_pipeline(&device, &compute_create, PROBE_LAST_DEPTH_WGSL, checked));

    let draw_shape = Shape::with_depth(ColourFormat::Rgba16Float);
    let draw_program = quads_with_shape(&gpu, &mut kept, SOLID_DEPTH_WGSL, draw_shape, Depth::TestWrite);

    let side = Size { width: 8, height: 8 };
    let build_frame = || {
        let mut builder = FrameBuilder::on(Ends::Texture { size: side, format: TextureFormat::Rgba8 });
        let cull = builder.compute(Compute, ());
        let (_, depth_target) = builder.draw(Main, Float, scale::Full, samples::One, depth::Write, ());
        builder.reads_last(cull, (depth_target,));
        builder.finish(Finish, Onto(depth::Off, ())).expect("reads_last frame builds")
    };

    let Ok(Framed::Texture { frame: frame_a, .. }) = kept.frame(&device, build_frame(), MAKER) else {
        panic!("frame A builds");
    };
    let Ok(Framed::Texture { frame: frame_b, .. }) = kept.frame(&device, build_frame(), MAKER) else {
        panic!("frame B builds");
    };

    let setup_frame = |kept: &mut Kept, frame: FrameId, depth_z: f32| {
        let storage_id = kept.ids.next();
        kept.storage.keep(storage_id, MAKER, Storage { buffer: upload(&gpu, &[0xff; 4], STORAGE_USAGE), size: 4 });
        let dispatch = CreateDispatch {
            join: Dispatch::to::<Compute>(
                Frame::Texture(frame),
                ComputeId { id: compute_id },
                vec![Bind { group: 1, binding: 0, to: Resource::Storage(StorageId { id: storage_id }) }],
            ),
            size: Invocations::Workgroups([1, 1, 1]),
            runs: Runs::UntilReleased,
        };
        let dispatch_id = dispatched(&device, kept, &dispatch, MAKER);
        let mesh = fullscreen_quad(&gpu, kept);
        let bytes: Vec<u8> = [depth_z, 0.0, 0.0, 1.0].into_iter().flat_map(f32::to_ne_bytes).collect();
        let uniforms = kept.ids.next();
        kept.uniforms.keep(
            uniforms,
            MAKER,
            Uniforms { buffer: upload(&gpu, &bytes, wgpu::BufferUsages::UNIFORM), size: 16 },
        );
        let place = Place {
            mesh,
            instances: Drawn::Count(1),
            joins: vec![Join {
                frame: Frame::Texture(frame),
                pass: PassName::of::<Main>(),
                program: draw_program,
                bindings: vec![Bind { group: 0, binding: 0, to: Resource::Uniforms(UniformsId { id: uniforms }) }],
            }],
        };
        let placed = kept.placement(&device, &place).expect("placement builds");
        let placement_id = kept.ids.next();
        kept.placements.keep(placement_id, MAKER, placed);
        (dispatch_id, PlacementId { id: placement_id }, StorageId { id: storage_id })
    };

    let (disp_a, place_a, store_a) = setup_frame(&mut kept, frame_a, 0.25);
    let (disp_b, place_b, store_b) = setup_frame(&mut kept, frame_b, 0.75);
    let entries = runs(&[disp_a, disp_b]).into_iter().chain(main_list(&[place_a, place_b])).collect();
    assert_eq!(kept.listed(entries, MAKER), Ok(()));

    // Pinned depth slots are privately owned by each Walk (8x8x4 = 256 B each).
    let depth_bytes = u64::from(side.width) * u64::from(side.height) * 4;
    assert_eq!(kept.frames.get(frame_a.id).expect("frame A").targets_bytes(), depth_bytes);
    assert_eq!(kept.frames.get(frame_b.id).expect("frame B").targets_bytes(), depth_bytes);

    // Cycle 1: both compute passes read 0.0 (initial), then Main writes 0.25 (A) and 0.75 (B).
    run_headless_cycle(&gpu, &mut kept);
    assert_eq!(read_storage_f32(&gpu, &kept, store_a), 0.0);
    assert_eq!(read_storage_f32(&gpu, &kept, store_b), 0.0);

    // Cycle 2: each frame reads ITS OWN previous depth (0.25 and 0.75), proving zero cross-frame clobbering.
    run_headless_cycle(&gpu, &mut kept);
    assert!((read_storage_f32(&gpu, &kept, store_a) - 0.25).abs() < 1e-4, "frame A kept its own 0.25 depth");
    assert!((read_storage_f32(&gpu, &kept, store_b) - 0.75).abs() < 1e-4, "frame B kept its own 0.75 depth");

    // Transient colour slot (8x8x8 = 512 B) IS pooled (1x across both frames).
    assert_eq!(kept.scratch.resident_bytes(), u64::from(side.width) * u64::from(side.height) * 8);
}

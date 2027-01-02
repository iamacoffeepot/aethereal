//! Real-GPU tests for multiple render targets (MRT), per-target blend/write masks (including WBOIT revealage),
//! depth pre-pass (`ColourWriteMask::None`) with `Depth::EQUAL`, and picking on MRT passes (ADR-0021, ADR-0025).

use super::lists::{FRAME_SIDE, drawn, frame_pixels, main_list};
use super::picked::{probed, reaches, window_frame};
use super::*;
use crate::effect::{EffectId, MadeEffect, Reads};
use crate::frame::builder::{Effect, Float, FrameBuilder, Rgba8, Zero, depth, samples, scale};
use crate::harness::gpu;
use crate::host::check::mesh;
use crate::program::{TargetState, TargetStates};
use crate::shape::{Colours, DepthFormat};

#[derive(Plain)]
#[kind(name = "aether.test.gbuffer")]
struct GBuffer;

impl Pass for GBuffer {}

#[derive(Plain)]
#[kind(name = "aether.test.background")]
struct Background;

impl Pass for Background {}

#[derive(Plain)]
#[kind(name = "aether.test.depth_prepass")]
struct DepthPrePass;

impl Pass for DepthPrePass {}

#[derive(Plain)]
#[kind(name = "aether.test.shade_equal")]
struct ShadeEqual;

impl Pass for ShadeEqual {}

#[derive(Plain)]
#[kind(name = "aether.test.wboit")]
struct Wboit;

impl Pass for Wboit {}

/// Draws a full-screen quad into 3 MRT targets: albedo (`Rgba16Float`), normal (`Rgba8`), and material (`Rgba8`).
const GBUFFER_WGSL: &str = "
struct GBufferOut {
    @location(0) albedo: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) material: vec4<f32>,
}

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade() -> GBufferOut {
    return GBufferOut(
        vec4(0.25, 0.5, 0.75, 1.0),
        vec4(0.5, 0.25, 1.0, 1.0),
        vec4(1.0, 0.75, 0.25, 1.0),
    );
}
";

/// Displays target 0 in column 0, target 1 in column 1, and target 2 in columns 2..4 so one readback checks every
/// channel of all three MRT targets.
const GBUFFER_SHOW: &str = "
@group(0) @binding(0) var albedo: texture_2d<f32>;
@group(0) @binding(1) var normal: texture_2d<f32>;
@group(0) @binding(2) var material: texture_2d<f32>;

@fragment
fn composite(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(pos.xy);
    if pixel.x == 0 {
        return textureLoad(albedo, pixel, 0);
    }
    if pixel.x == 1 {
        return textureLoad(normal, pixel, 0);
    }
    return textureLoad(material, pixel, 0);
}
";

/// Draws a quad at depth `params.w` with colour `vec4(params.rgb, 1.0)` (colour ignored when `ColourWriteMask::None`).
const DEPTH_QUAD_WGSL: &str = "
@group(0) @binding(0) var<uniform> params: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, params.w, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return vec4(params.rgb, 1.0);
}
";

/// Minimal depth-only fragment shader returning no colour locations (valid under `ColourWriteMask::None`).
const DEPTH_ONLY_WGSL: &str = "
@group(0) @binding(0) var<uniform> params: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, params.w, 1.0);
}

@fragment
fn shade() {}
";

/// Draws a quad writing two WBOIT targets: accumulation (`@location(0)`) and revealage (`@location(1)`).
const WBOIT_WGSL: &str = "
struct Layer {
    accum: vec4<f32>,
    reveal: vec4<f32>,
}

@group(0) @binding(0) var<uniform> layer: Layer;

struct WboitOut {
    @location(0) accum: vec4<f32>,
    @location(1) reveal: vec4<f32>,
}

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade() -> WboitOut {
    return WboitOut(layer.accum, layer.reveal);
}
";

/// Displays WBOIT target 0 (accum) on the left half and target 1 (reveal) on the right half.
const WBOIT_SHOW: &str = "
@group(0) @binding(0) var accum: texture_2d<f32>;
@group(0) @binding(1) var reveal: texture_2d<f32>;

@fragment
fn composite(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(pos.xy);
    if pixel.x < 2 {
        return textureLoad(accum, pixel, 0);
    }
    return textureLoad(reveal, pixel, 0);
}
";

/// Copies a single float target onto the window end.
const COPY_SINGLE: &str = "
@group(0) @binding(0) var colour: texture_2d<f32>;

@fragment
fn composite(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(colour, vec2<i32>(pos.xy), 0);
}
";

/// Vertex layout of one `vec2<f32>` corner at location 0.
fn corner_layout() -> VertexLayout {
    VertexLayout { stride: 8, attributes: vec![Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 }] }
}

/// Uploads a quad spanning clip-space `[x0..=x1] x [y0..=y1]`.
fn rect_mesh(gpu: &Gpu, kept: &mut Kept, (x0, x1): (f32, f32), (y0, y1): (f32, f32)) -> MeshId {
    let corners = [x0, y0, x1, y0, x1, y1, x0, y1];
    let vertices: Vec<u8> = corners.into_iter().flat_map(f32::to_ne_bytes).collect();
    let indices: Vec<u8> = [0_u32, 1, 2, 0, 2, 3].into_iter().flat_map(u32::to_ne_bytes).collect();
    let layout = corner_layout();
    let Ok(counted) = mesh::check(&layout, &vertices, &indices, &gpu.device().limits()) else {
        panic!("quad mesh is valid");
    };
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

/// Registers an effect on `kept` and returns its typed [`EffectId`].
fn keep_effect<R: Reads>(device: &wgpu::Device, kept: &mut Kept, wgsl: &str) -> EffectId<R> {
    let create = CreateEffect {
        wgsl: blob(),
        fragment: text!("composite"),
        reads: R::READS.to_vec(),
        bindings: Vec::new(),
        blend: Blend::Opaque,
        shape: Shape::flat(ColourFormat::Bgra8),
    };
    assert_eq!(effect::check(&create, wgsl, &device.limits()), Ok(()));
    let id = kept.ids.next();
    kept.programs.keep(id, MAKER, effect_pipeline(device, &create, wgsl));
    let made = MadeEffect { program: ProgramId { id }, reads: R::READS.to_vec() };
    let Some(typed) = EffectId::<R>::of(&made) else {
        panic!("effect reads match");
    };

    typed
}

/// Registers a draw program on `kept` after checking and adding the picking step.
fn keep_program(
    gpu: &Gpu,
    kept: &mut Kept,
    wgsl: &str,
    bindings: Vec<Binding>,
    state: Fixed,
    shape: Shape,
) -> ProgramId {
    let create = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!("shade"),
        layout: corner_layout(),
        instances: PerInstance::None,
        bindings,
        reads: Vec::new(),
        state,
        shape,
    };
    let Ok(picked) = program::check(&create, wgsl, &gpu.device().limits()) else {
        panic!("program check failed");
    };
    let id = kept.ids.next();
    let made = pipeline(gpu, &create, &picked, kept.picker.layout());
    kept.programs.keep(id, MAKER, made);

    ProgramId { id }
}

/// Uploads a uniform buffer of `values`.
fn keep_uniforms(gpu: &Gpu, kept: &mut Kept, values: &[f32]) -> UniformsId {
    let bytes: Vec<u8> = values.iter().copied().flat_map(f32::to_ne_bytes).collect();
    let size = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    let id = kept.ids.next();
    let buffer = upload(gpu, &bytes, wgpu::BufferUsages::UNIFORM);
    kept.uniforms.keep(id, MAKER, Uniforms { buffer, size });

    UniformsId { id }
}

/// Places `mesh` into pass `P` of the window's main frame with `program` and optional uniform buffer at group 0.
fn place_in<P: Pass>(
    gpu: &Gpu,
    kept: &mut Kept,
    mesh: MeshId,
    program: ProgramId,
    uniforms: Option<UniformsId>,
) -> PlacementId {
    let bindings = uniforms.map_or_else(Vec::new, |id| vec![Bind { group: 0, binding: 0, to: Resource::Uniforms(id) }]);
    let join = Join { frame: Frame::Main(window()), pass: PassName::of::<P>(), program, bindings };
    let place = Place { mesh, instances: Drawn::Count(1), joins: vec![join] };
    let Ok(placed) = kept.placement(gpu.device(), &place) else {
        panic!("placement accepted");
    };
    let id = kept.ids.next();
    kept.placements.keep(id, MAKER, placed);

    PlacementId { id }
}

/// Asserts each channel of `actual` is within `1` of `expected` (rounding tolerance for 8-bit unorm/half conversion).
fn assert_pixel_near(actual: [u8; 4], expected: [u8; 4], label: &str) {
    for channel in 0..4 {
        let diff = actual[channel].abs_diff(expected[channel]);
        assert!(diff <= 1, "{label}: expected {expected:?}, got {actual:?}");
    }
}

#[test]
fn on_a_gpu_three_target_mrt_gbuffer_writes_distinct_formats_reads_all_three_and_picks() {
    // Catches broken MRT colour attachment wiring, wrong format ordering between Shape and RenderPassDescriptor,
    // broken Rgba8 TargetKind allocation/sampling, or picking shader injection failing on struct MRT fragment outputs.
    let Some((device, queue, _)) = gpu::primary("3-target MRT G-buffer test") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);

    let show = keep_effect::<(Float, Float, Float)>(&device, &mut kept, GBUFFER_SHOW);
    let mut builder = FrameBuilder::on(Ends::Window(window()));
    let ((albedo, normal, material), _depth) =
        builder.draw_mrt(GBuffer, (Float, Rgba8, Rgba8), scale::Full, samples::One, depth::Write, ());
    let Ok(frame) = builder.finish(Composite, Effect::new(&show, (albedo, normal, material))) else {
        panic!("MRT frame builds cleanly");
    };
    assert_eq!(frame::check(&frame, &kept), Ok(()));
    assert!(matches!(kept.frame(&device, frame, MAKER), Ok(Framed::Made(_))));

    let gbuffer_shape = Shape::mrt(
        Colours::Three([ColourFormat::Rgba16Float, ColourFormat::Rgba8, ColourFormat::Rgba8]),
        DepthFormat::Depth32Float,
    );
    let state = Fixed::uniform(Blend::Opaque, Depth::TestWrite, Cull::None, Coverage::Off);
    let program = keep_program(&gpu, &mut kept, GBUFFER_WGSL, Vec::new(), state, gbuffer_shape);
    let mesh = rect_mesh(&gpu, &mut kept, (-1.0, 1.0), (-1.0, 1.0));
    let placement = place_in::<GBuffer>(&gpu, &mut kept, mesh, program, None);
    assert_eq!(kept.listed(vec![drawn(placement, reaches(1, true))], MAKER), Ok(()));

    let pixels = frame_pixels(&gpu, &mut kept);
    // Row 0: col 0 = albedo (0.25, 0.5, 0.75, 1.0), col 1 = normal (0.5, 0.25, 1.0, 1.0), col 2 = material (1.0, 0.75, 0.25, 1.0).
    assert_pixel_near(pixels[0], [64, 128, 191, 255], "albedo Rgba16Float");
    assert_pixel_near(pixels[1], [128, 64, 255, 255], "normal Rgba8");
    assert_pixel_near(pixels[2], [255, 191, 64, 255], "material Rgba8");

    // Verify picking injection on the MRT struct fragment shader records a hit at the window centre.
    let target = window_frame(&device);
    let stacks = probed(&gpu, &mut kept, &target, (1.5, 1.5, false));
    let buffer = &stacks.buffer;
    buffer.map_async(wgpu::MapMode::Read, .., |mapped| mapped.expect("stacks map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("GPU finishes");
    let Some(bytes) = mapped_bytes(buffer, <[u8]>::to_vec) else {
        panic!("stacks read");
    };
    let picked = stacks.picked(&bytes);
    assert_eq!(picked.1.pointer.len(), 1, "MRT pass should record the quad in the picking stack");
}

#[test]
fn on_a_gpu_depth_prepass_masks_colour_writes_and_depth_equal_shades_only_matching_depth() {
    // Catches ColourWriteMask::None leaking colour writes, Depth::EQUAL mapping to the wrong wgpu CompareFunction,
    // or a depth-only fragment shader (`fn shade() {}`) failing pipeline creation on a real GPU.
    let Some((device, queue, _)) = gpu::primary("depth pre-pass and Depth::EQUAL test") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);

    let copy = keep_effect::<(Float,)>(&device, &mut kept, COPY_SINGLE);
    let mut builder = FrameBuilder::on(Ends::Window(window()));
    let colour = builder.draw(Background, Float, scale::Full, samples::One, depth::Off, ());
    let (colour, pre_depth) = builder.draw_over(DepthPrePass, colour, depth::Write, ());
    let colour = builder.draw_over(ShadeEqual, colour, depth::Test(&pre_depth), ());
    let Ok(frame) = builder.finish(Composite, Effect::new(&copy, (colour,))) else {
        panic!("depth pre-pass frame builds cleanly");
    };
    assert_eq!(frame::check(&frame, &kept), Ok(()));
    assert!(matches!(kept.frame(&device, frame, MAKER), Ok(Framed::Made(_))));

    let u16_binding = vec![Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }];
    let bg_prog = keep_program(
        &gpu,
        &mut kept,
        DEPTH_QUAD_WGSL,
        u16_binding.clone(),
        Fixed::uniform(Blend::Opaque, Depth::Off, Cull::None, Coverage::Off),
        Shape::flat(ColourFormat::Rgba16Float),
    );
    let prepass_prog = keep_program(
        &gpu,
        &mut kept,
        DEPTH_ONLY_WGSL,
        u16_binding.clone(),
        Fixed::depth_prepass(Cull::None),
        Shape::with_depth(ColourFormat::Rgba16Float),
    );
    let equal_prog = keep_program(
        &gpu,
        &mut kept,
        DEPTH_QUAD_WGSL,
        u16_binding,
        Fixed::uniform(Blend::Opaque, Depth::EQUAL, Cull::None, Coverage::Off),
        Shape::with_depth(ColourFormat::Rgba16Float),
    );

    let full = rect_mesh(&gpu, &mut kept, (-1.0, 1.0), (-1.0, 1.0));
    let left_half = rect_mesh(&gpu, &mut kept, (-1.0, 0.0), (-1.0, 1.0));
    let top_left = rect_mesh(&gpu, &mut kept, (-1.0, 0.0), (0.0, 1.0));

    // Pass 0 (Background): fill entire frame with teal (0.2, 0.4, 0.6).
    let bg_u = keep_uniforms(&gpu, &mut kept, &[0.2, 0.4, 0.6, 0.5]);
    let bg = place_in::<Background>(&gpu, &mut kept, full, bg_prog, Some(bg_u));

    // Pass 1 (DepthPrePass, ColourWriteMask::None): far quad at z=0.75 across whole frame, near quad at z=0.25 on left.
    let far_u = keep_uniforms(&gpu, &mut kept, &[1.0, 0.0, 0.0, 0.75]);
    let near_u = keep_uniforms(&gpu, &mut kept, &[1.0, 0.0, 0.0, 0.25]);
    let pre_far = place_in::<DepthPrePass>(&gpu, &mut kept, full, prepass_prog, Some(far_u));
    let pre_near = place_in::<DepthPrePass>(&gpu, &mut kept, left_half, prepass_prog, Some(near_u));

    // Pass 2 (ShadeEqual, Depth::EQUAL):
    // - green at z=0.75 across whole frame -> only matches right half!
    // - magenta at z=0.5 across whole frame -> matches nothing!
    // - yellow at z=0.25 on top-left quarter -> only matches top-left quarter!
    let green_u = keep_uniforms(&gpu, &mut kept, &[0.0, 1.0, 0.0, 0.75]);
    let miss_u = keep_uniforms(&gpu, &mut kept, &[1.0, 0.0, 1.0, 0.5]);
    let yellow_u = keep_uniforms(&gpu, &mut kept, &[1.0, 1.0, 0.0, 0.25]);
    let shade_green = place_in::<ShadeEqual>(&gpu, &mut kept, full, equal_prog, Some(green_u));
    let shade_miss = place_in::<ShadeEqual>(&gpu, &mut kept, full, equal_prog, Some(miss_u));
    let shade_yellow = place_in::<ShadeEqual>(&gpu, &mut kept, top_left, equal_prog, Some(yellow_u));

    assert_eq!(kept.listed(main_list(&[bg, pre_far, pre_near, shade_green, shade_miss, shade_yellow]), MAKER), Ok(()));

    let pixels = frame_pixels(&gpu, &mut kept);
    let side = FRAME_SIDE as usize;
    // Top-left (0, 0): matched z=0.25 yellow.
    assert_pixel_near(pixels[0], [255, 255, 0, 255], "top-left z=0.25 yellow");
    // Bottom-left (0, 3): untouched Pass 0 background teal (proves pre-pass wrote no colour and z=0.75/0.5 failed Equal).
    assert_pixel_near(pixels[3 * side], [51, 102, 153, 255], "bottom-left untouched background");
    // Top-right (3, 0): matched z=0.75 green.
    assert_pixel_near(pixels[3], [0, 255, 0, 255], "top-right z=0.75 green");
    // Bottom-right (3, 3): matched z=0.75 green.
    assert_pixel_near(pixels[3 * side + 3], [0, 255, 0, 255], "bottom-right z=0.75 green");
}

#[test]
fn on_a_gpu_per_target_wboit_blend_computes_exact_additive_and_revealage_math() {
    // Catches per-target blend states being collapsed to a single blend state, Load::ClearZero failing to clear alpha
    // to 0, or Blend::Reveal using wrong colour/alpha blend factors.
    let Some((device, queue, _)) = gpu::primary("per-target WBOIT blend test") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);

    let show = keep_effect::<(Float, Float)>(&device, &mut kept, WBOIT_SHOW);
    let mut builder = FrameBuilder::on(Ends::Window(window()));
    let (accum, reveal) = builder.draw_mrt(Wboit, (Zero(Float), Float), scale::Full, samples::One, depth::Off, ());
    let Ok(frame) = builder.finish(Composite, Effect::new(&show, (accum, reveal))) else {
        panic!("WBOIT frame builds cleanly");
    };
    assert_eq!(frame::check(&frame, &kept), Ok(()));
    assert!(matches!(kept.frame(&device, frame, MAKER), Ok(Framed::Made(_))));

    let wboit_shape =
        Shape::mrt(Colours::Two([ColourFormat::Rgba16Float, ColourFormat::Rgba16Float]), DepthFormat::None);
    let state = Fixed {
        targets: TargetStates::Two([TargetState::ADDITIVE, TargetState::REVEAL]),
        depth: Depth::Off,
        cull: Cull::None,
        coverage: Coverage::Off,
    };
    let u32_binding = vec![Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 32 } }];
    let program = keep_program(&gpu, &mut kept, WBOIT_WGSL, u32_binding, state, wboit_shape);
    let full = rect_mesh(&gpu, &mut kept, (-1.0, 1.0), (-1.0, 1.0));

    // Layer 1: accum = (0.25, 0.0, 0.125, 0.5), reveal = (0.125, 0.25, 0.0, 0.5)
    // Layer 2: accum = (0.5, 0.25, 0.125, 0.25), reveal = (0.25, 0.5, 0.125, 0.25)
    // Expected target 0 (cleared 0,0,0,0, Additive One+One): (0.75, 0.25, 0.25, 0.75) -> [191, 64, 64, 191]
    // Expected target 1 (cleared 0,0,0,1, Reveal rgb=One+One a=Zero+OneMinusSrcAlpha):
    //   rgb = (0.375, 0.75, 0.125), a = 1.0 * (1 - 0.5) * (1 - 0.25) = 0.375 -> [96, 191, 32, 96]
    let u1 = keep_uniforms(&gpu, &mut kept, &[0.25, 0.0, 0.125, 0.5, 0.125, 0.25, 0.0, 0.5]);
    let u2 = keep_uniforms(&gpu, &mut kept, &[0.5, 0.25, 0.125, 0.25, 0.25, 0.5, 0.125, 0.25]);
    let p1 = place_in::<Wboit>(&gpu, &mut kept, full, program, Some(u1));
    let p2 = place_in::<Wboit>(&gpu, &mut kept, full, program, Some(u2));
    assert_eq!(kept.listed(main_list(&[p1, p2]), MAKER), Ok(()));

    let pixels = frame_pixels(&gpu, &mut kept);
    // Left half (x=0): target 0 (accum)
    assert_pixel_near(pixels[0], [191, 64, 64, 191], "WBOIT target 0 Additive (accum)");
    // Right half (x=2): target 1 (reveal)
    assert_pixel_near(pixels[2], [96, 191, 32, 96], "WBOIT target 1 Reveal (rgb additive, alpha product)");
}

//! What the renderer makes, made and drawn on a device that draws nothing but checks all it is handed, as WebGPU
//! does.

mod aliasing;
mod areas;
mod bundle;
mod cache;
mod compute_headless;
mod compute_reads;
mod gpu_desk;
mod idle;
mod keys;
pub(super) mod lists;
mod mrt;
mod once;
mod packed_vertices;
mod picked;
mod runs;
mod scratch;
mod shadow_depth;
mod shared_texture;
mod textures_3d;
mod told;
pub(super) mod unshown;

use super::frames::{Shown, end_texture};
use super::groups::Binds;
use super::picking::{Probing, Stacks};
use super::pipelines::{compute_pipeline, effect_pipeline, pipeline, upload, validated};
use super::readback::Named;
use super::walk::{End, Step};
use super::*;
use crate::compute::{ComputeId, CreateCompute};
use crate::dispatch::DispatchId;
use crate::effect::CreateEffect;
use crate::frame::CreateFrame;
use crate::frame::Framed;
use crate::host::asked::blob;
use crate::host::check::compute;
use crate::mesh::{Attribute, MeshId, VertexFormat};
use crate::placement::Place;
use crate::placement::PlacementId;
use crate::program::CreateProgram;
use crate::program::ProgramId;
use crate::texture::TextureId;
use crate::uniforms::UniformsId;

use crate::dispatch::{DispatchRefused, Unrun};
use crate::host::check::dispatch;

use crate::draw_list::Area;
use crate::host::check::draw_list::EntryRefused;

use crate::host::check::draw_list::{ListRefused, Listed, Picks};

use crate::effect::Read;
use crate::host::check::effect;

use crate::frame::{Attachment, DepthUse, Does, Ends, Frame, FrameRefused, Load, Size, Target};
use crate::host::check::frame;

use crate::frame::{PassSpec, Scale, TargetKind, TargetSpec};
use crate::host::check::mesh::Counted;
use crate::host::made::Owned;
use crate::mesh::VertexLayout;

use crate::host::check::placement::{self, Finds, Fits};
use crate::pass::PassName;
use crate::pass::{Compute, Interface, Main, Pass};
use crate::placement::Resource;
use crate::placement::{Bind, Drawn, Filter, Join, Sampling, Wrap};

use crate::host::check::program;
use crate::program::Fixed;
use crate::program::{Access, Binding, BindingKind, Blend, Coverage, Cull, Depth, PerInstance};

use crate::host::check::readback::Order;
use crate::host::check::stats::{self, Ran, Tally};
use crate::shape::Samples;
use crate::shape::{ColourFormat, Shape};
use crate::stats::FrameDrawing;

use crate::host::text::faces::tests::faces;
use crate::texture::TextureFormat;
use aethereal_data::{Budget, from_bytes};
use aethereal_data::{Plain, Str, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_window::{KeysEntry, KeysListed};

/// The actor that makes everything here.
pub(super) const MAKER: ActorId = ActorId::new(1);

/// An effect that samples the target it reads, smoothly, by the place across it the renderer's vertex stage writes.
const SMOOTHED: &str = "
@group(0) @binding(0) var glow: texture_2d<f32>;
@group(1) @binding(0) var smoothly: sampler;

@fragment
fn composite(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return textureSample(glow, smoothly, uv);
}
";

/// The pass the effect draws in.
#[derive(Plain)]
#[kind(name = "aether.test.composite")]
struct Composite;

impl Pass for Composite {}

/// The window opened `nth`, from `0`, as a host's window capability numbers it.
fn nth_window(nth: u64) -> WindowId {
    let Ok(window) = from_bytes(&nth.to_le_bytes(), &mut Budget::new(8)) else {
        panic!("a window's id is its number");
    };

    window
}

/// The window opened first.
pub(super) fn window() -> WindowId {
    nth_window(0)
}

/// The renderer's kept state, on `device`, before anything is asked of it, drawing into each of `windows`, each of
/// `Bgra8`, its root list [`MAKER`] then [`OTHER`](lists::OTHER).
fn kept_for(device: &wgpu::Device, windows: &[WindowId]) -> Kept {
    let format = ColourFormat::Bgra8;
    let windowed = windows
        .iter()
        .map(|window| {
            let ends = (End::Window(*window), Some(crate::host::check::frame::EndFormat::Colour(format)));
            let Ok(own) = Walk::new(device, CreateFrame::own(*window), ends, Size::PIXEL, effectless) else {
                panic!("the renderer's own frame is made");
            };
            let probing = Probing::new(device);
            let main = super::Main::Own;
            Windowed {
                window: *window,
                format,
                shown: Shown::Shown,
                own,
                main,
                last: Last::Undrawn,
                drawn_once: false,
                probing,
                keys: Vec::new(),
            }
        })
        .collect();

    Kept::new(device, windowed, vec![MAKER, lists::OTHER], faces())
}

/// The renderer's kept state, on `device`, before anything is asked of it, drawing into a window of `Bgra8`.
pub(super) fn kept(device: &wgpu::Device) -> Kept {
    kept_for(device, &[window()])
}

/// The window's main frame in `kept`.
fn main(kept: &Kept) -> &Walk {
    let Some(main) = kept.main(window()) else {
        panic!("the renderer draws to the window");
    };

    main
}

/// A texture of the window's format, drawn into as the window's surface would be, of the one pixel the renderer's own
/// frame is made at before the first frame's size, as the window's frame handed a `Render`.
fn surface(device: &wgpu::Device) -> [(WindowId, wgpu::TextureView); 1] {
    surface_of(device, 1, 1)
}

/// A texture of the window's format, drawn into as the window's surface would be, `width` by `height`, as the window's
/// frame handed a `Render`.
fn surface_of(device: &wgpu::Device, width: u32, height: u32) -> [(WindowId, wgpu::TextureView); 1] {
    let view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ColourFormat::Bgra8.wgpu(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());

    [(window(), view)]
}

#[test]
fn an_effect_binding_a_sampler_none_has_made_is_made_and_drawn() {
    // Catches an effect pass that only looks up the samplers it binds: the frame was refused as binding what is
    // missing unless a placement or a dispatch had made that same sampler first.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);

    let create = CreateEffect {
        wgsl: blob(),
        fragment: text!("composite"),
        reads: vec![Read::Float],
        bindings: vec![Binding { group: 1, binding: 0, kind: BindingKind::Sampler }],
        blend: Blend::Opaque,
        shape: Shape::flat(ColourFormat::Rgba8),
    };
    assert_eq!(effect::check(&create, SMOOTHED, &device.limits()), Ok(()));
    let program = kept.ids.next();
    kept.programs.keep(program, MAKER, effect_pipeline(&device, &create, SMOOTHED));

    let smooth = Sampling { filter: Filter::Linear, wrap: Wrap::Clamp };
    let glow = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::Texture(0))],
        depth: DepthUse::Off,
        reads: Vec::new(),
    });
    let composite = PassSpec::of::<Composite>(Does::Effect {
        program: ProgramId { id: program },
        reads: vec![Target::Texture(0)],
        into: Target::End,
        bindings: vec![Bind { group: 1, binding: 0, to: Resource::Sampler(smooth) }],
    });
    let frame = CreateFrame {
        ends: Ends::Texture { size: Size { width: 4, height: 4 }, format: TextureFormat::Rgba8 },
        targets: vec![TargetSpec {
            kind: TargetKind::Float,
            size: crate::frame::TargetSize::Scaled(Scale::Full),
            samples: Samples::One,
        }],
        passes: vec![glow, composite],
    };
    assert_eq!(frame::check(&frame, &kept), Ok(()));

    let framed = kept.frame(&device, frame, MAKER);
    assert!(matches!(framed, Ok(Framed::Texture { .. })), "the frame is refused: {framed:?}");

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    kept.run_all(&mut encoder, (&device, &queue), &surface(&device), None, &mut Tally::Off);
    queue.submit([encoder.finish()]);
}

/// Fits the window's main frame of `kept` to a surface `width` by `height`, as each `Render` does before it draws, and
/// draws it there.
fn drawn_at(device: &wgpu::Device, queue: &wgpu::Queue, kept: &mut Kept, (width, height): (u32, u32)) {
    kept.fit(device, window(), Size { width, height });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let windows = surface_of(device, width, height);
    kept.run_all(&mut encoder, (device, queue), &windows, None, &mut Tally::Off);
    queue.submit([encoder.finish()]);
}

#[test]
fn a_frame_that_ends_on_the_window_follows_its_surface_to_each_new_size() {
    // Catches a frame's targets left at the size they were made, or at the size the frame before it was fitted to,
    // when its window is drawn at another: its depth is then another size than the surface it is drawn with, which
    // WebGPU refuses, and the frame is not drawn.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    drawn_at(&device, &queue, &mut kept, (8, 6));

    let onto = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Write(Target::Texture(0)),
        reads: Vec::new(),
    });
    let frame = CreateFrame {
        ends: Ends::Window(window()),
        targets: vec![TargetSpec {
            kind: TargetKind::Depth,
            size: crate::frame::TargetSize::Scaled(Scale::Full),
            samples: Samples::One,
        }],
        passes: vec![onto],
    };
    assert_eq!(frame::check(&frame, &kept), Ok(()));
    let framed = kept.frame(&device, frame, MAKER);
    assert!(matches!(framed, Ok(Framed::Made(_))), "the frame is refused: {framed:?}");

    drawn_at(&device, &queue, &mut kept, (8, 6));
    drawn_at(&device, &queue, &mut kept, (5, 7));
}

#[test]
fn every_window_s_main_frame_ends_with_the_interface_pass_the_renderer_s_own_and_one_an_actor_made() {
    // Catches the interface pass added to the renderer's own main frame alone, so a program that writes its window's
    // main frame drops it, and with it what draws over the program; and one made with a depth, which a frame that
    // writes none could not test against.
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    let interface = |kept: &Kept| kept.pass(Frame::Main(window()), PassName::of::<Interface>());
    let flat = Ok(Fits { shape: Shape::flat(ColourFormat::Bgra8), reads: Vec::new() });
    assert_eq!(interface(&kept), flat);

    let onto = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Off,
        reads: Vec::new(),
    });
    let replacing = CreateFrame { ends: Ends::Window(window()), targets: Vec::new(), passes: vec![onto] };
    assert_eq!(frame::check(&replacing, &kept), Ok(()));
    assert!(matches!(kept.frame(&device, replacing, MAKER), Ok(Framed::Made(_))));
    assert_eq!(interface(&kept), flat);
}

/// An effect that reads no target and shades the place across its target by uniforms, as a sky does.
const SKY: &str = "
@group(1) @binding(0) var<uniform> horizon: vec4<f32>;

@fragment
fn sky(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return horizon * uv.y;
}
";

/// The pass the sky draws in.
#[derive(Plain)]
#[kind(name = "aether.test.sky")]
struct Sky;

impl Pass for Sky {}

#[test]
fn a_frame_begun_by_an_effect_that_reads_nothing_is_made_and_drawn_from_black() {
    // Catches an effect that reads nothing made without its empty group 0, its uniforms bound where its shader does
    // not look for them, which WebGPU refuses as the pipeline is made or the pass draws, and the first pass of a
    // frame begun from what its target held before rather than from black.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);

    let create = CreateEffect {
        wgsl: blob(),
        fragment: text!("sky"),
        reads: Vec::new(),
        bindings: vec![Binding { group: 1, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }],
        blend: Blend::Opaque,
        shape: Shape::flat(ColourFormat::Rgba8),
    };
    assert_eq!(effect::check(&create, SKY, &device.limits()), Ok(()));
    let program = kept.ids.next();
    kept.programs.keep(program, MAKER, effect_pipeline(&device, &create, SKY));
    let horizon = kept.ids.next();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });
    kept.uniforms.keep(horizon, MAKER, Uniforms { buffer, size: 16 });

    let sky = PassSpec::of::<Sky>(Does::Effect {
        program: ProgramId { id: program },
        reads: Vec::new(),
        into: Target::End,
        bindings: vec![Bind { group: 1, binding: 0, to: Resource::Uniforms(UniformsId { id: horizon }) }],
    });
    let frame = CreateFrame {
        ends: Ends::Texture { size: Size { width: 4, height: 4 }, format: TextureFormat::Rgba8 },
        targets: Vec::new(),
        passes: vec![sky],
    };
    assert_eq!(frame::check(&frame, &kept), Ok(()));

    let framed = kept.frame(&device, frame, MAKER);
    let Ok(Framed::Texture { frame, .. }) = framed else {
        panic!("the frame is refused: {framed:?}");
    };
    let Some(walk) = kept.frames.get(frame.id) else {
        panic!("the frame is kept");
    };
    let loads: Vec<Load> = walk
        .steps()
        .filter_map(|(_, step)| match step {
            Step::Effect { effect, .. } => Some(effect.load),
            Step::Draw { .. } | Step::Compute { .. } => None,
        })
        .collect();
    assert_eq!(loads, vec![Load::Clear]);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    kept.run_all(&mut encoder, (&device, &queue), &surface(&device), None, &mut Tally::Off);
    queue.submit([encoder.finish()]);
}

/// An effect that reads nothing and writes a glow past one, as a bloom kept between frames does.
const GLOW: &str = "
@fragment
fn glow(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(2.5, 2.5, 2.5, 1.0);
}
";

/// An effect that samples a texture another frame ends on, smoothly, and darkens it by a quarter.
const DARKENED: &str = "
@group(1) @binding(0) var glow: texture_2d<f32>;
@group(1) @binding(1) var smoothly: sampler;

@fragment
fn composite(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return textureSample(glow, smoothly, uv) / 4.0;
}
";

/// The effect `fragment` of `wgsl`, reading no target of its frame, binding `bindings`, made for `shape` and kept
/// in `kept`.
fn effect_of(
    device: &wgpu::Device,
    kept: &mut Kept,
    (wgsl, fragment): (&str, &'static str),
    bindings: Vec<Binding>,
    shape: Shape,
) -> ProgramId {
    let create = CreateEffect {
        wgsl: blob(),
        fragment: Str::from_static(fragment),
        reads: Vec::new(),
        bindings,
        blend: Blend::Opaque,
        shape,
    };
    assert_eq!(effect::check(&create, wgsl, &device.limits()), Ok(()));
    let program = kept.ids.next();
    kept.programs.keep(program, MAKER, effect_pipeline(device, &create, wgsl));

    ProgramId { id: program }
}

/// A frame onto a texture 4 by 4 of `format`, of the one effect pass `does`.
fn onto(format: TextureFormat, does: Does) -> CreateFrame {
    let pass = PassSpec::of::<Composite>(does);

    CreateFrame {
        ends: Ends::Texture { size: Size { width: 4, height: 4 }, format },
        targets: Vec::new(),
        passes: vec![pass],
    }
}

#[test]
fn a_frame_ending_in_floats_is_sampled_by_another_frame_s_effect_and_read_back_in_floats() {
    // Catches a texture end made in bytes whatever format it was asked in, which an effect made for floats is
    // refused to draw into as WebGPU draws it; its passes shaped as bytes, so a program made for them joins none
    // and one made for bytes is drawn into floats; and one kept under another format than it was made in, which is
    // read back as bytes it does not hold.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);

    let glow = effect_of(&device, &mut kept, (GLOW, "glow"), Vec::new(), Shape::flat(ColourFormat::Rgba16Float));
    let glow = Does::Effect { program: glow, reads: Vec::new(), into: Target::End, bindings: Vec::new() };
    let glowing = onto(TextureFormat::Rgba16Float, glow);
    assert_eq!(frame::check(&glowing, &kept), Ok(()));
    let framed = kept.frame(&device, glowing, MAKER);
    let Ok(Framed::Texture { frame, texture }) = framed else {
        panic!("the frame is refused: {framed:?}");
    };
    let shaped = kept.pass(Frame::Texture(frame), PassName::of::<Composite>()).map(|fits| fits.shape);
    assert_eq!(shaped, Ok(Shape::flat(ColourFormat::Rgba16Float)));

    let bindings = vec![
        Binding { group: 1, binding: 0, kind: BindingKind::Texture },
        Binding { group: 1, binding: 1, kind: BindingKind::Sampler },
    ];
    let darken = effect_of(&device, &mut kept, (DARKENED, "composite"), bindings, Shape::flat(ColourFormat::Rgba8));
    let smooth = Sampling { filter: Filter::Linear, wrap: Wrap::Clamp };
    let darken = Does::Effect {
        program: darken,
        reads: Vec::new(),
        into: Target::End,
        bindings: vec![
            Bind { group: 1, binding: 0, to: Resource::Texture(texture) },
            Bind { group: 1, binding: 1, to: Resource::Sampler(smooth) },
        ],
    };
    let darkened = onto(TextureFormat::Rgba8, darken);
    assert_eq!(frame::check(&darkened, &kept), Ok(()));
    let framed = kept.frame(&device, darkened, MAKER);
    assert!(matches!(framed, Ok(Framed::Texture { .. })), "the frame is refused: {framed:?}");

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    kept.run_all(&mut encoder, (&device, &queue), &surface(&device), None, &mut Tally::Off);
    let Some(glowed) = kept.textures.get(texture.id) else {
        panic!("the texture the frame ends on is kept");
    };
    let super::resources::TextureKind::Colour(glow_format) = glowed.kind else {
        panic!("expected colour texture");
    };
    let reading = copy_texture(&device, &mut encoder, &glowed.made, glow_format, Order::Kept);
    queue.submit([encoder.finish()]);

    let Reading::Pixels { copied, format, .. } = reading else {
        panic!("a texture is read back as pixels");
    };
    assert_eq!((format, copied.pixel), (TextureFormat::Rgba16Float, 8));
}

/// The views of textures the effects of `walk` bind, in order.
fn bound_views(walk: &Walk) -> Vec<wgpu::TextureView> {
    walk.steps()
        .filter_map(|(_, step)| match step {
            Step::Effect { effect, .. } => Some(&effect.groups.entries),
            Step::Draw { .. } | Step::Compute { .. } => None,
        })
        .flatten()
        .filter_map(|entry| match &entry.holds {
            Binds::Texture { view, .. } => Some(view.clone()),
            Binds::Buffer(_) | Binds::Texture3d(_) | Binds::Sampler(_) => None,
        })
        .collect()
}

#[test]
fn a_view_follows_its_window_under_one_id_and_the_frame_that_lays_it_out_binds_it_again() {
    // Catches a view left at the one pixel it was made at, or at its window's whole size, or made again at every
    // `Render` though its window kept its size; and the main frame's effect left binding the texture the view was
    // drawn into before its window was resized, which it would go on showing, stretched and stale.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);

    let glow = effect_of(&device, &mut kept, (GLOW, "glow"), Vec::new(), Shape::flat(ColourFormat::Rgba8));
    let glow = Does::Effect { program: glow, reads: Vec::new(), into: Target::End, bindings: Vec::new() };
    let follows =
        |window| Ends::Follows { window, width: Scale::Half, height: Scale::Full, format: TextureFormat::Rgba8 };
    let view =
        CreateFrame { ends: follows(window()), targets: Vec::new(), passes: vec![PassSpec::of::<Composite>(glow)] };
    let elsewhere = CreateFrame { ends: follows(nth_window(3)), ..view.clone() };
    assert_eq!(frame::check(&elsewhere, &kept), Err(FrameRefused::Window));
    assert_eq!(frame::check(&view, &kept), Ok(()));
    let framed = kept.frame(&device, view, MAKER);
    let Ok(Framed::Texture { texture, .. }) = framed else {
        panic!("the view is refused: {framed:?}");
    };

    let bindings = vec![
        Binding { group: 1, binding: 0, kind: BindingKind::Texture },
        Binding { group: 1, binding: 1, kind: BindingKind::Sampler },
    ];
    let lay = effect_of(&device, &mut kept, (DARKENED, "composite"), bindings, Shape::flat(ColourFormat::Bgra8));
    let smooth = Sampling { filter: Filter::Linear, wrap: Wrap::Clamp };
    let lay = Does::Effect {
        program: lay,
        reads: Vec::new(),
        into: Target::End,
        bindings: vec![
            Bind { group: 1, binding: 0, to: Resource::Texture(texture) },
            Bind { group: 1, binding: 1, to: Resource::Sampler(smooth) },
        ],
    };
    let main_frame =
        CreateFrame { ends: Ends::Window(window()), targets: Vec::new(), passes: vec![PassSpec::of::<Composite>(lay)] };
    assert_eq!(frame::check(&main_frame, &kept), Ok(()));
    let framed = kept.frame(&device, main_frame, MAKER);
    assert!(matches!(framed, Ok(Framed::Made(_))), "the main frame is refused: {framed:?}");

    let followed = |kept: &Kept| {
        let Some(made) = kept.textures.get(texture.id) else {
            panic!("the view's texture is kept under its id");
        };
        assert_eq!(bound_views(main(kept)), vec![made.view.clone()], "the main frame binds the view as it is now");
        (made.made.width(), made.made.height())
    };
    drawn_at(&device, &queue, &mut kept, (9, 6));
    assert_eq!(followed(&kept), (5, 6));
    drawn_at(&device, &queue, &mut kept, (40, 3));
    assert_eq!(followed(&kept), (20, 3));

    let fitted = bound_views(main(&kept));
    drawn_at(&device, &queue, &mut kept, (40, 3));
    assert_eq!(bound_views(main(&kept)), fitted, "a view drawn again at its size keeps its texture");
}

#[test]
fn pipeline_validation_errors_are_captured_by_error_scope_and_uncaptured_errors_queue_without_panicking() {
    // Catches a missed check panicking inside `create_*_pipeline` rather than refusing the request, and an uncaptured
    // GPU validation error panicking inside a turn instead of queueing for `Error` logging.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue);
    let kept = kept(&device);
    let bad_wgsl = "@vertex fn v() -> @builtin(position) vec4<f32> { return vec4(0.0); }                     @fragment fn f() -> @location(0) vec4<f32> { return vec4(1.0); }";
    let bad_program = CreateProgram {
        wgsl: blob(),
        vertex: text!("v"),
        fragment: text!("f"),
        layout: VertexLayout { stride: device.limits().max_vertex_buffer_array_stride + 4, attributes: Vec::new() },
        instances: PerInstance::None,
        bindings: Vec::new(),
        reads: Vec::new(),
        state: Fixed::uniform(Blend::Opaque, Depth::Off, Cull::None, Coverage::Off),
        shape: Shape::flat(ColourFormat::Bgra8),
    };

    let scoped = validated(gpu.device(), || pipeline(&gpu, &bad_program, bad_wgsl, kept.picker.layout()));
    assert!(scoped.is_err(), "error scope should catch the bad stride as an error");
    assert!(gpu.drain_errors().is_empty(), "a scoped validation error must not leak to the uncaptured handler");

    let _ = pipeline(&gpu, &bad_program, bad_wgsl, kept.picker.layout());
    let uncaptured = gpu.drain_errors();
    assert!(!uncaptured.is_empty(), "an uncaptured validation error should queue instead of panicking");
    assert!(gpu.drain_errors().is_empty(), "draining clears queued errors");
}

#[test]
fn a_compute_program_binds_as_many_storage_buffers_as_the_adapter_offers() {
    // Catches the count of storage buffers asked for alone: wgpu holds a stage's buffers of every kind to a count of
    // its own, 28 by default, so a program the renderer's check lets through is refused as its pipeline is made.
    let offered = 32;
    let adapter = wgpu::Limits {
        max_storage_buffers_per_shader_stage: offered,
        max_buffers_and_acceleration_structures_per_shader_stage: offered,
        ..wgpu::Limits::default()
    };
    let (device, _) =
        wgpu::Device::noop(&wgpu::DeviceDescriptor { required_limits: Gpu::limits(&adapter), ..Default::default() });

    let wgsl = "@compute @workgroup_size(1) fn idle() {}";
    let listed = (0..offered).map(|binding| Binding {
        group: 0,
        binding,
        kind: BindingKind::Storage { bytes: 4, access: Access::Write },
    });
    let create = CreateCompute { wgsl: blob(), entry: text!("idle"), bindings: listed.collect(), reads: Vec::new() };

    let checked = match compute::check(&create, wgsl, &device.limits()) {
        Ok(checked) => checked,
        Err(why) => panic!("the check refuses what the adapter offers: {why:?}"),
    };
    let made = validated(&device, || compute_pipeline(&device, &create, wgsl, checked));
    assert!(made.is_ok(), "wgpu refuses what the check let through: {:?}", made.err());
}

/// An effect that reads a target of floats at the pixel it shades, as a downsample of one of another size would not.
const LOADED: &str = "
@group(0) @binding(0) var scene: texture_2d<f32>;

@fragment
fn composite(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(scene, vec2<i32>(at.xy), 0);
}
";

/// The pass that downsamples the scene into a quarter-size target.
#[derive(Plain)]
#[kind(name = "aether.test.downsample")]
struct Downsample;

impl Pass for Downsample {}

/// The sides of each target of the window's main frame of `kept`, in order.
fn sides(kept: &Kept, targets: u32) -> Vec<(u32, u32)> {
    (0..targets)
        .map(|at| main(kept).target_in_pool(at, &kept.scratch).drawn().texture())
        .map(|texture| (texture.width(), texture.height()))
        .collect()
}

#[test]
fn a_frame_of_half_and_quarter_size_targets_is_drawn_at_each_size_its_window_is_drawn_at() {
    // Catches a target made at the end's size whatever its scale, or at the scale's size rounded down, and one made
    // again at the end's size when the window is resized; and a draw into a half-size target whose depth is of
    // another size, or an effect over a quarter-size target drawn at the end's size, which WebGPU refuses; and the
    // targets made again at every `Render`, though the window kept its size.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);

    let reading = |kept: &mut Kept, shape| {
        let create = CreateEffect {
            wgsl: blob(),
            fragment: text!("composite"),
            reads: vec![Read::Float],
            bindings: Vec::new(),
            blend: Blend::Opaque,
            shape,
        };
        assert_eq!(effect::check(&create, LOADED, &device.limits()), Ok(()));
        let program = kept.ids.next();
        kept.programs.keep(program, MAKER, effect_pipeline(&device, &create, LOADED));
        ProgramId { id: program }
    };
    let downsample = reading(&mut kept, Shape::flat(ColourFormat::Rgba16Float));
    let composite = reading(&mut kept, Shape::flat(ColourFormat::Bgra8));

    let scene = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::Texture(0))],
        depth: DepthUse::Write(Target::Texture(1)),
        reads: Vec::new(),
    });
    let downsampled = PassSpec::of::<Downsample>(Does::Effect {
        program: downsample,
        reads: vec![Target::Texture(0)],
        into: Target::Texture(2),
        bindings: Vec::new(),
    });
    let composited = PassSpec::of::<Composite>(Does::Effect {
        program: composite,
        reads: vec![Target::Texture(2)],
        into: Target::End,
        bindings: Vec::new(),
    });
    let frame = CreateFrame {
        ends: Ends::Window(window()),
        targets: vec![
            TargetSpec {
                kind: TargetKind::Float,
                size: crate::frame::TargetSize::Scaled(Scale::Half),
                samples: Samples::One,
            },
            TargetSpec {
                kind: TargetKind::Depth,
                size: crate::frame::TargetSize::Scaled(Scale::Half),
                samples: Samples::One,
            },
            TargetSpec {
                kind: TargetKind::Float,
                size: crate::frame::TargetSize::Scaled(Scale::Quarter),
                samples: Samples::One,
            },
        ],
        passes: vec![scene, downsampled, composited],
    };
    assert_eq!(frame::check(&frame, &kept), Ok(()));
    let framed = kept.frame(&device, frame, MAKER);
    assert!(matches!(framed, Ok(Framed::Made(_))), "the frame is refused: {framed:?}");

    drawn_at(&device, &queue, &mut kept, (9, 6));
    assert_eq!(sides(&kept, 3), vec![(5, 3), (5, 3), (3, 2)]);
    drawn_at(&device, &queue, &mut kept, (40, 3));
    assert_eq!(sides(&kept, 3), vec![(20, 2), (20, 2), (10, 1)]);

    let fitted = main(&kept).target_in_pool(2, &kept.scratch).drawn().clone();
    drawn_at(&device, &queue, &mut kept, (40, 3));
    assert_eq!(
        main(&kept).target_in_pool(2, &kept.scratch).drawn(),
        &fitted,
        "a frame drawn again at its size keeps its targets"
    );
}

#[test]
fn a_frame_that_ends_on_one_window_is_that_windows_main_frame_alone_and_drawn_only_into_its_frame() {
    // Catches a frame made for one window put in place of another's main frame, or of every window's, with its maker
    // made their owner; and a `Render` that runs the main frame of a window it was handed no frame for, which counts
    // passes no timestamp is written for and draws into no surface.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let (first, second) = (nth_window(0), nth_window(1));
    let mut kept = kept_for(&device, &[first, second]);

    let onto = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Off,
        reads: Vec::new(),
    });
    let frame = CreateFrame { ends: Ends::Window(second), targets: Vec::new(), passes: vec![onto] };
    assert_eq!(frame::check(&frame, &kept), Ok(()));
    let framed = kept.frame(&device, frame, MAKER);
    assert!(matches!(framed, Ok(Framed::Made(_))), "the frame is refused: {framed:?}");

    assert_eq!((kept.owner(first), kept.owner(second)), (None, Some(MAKER)));
    let computes = |window| kept.main(window).is_some_and(|main| main.computes(PassName::of::<Compute>()).is_some());
    assert!(computes(first), "the first window's main frame is still the renderer's own");
    assert!(!computes(second), "the second window's main frame is the one made for it");

    let [(_, view)] = surface(&device);
    let handed = [(second, view)];
    assert_eq!(kept.passes(&handed), 2, "only the second window's main frame runs, its pass and the interface");
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    kept.run_all(&mut encoder, (&device, &queue), &handed, None, &mut Tally::Off);
    queue.submit([encoder.finish()]);
}

#[test]
fn a_window_closed_drops_the_main_frame_made_for_it_and_takes_none_after() {
    // Catches a closed window's main frame, made by an actor, kept after the window closed, and run or counted at each
    // `Render` though no frame of the window is handed again; and a frame made for a window once it has closed taken as
    // its main frame, which would be kept until its maker ended and drawn nowhere.
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let (first, second) = (nth_window(0), nth_window(1));
    let mut kept = kept_for(&device, &[first, second]);
    let onto = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Off,
        reads: Vec::new(),
    });
    let frame = CreateFrame { ends: Ends::Window(first), targets: Vec::new(), passes: vec![onto] };
    let Ok(Framed::Made(made)) = kept.frame(&device, frame.clone(), MAKER) else {
        panic!("the frame is made");
    };

    assert!(kept.closed(first), "the renderer drew to the window");
    assert!(kept.frames.get(made.id).is_none(), "the frame made for the window is dropped with it");
    assert!(kept.main(first).is_none(), "the window has no main frame once it closed");
    assert!(kept.main(second).is_some(), "the other window is drawn to still");
    assert!(!kept.closed(first), "a window closed once is not drawn to");
    let refused = kept.frame(&device, frame, MAKER);
    assert!(matches!(refused, Err(FrameRefused::Window)), "a frame for a closed window is made: {refused:?}");
}

/// A program that draws the quad's corners over what a floor drew: it reads the floor's depth at group 0 and drops
/// each fragment the floor is in front of.
const RIM: &str = "
@group(0) @binding(0) var floor: texture_depth_2d;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    if (textureLoad(floor, vec2<i32>(at.xy), 0) < at.z) {
        discard;
    }
    return vec4(1.0, 1.0, 1.0, 0.5);
}
";

/// The pass that draws rims into four samples, reading the floor's depth.
#[derive(Plain)]
#[kind(name = "aether.test.rims")]
struct Rims;

impl Pass for Rims {}

/// How the quad's corners are laid out: a place of two floats.
fn corners() -> VertexLayout {
    let corner = Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 };

    VertexLayout { stride: 8, attributes: vec![corner] }
}

/// A placement of a quad drawn once in the window's main frame's pass [`Rims`] with [`RIM`], reading the floor's
/// depth into four samples, its alpha its coverage, each made and kept in `kept`, on `gpu`, and listed by [`MAKER`].
/// Answers its id.
fn rim_placed(gpu: &Gpu, kept: &mut Kept) -> u64 {
    let vertices: Vec<u8> =
        [-1.0_f32, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0].iter().flat_map(|value| value.to_ne_bytes()).collect();
    let indices: Vec<u8> = [0_u32, 1, 2, 0, 2, 3].iter().flat_map(|value| value.to_ne_bytes()).collect();
    let mesh = Mesh {
        vertices: upload(gpu, &vertices, wgpu::BufferUsages::VERTEX),
        indices: upload(gpu, &indices, wgpu::BufferUsages::INDEX),
        counted: Counted { vertices: 4, indices: 6 },
        layout: corners(),
    };
    let mesh_id = kept.ids.next();
    kept.meshes.keep(mesh_id, MAKER, mesh);

    let create = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!("shade"),
        layout: corners(),
        instances: PerInstance::None,
        bindings: Vec::new(),
        reads: vec![Read::Depth],
        state: Fixed::uniform(Blend::Opaque, Depth::TestWrite, Cull::None, Coverage::Alpha),
        shape: Shape::with_depth(ColourFormat::Rgba16Float).with_samples(Samples::Four),
    };
    let Ok(wgsl) = program::check(&create, RIM, &gpu.device().limits()) else {
        panic!("the program is let through");
    };
    let program = kept.ids.next();
    kept.programs.keep(program, MAKER, pipeline(gpu, &create, &wgsl, kept.picker.layout()));

    let join = Join::to::<Rims>(Frame::Main(window()), ProgramId { id: program }, Vec::new());
    let place = Place { mesh: MeshId { id: mesh_id }, instances: Drawn::Count(1), joins: vec![join] };
    assert_eq!(placement::check(&place, &*kept), Ok(()));
    let placed = kept.placement(gpu.device(), &place);
    let Ok(placed) = placed else {
        panic!("the placement is refused: {:?}", placed.err());
    };
    let id = kept.ids.next();
    kept.placements.keep(id, MAKER, placed);
    assert_eq!(kept.listed(lists::main_list(&[PlacementId { id }]), MAKER), Ok(()));

    id
}

/// A main frame of the window: a floor drawn into floats of one sample, writing depth; rims drawn into floats of four
/// samples with a depth of their own, reading `reads`; and the rims laid on the window by `lay`, which reads one target
/// of floats.
fn rims_frame(lay: ProgramId, reads: Vec<Target>) -> CreateFrame {
    let sampled = |kind, samples| TargetSpec { kind, size: crate::frame::TargetSize::Scaled(Scale::Full), samples };
    let floor = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::Texture(0))],
        depth: DepthUse::Write(Target::Texture(1)),
        reads: Vec::new(),
    });
    let rims = PassSpec::of::<Rims>(Does::Draw {
        into: vec![Attachment::clear(Target::Texture(2))],
        depth: DepthUse::Write(Target::Texture(3)),
        reads,
    });
    let laid = PassSpec::of::<Composite>(Does::Effect {
        program: lay,
        reads: vec![Target::Texture(2)],
        into: Target::End,
        bindings: Vec::new(),
    });

    CreateFrame {
        ends: Ends::Window(window()),
        targets: vec![
            sampled(TargetKind::Float, Samples::One),
            sampled(TargetKind::Depth, Samples::One),
            sampled(TargetKind::Float, Samples::Four),
            sampled(TargetKind::Depth, Samples::Four),
        ],
        passes: vec![floor, rims, laid],
    }
}

/// The effect [`LOADED`], reading one target of floats onto the window, kept in `kept`.
fn laid(device: &wgpu::Device, kept: &mut Kept) -> ProgramId {
    let create = CreateEffect {
        wgsl: blob(),
        fragment: text!("composite"),
        reads: vec![Read::Float],
        bindings: Vec::new(),
        blend: Blend::Opaque,
        shape: Shape::flat(ColourFormat::Bgra8),
    };
    assert_eq!(effect::check(&create, LOADED, &device.limits()), Ok(()));
    let program = kept.ids.next();
    kept.programs.keep(program, MAKER, effect_pipeline(device, &create, LOADED));

    ProgramId { id: program }
}

#[test]
fn a_target_of_four_samples_is_drawn_into_as_four_and_read_as_the_one_they_resolve_to() {
    // Catches a target of four samples bound to be read as its four, which WebGPU refuses where one is declared; a
    // pass into it that does not resolve it, or resolves into a texture nothing reads; a draw's group of reads made
    // through a layout its programs' are not alike to, which WebGPU refuses as the placement is drawn; and either
    // texture left at its size when the window is drawn at another.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue.clone());
    let mut kept = kept(&device);
    let lay = laid(&device, &mut kept);
    let frame = rims_frame(lay, vec![Target::Texture(1)]);
    assert_eq!(frame::check(&frame, &kept), Ok(()));
    let framed = kept.frame(&device, frame, MAKER);
    assert!(matches!(framed, Ok(Framed::Made(_))), "the frame is refused: {framed:?}");
    rim_placed(&gpu, &mut kept);

    drawn_at(&device, &queue, &mut kept, (8, 6));
    let samples = |image: &wgpu::TextureView| image.texture().sample_count();
    let rims = main(&kept).target_in_pool(2, &kept.scratch);
    assert_eq!((samples(rims.drawn()), samples(rims.read())), (4, 1));
    assert_eq!(rims.resolved(), Some(rims.read()), "a pass into it resolves into what is read");
    assert_eq!(samples(main(&kept).target_in_pool(3, &kept.scratch).drawn()), 4);

    drawn_at(&device, &queue, &mut kept, (16, 12));
    let rims = main(&kept).target_in_pool(2, &kept.scratch);
    let sides = |image: &wgpu::TextureView| (image.texture().width(), image.texture().height());
    assert_eq!((sides(rims.drawn()), sides(rims.read())), ((16, 12), (16, 12)));
}

#[test]
fn a_main_frame_replaced_by_one_whose_pass_reads_otherwise_stops_drawing_the_placement_until_it_reads_so_again() {
    // Catches a placement drawn in a pass whose group 0 holds what its program was not made to read, or its own
    // bindings drawn under the pass's reads, which WebGPU refuses; and one never drawn again once a frame whose pass
    // reads as it was made to replaces that.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue.clone());
    let mut kept = kept(&device);
    let lay = laid(&device, &mut kept);
    let reading = rims_frame(lay, vec![Target::Texture(1)]);
    assert!(matches!(kept.frame(&device, reading.clone(), MAKER), Ok(Framed::Made(_))));
    let placement = rim_placed(&gpu, &mut kept);
    assert_eq!(kept.undrawn(), Vec::new());

    let unread = rims_frame(lay, Vec::new());
    assert_eq!(frame::check(&unread, &kept), Ok(()));
    assert!(matches!(kept.frame(&device, unread, MAKER), Ok(Framed::Made(_))));
    assert_eq!(kept.undrawn(), vec![(placement, window(), PassName::of::<Rims>())]);
    let floats = rims_frame(lay, vec![Target::Texture(0)]);
    assert!(matches!(kept.frame(&device, floats, MAKER), Ok(Framed::Made(_))));
    assert_eq!(kept.undrawn(), vec![(placement, window(), PassName::of::<Rims>())]);
    drawn_at(&device, &queue, &mut kept, (8, 6));

    assert!(matches!(kept.frame(&device, reading, MAKER), Ok(Framed::Made(_))));
    assert_eq!(kept.undrawn(), Vec::new());
    drawn_at(&device, &queue, &mut kept, (8, 6));
}

#[test]
fn undrawn_cycle_flushes_pending_queue_writes_and_releases() {
    // Catches `wgpu::Queue` staging buffers and deferred texture destructions accumulating unboundedly during
    // minimized or occluded undrawn window cycles.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    assert_eq!(kept.queue_work, QueueWork::Clean);

    let pixels = vec![0x7f_u8; 64 * 64 * 4];
    for _ in 0..20 {
        let texture = resources::uploaded((&device, &queue), (64, 64), TextureFormat::Rgba8Srgb, &pixels);
        let id = kept.ids.next();
        kept.mark_queue_write();
        kept.textures.keep(id, MAKER, texture);
        assert_eq!(kept.queue_work, QueueWork::NeedsSubmit);

        let released = kept.release(Release::Texture(TextureId { id }), MAKER);
        assert_eq!(released, Owned::Mine(()));
        kept.mark_queue_release();

        kept.flush_undrawn_queue(&device, &queue);
        assert_eq!(kept.queue_work, QueueWork::Clean);
    }
}

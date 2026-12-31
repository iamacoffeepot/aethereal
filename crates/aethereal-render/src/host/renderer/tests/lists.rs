//! Draw lists as the renderer keeps and draws them (ADR-0031, ADR-0055): on the device that draws nothing, which
//! placements a pass draws and in what order, walked from the root list; and, where the machine has a GPU adapter, the
//! pixels two overlapping blended placements draw in the order listed.

// The GPU test says which adapter drew, or that there was none and the run was skipped.
#![allow(clippy::print_stderr)]

use super::*;
use crate::frame::CreateFrame;
use crate::frame::Framed;
use crate::host::test_gpu;
use crate::placement::Place;
use crate::program::CreateProgram;
use aethereal_data::text;
use core::ptr;

/// An actor other than [`MAKER`], a root as it is.
pub(in crate::host::renderer) const OTHER: ActorId = ActorId::new(2);

/// An actor that stands as a child of [`MAKER`]'s, by the id the engine computes for it, and one no list calls.
pub(in crate::host::renderer) const CHILD: ActorId = ActorId::new(3);
const STRAY: ActorId = ActorId::new(4);

/// A program that draws a quad's corners in the colour its uniforms hold, laid over what is drawn by its alpha.
const TINTED: &str = "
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

/// The program [`TINTED`], blending by alpha, testing depth and writing none, for the renderer's own main frame's
/// pass [`Main`], kept in `kept`.
pub(in crate::host::renderer) fn tinted(gpu: &Gpu, kept: &mut Kept) -> ProgramId {
    quads(gpu, kept, TINTED, Depth::Test)
}

/// The program `wgsl`, drawing a quad's corners with the uniforms of one vector, blending by alpha, using depth as
/// `depth` says, for the renderer's own main frame's pass [`Main`], kept in `kept`.
pub(in crate::host::renderer) fn quads(gpu: &Gpu, kept: &mut Kept, wgsl: &str, depth: Depth) -> ProgramId {
    let create = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!("shade"),
        layout: corners(),
        instances: PerInstance::None,
        bindings: vec![Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }],
        reads: Vec::new(),
        state: Fixed::uniform(Blend::Alpha, depth, Cull::None, Coverage::Off),
        shape: Shape::with_depth(ColourFormat::Bgra8),
    };
    let Ok(wgsl) = program::check(&create, wgsl, &gpu.device().limits()) else {
        panic!("the program is let through");
    };
    let program = kept.ids.next();
    kept.programs.keep(program, MAKER, pipeline(gpu, &create, &wgsl, kept.picker.layout()));

    ProgramId { id: program }
}

/// A placement by `maker` of a quad from `left` to `right` across the window, top to bottom, tinted `tint` by
/// `program`, joining the window's main frame's pass [`Main`], each made and kept in `kept`. Answers its id.
pub(in crate::host::renderer) fn placed(
    gpu: &Gpu,
    kept: &mut Kept,
    (maker, program): (ActorId, ProgramId),
    (left, right): (f32, f32),
    tint: [f32; 4],
) -> PlacementId {
    let vertices: Vec<u8> =
        [left, -1.0, right, -1.0, right, 1.0, left, 1.0].iter().flat_map(|value| value.to_ne_bytes()).collect();
    let indices: Vec<u8> = [0_u32, 1, 2, 0, 2, 3].iter().flat_map(|value| value.to_ne_bytes()).collect();
    let mesh = Mesh {
        vertices: upload(gpu, &vertices, wgpu::BufferUsages::VERTEX),
        indices: upload(gpu, &indices, wgpu::BufferUsages::INDEX),
        counted: Counted { vertices: 4, indices: 6 },
        layout: corners(),
    };
    let mesh_id = kept.ids.next();
    kept.meshes.keep(mesh_id, maker, mesh);
    let bytes: Vec<u8> = tint.iter().flat_map(|value| value.to_ne_bytes()).collect();
    let uniforms = kept.ids.next();
    kept.uniforms.keep(
        uniforms,
        maker,
        Uniforms { buffer: upload(gpu, &bytes, wgpu::BufferUsages::UNIFORM), size: 16 },
    );

    let bindings = vec![Bind { group: 0, binding: 0, to: Resource::Uniforms(UniformsId { id: uniforms }) }];
    let frame = Frame::Main(window());
    let join = Join::to::<Main>(frame, program, bindings);
    let place = Place { mesh: MeshId { id: mesh_id }, instances: Drawn::Count(1), joins: vec![join] };
    assert_eq!(placement::check(&place, &*kept), Ok(()));
    let made = kept.placement(gpu.device(), &place);
    let Ok(made) = made else {
        panic!("the placement is refused: {:?}", made.err());
    };
    let id = kept.ids.next();
    kept.placements.keep(id, maker, made);

    PlacementId { id }
}

/// A placement by [`MAKER`] of a quad over the whole window, tinted grey by `program`, joining [`Main`].
fn whole(gpu: &Gpu, kept: &mut Kept, program: ProgramId) -> PlacementId {
    placed(gpu, kept, (MAKER, program), (-1.0, 1.0), [0.5, 0.5, 0.5, 0.5])
}

/// A list drawing `placements`, in order.
pub(in crate::host::renderer) fn main_list(placements: &[PlacementId]) -> Vec<Listed> {
    placements.iter().map(|placement| drawn(*placement, Picks::Ignores)).collect()
}

/// An entry drawing `placement`, which the pointer reaches as `picks` says.
pub(in crate::host::renderer) const fn drawn(placement: PlacementId, picks: Picks) -> Listed {
    Listed::Draw { placement: placement.id, entry: 0, picks }
}

/// An entry calling `child`, placed in `area`.
pub(in crate::host::renderer) const fn called(child: ActorId, area: Area) -> Listed {
    Listed::Call { child, area }
}

/// The placements the window's main frame's pass [`Main`] draws, in order, each by its id.
pub(in crate::host::renderer) fn drawn_in_main(kept: &Kept) -> Vec<u64> {
    let Ok(fits) = kept.pass(Frame::Main(window()), PassName::of::<Main>()) else {
        panic!("the window's main frame has the pass");
    };
    let id = |drawable: &Drawable<'_>| match drawable {
        Drawable::Mesh(drawn, _) => kept.placements.iter().find(|(_, made)| ptr::eq(*made, *drawn)).map(|(id, _)| id),
        Drawable::Text(drawn, _) => {
            kept.text.placed().iter().find(|(_, made)| ptr::eq(*made, *drawn)).map(|(id, _)| id)
        }
    };

    kept.drawn((Frame::Main(window()), PassName::of::<Main>()), &fits)
        .iter()
        .filter_map(|issued| match issued {
            Issued::Draw { drawable, .. } => id(drawable),
            Issued::Hit { .. } => None,
        })
        .collect()
}

/// A device that draws nothing, the renderer's kept state on it, a program for [`Main`], and the GPU it is opened as.
fn nothing_drawn() -> (Gpu, Kept, ProgramId) {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);
    let program = tinted(&gpu, &mut kept);

    (gpu, kept, program)
}

#[test]
fn a_placement_draws_only_while_a_list_holds_it_in_the_lists_order() {
    // Catches a placement drawn before any list names it, as every placement once was, or still drawn once a newer
    // list leaves it out; an empty list that keeps the last list drawing; and a list drawn in the order of its
    // placements' ids, or a hash of them, rather than its own.
    let (gpu, mut kept, program) = nothing_drawn();
    let [a, b, c] = [(); 3].map(|()| whole(&gpu, &mut kept, program));
    assert_eq!(drawn_in_main(&kept), Vec::<u64>::new(), "no list names them");

    assert_eq!(kept.listed(main_list(&[c, a, b]), MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), vec![c.id, a.id, b.id]);
    assert_eq!(kept.listed(main_list(&[b, c]), MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), vec![b.id, c.id], "a culled by being left out");
    assert_eq!(kept.listed(main_list(&[]), MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), Vec::<u64>::new(), "an empty list draws none");
}

#[test]
fn a_list_refused_leaves_the_last_drawing_and_a_listed_placement_released_leaves_it_in_the_release() {
    // Catches a list refused for naming a placement another made, or a frame that went, that still replaces or blanks
    // the last; and a released placement left in its maker's list, drawn after its release or found missing at
    // `Render`, or another's release that takes it out.
    let (gpu, mut kept, program) = nothing_drawn();
    let [a, b, c] = [(); 3].map(|()| whole(&gpu, &mut kept, program));
    let theirs = placed(&gpu, &mut kept, (OTHER, program), (-1.0, 1.0), [0.0; 4]);
    assert_eq!(kept.listed(main_list(&[a, b, c]), MAKER), Ok(()));

    let not_owned = Err(ListRefused { at: 1, why: EntryRefused::NotOwner });
    assert_eq!(kept.listed(main_list(&[c, theirs]), MAKER), not_owned);
    assert_eq!(drawn_in_main(&kept), vec![a.id, b.id, c.id]);

    assert_eq!(kept.release_placement(b.id, OTHER), Owned::NotOwner);
    assert_eq!(drawn_in_main(&kept), vec![a.id, b.id, c.id]);
    assert_eq!(kept.release_placement(b.id, MAKER), Owned::Mine(()));
    assert_eq!(drawn_in_main(&kept), vec![a.id, c.id]);
}

#[test]
fn a_list_naming_a_released_placement_among_live_ones_is_kept_and_draws_the_live_ones_in_order() {
    // Catches a draw list refused whole when the actor's copy still holds a placement id it released (ADR-0031).
    let (gpu, mut kept, program) = nothing_drawn();
    let [a, b, c] = [(); 3].map(|()| whole(&gpu, &mut kept, program));
    assert_eq!(kept.listed(main_list(&[a, b, c]), MAKER), Ok(()));
    assert_eq!(kept.release_placement(b.id, MAKER), Owned::Mine(()));

    assert_eq!(kept.listed(main_list(&[c, b, a]), MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), vec![c.id, a.id]);

    assert_eq!(kept.listed(main_list(&[b]), MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), Vec::<u64>::new());
}

#[test]
fn an_actor_that_ends_takes_its_lists_and_another_actors_list_draws_on() {
    // Catches an ended actor's lists kept, naming placements that went with it, and another actor's dropped with them.
    let (gpu, mut kept, program) = nothing_drawn();
    let mine = whole(&gpu, &mut kept, program);
    let theirs = placed(&gpu, &mut kept, (OTHER, program), (-1.0, 1.0), [0.0; 4]);
    assert_eq!(kept.listed(main_list(&[mine]), MAKER), Ok(()));
    assert_eq!(kept.listed(main_list(&[theirs]), OTHER), Ok(()));

    kept.ended(MAKER);
    assert_eq!(drawn_in_main(&kept), vec![theirs.id]);
}

#[test]
fn a_pass_draws_the_lists_walked_from_the_root_list_each_child_where_its_parent_calls_it() {
    // Catches a pass that draws every list kept, back to back in the order of the map that keeps them, rather than
    // the walk: a child drawn after its parent's list rather than where it is called, and an actor no list calls
    // drawn; and a parent's new list that reorders its own placements but leaves its child where it was.
    let (gpu, mut kept, program) = nothing_drawn();
    let [a, b] = [(); 2].map(|()| whole(&gpu, &mut kept, program));
    let mut listed = |maker| placed(&gpu, &mut kept, (maker, program), (-1.0, 1.0), [0.0; 4]);
    let (child, stray) = (listed(CHILD), listed(STRAY));
    assert_eq!(kept.listed(main_list(&[child]), CHILD), Ok(()));
    assert_eq!(kept.listed(main_list(&[stray]), STRAY), Ok(()));
    let parent = vec![drawn(a, Picks::Ignores), called(CHILD, Area::CALLER), drawn(b, Picks::Ignores)];
    assert_eq!(kept.listed(parent, MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), vec![a.id, child.id, b.id]);

    let reordered = vec![drawn(b, Picks::Ignores), drawn(a, Picks::Ignores), called(CHILD, Area::CALLER)];
    assert_eq!(kept.listed(reordered, MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), vec![b.id, a.id, child.id]);
}

/// A frame onto a texture 4 by 4 of `Rgba8`, of one pass, [`Main`], drawing with depth.
fn onto_texture() -> CreateFrame {
    let main = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Write(Target::Texture(0)),
        reads: Vec::new(),
    });

    CreateFrame {
        ends: Ends::Texture { size: Size { width: 4, height: 4 }, format: TextureFormat::Rgba8 },
        targets: vec![TargetSpec {
            kind: TargetKind::Depth,
            size: crate::frame::TargetSize::Scaled(Scale::Full),
            samples: Samples::One,
        }],
        passes: vec![main],
    }
}

#[test]
fn a_texture_frame_is_walked_from_its_maker_and_a_main_frame_replaced_from_the_root_list() {
    // Catches a frame that ends on a texture walked from the program's root list, so another root's lists draw into a
    // texture they were never called into, or a window's main frame walked from its maker once an actor replaces it,
    // so the other roots' lists stop drawing there.
    let (gpu, mut kept, program) = nothing_drawn();
    let Ok(Framed::Texture { frame, .. }) = kept.frame(gpu.device(), onto_texture(), OTHER) else {
        panic!("the frame is made");
    };
    assert_eq!(kept.roots(Frame::Texture(frame)), vec![OTHER]);
    assert_eq!(kept.roots(Frame::Main(window())), vec![MAKER, OTHER]);

    let listed = whole(&gpu, &mut kept, program);
    assert_eq!(kept.listed(main_list(&[listed]), MAKER), Ok(()));

    let main = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Write(Target::Texture(0)),
        reads: Vec::new(),
    });
    let depth = TargetSpec {
        kind: TargetKind::Depth,
        size: crate::frame::TargetSize::Scaled(Scale::Full),
        samples: Samples::One,
    };
    let replacing = CreateFrame { ends: Ends::Window(window()), targets: vec![depth], passes: vec![main] };
    assert!(matches!(kept.frame(gpu.device(), replacing, OTHER), Ok(Framed::Made(_))));
    assert_eq!(drawn_in_main(&kept), vec![listed.id], "the root list's lists draw in the frame another root made");
}

/// A device on the machine's adapter, if it has one, with the adapter's name.
///
/// Fails if `AETHEREAL_REQUIRE_GPU` is set and no adapter opens.
pub(in crate::host::renderer) fn adapter_device(purpose: &str) -> Option<(wgpu::Device, wgpu::Queue, String)> {
    test_gpu::primary(purpose)
}

/// The pixel at the middle of the window's 4 by 4 frame, red, green, blue, and alpha, once the renderer's kept state
/// on `gpu` draws two half-transparent quads, a red one over the left three quarters and a blue one over the right
/// three quarters, listed in `order`, after `unrelated` ids are taken as making as many unrelated things would.
fn overlap(gpu: &Gpu, unrelated: u32, order: [usize; 2]) -> [u8; 4] {
    let device = gpu.device();
    let mut kept = kept(device);
    for _ in 0..unrelated {
        kept.ids.next();
    }
    let program = tinted(gpu, &mut kept);
    let listed = (MAKER, program);
    let red = placed(gpu, &mut kept, listed, (-1.0, 0.5), [1.0, 0.0, 0.0, 0.5]);
    let blue = placed(gpu, &mut kept, listed, (-0.5, 1.0), [0.0, 0.0, 1.0, 0.5]);
    let quads = [red, blue];
    assert_eq!(kept.listed(main_list(&order.map(|at| quads[at])), MAKER), Ok(()));
    let pixels = frame_pixels(gpu, &mut kept);

    // The second row's second pixel: inside both quads.
    pixels[FRAME_SIDE as usize + 1]
}

/// The side of the window's square frame the GPU tests draw into, in pixels.
pub(in crate::host::renderer) const FRAME_SIDE: u32 = 4;

/// Each pixel of the window's frame, [`FRAME_SIDE`] square, row by row, red, green, blue, and alpha, once the
/// renderer's kept state `kept` on `gpu` draws what its lists hold into it, each draw's call written as a `Render`
/// writes it, so a call's child is moved as it would be.
pub(in crate::host::renderer) fn frame_pixels(gpu: &Gpu, kept: &mut Kept) -> Vec<[u8; 4]> {
    let (device, queue) = (gpu.device(), gpu.queue());
    let (width, height) = (FRAME_SIDE, FRAME_SIDE);
    let frame = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ColourFormat::Bgra8.wgpu(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    kept.fit(device, window(), Size { width, height });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let windows = [(window(), frame.create_view(&wgpu::TextureViewDescriptor::default()))];
    kept.run_all(&mut encoder, (device, queue), &windows, None, &mut Tally::Off);
    let Ok(Reading::Pixels { buffer, copied, order, .. }) = copy_frame(device, &mut encoder, &frame) else {
        panic!("the frame is copied");
    };
    queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |mapped| mapped.expect("the copy maps"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU finishes");
    let Some(pixels) = mapped_bytes(&buffer, |bytes| copied.unpad(bytes, order)) else {
        panic!("the copy is read");
    };

    pixels
        .chunks_exact(4)
        .map(|pixel| {
            let Ok(pixel) = <[u8; 4]>::try_from(pixel) else {
                panic!("a pixel is four bytes");
            };
            pixel
        })
        .collect()
}

// The fault #294 found, now declared: two blended placements of one program in one pass, overlapping, give the same
// pixels where they overlap however many unrelated things were made before them, as their maker's list orders them
// and nothing taken from their ids does; and the list reversed draws the other on top. A machine with no adapter, as
// CI's, skips it and says so.
#[test]
fn on_a_gpu_two_overlapping_blended_placements_draw_in_their_list_s_order_whatever_was_made_before() {
    let Some((device, queue, adapter)) = adapter_device("to draw the list on") else {
        return;
    };
    let gpu = Gpu::new(device, queue);

    let blue_on_top: Vec<[u8; 4]> = (0..8).map(|unrelated| overlap(&gpu, unrelated, [0, 1])).collect();
    let red_on_top: Vec<[u8; 4]> = (0..8).map(|unrelated| overlap(&gpu, unrelated, [1, 0])).collect();

    let [red, _, blue, _] = blue_on_top[0];
    assert!(blue > red, "blue, drawn last, is on top: {:?} on {adapter}", blue_on_top[0]);
    assert!(blue_on_top.iter().all(|pixel| *pixel == blue_on_top[0]), "{blue_on_top:?} on {adapter}");
    let [red, _, blue, _] = red_on_top[0];
    assert!(red > blue, "red, drawn last, is on top: {:?} on {adapter}", red_on_top[0]);
    assert!(red_on_top.iter().all(|pixel| *pixel == red_on_top[0]), "{red_on_top:?} on {adapter}");
}

/// A flat tinted quad program compiled for the window's `Interface` pass (no depth).
pub(in crate::host::renderer) fn interface_tinted(gpu: &Gpu, kept: &mut Kept) -> ProgramId {
    quads_with_shape(gpu, kept, TINTED, Shape::flat(ColourFormat::Bgra8), Depth::Off)
}

/// A quad program compiled for an arbitrary `shape` and `depth`.
pub(in crate::host::renderer) fn quads_with_shape(
    gpu: &Gpu,
    kept: &mut Kept,
    wgsl: &str,
    shape: Shape,
    depth: Depth,
) -> ProgramId {
    let create = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!("shade"),
        layout: corners(),
        instances: PerInstance::None,
        bindings: vec![Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }],
        reads: Vec::new(),
        state: Fixed::uniform(Blend::Alpha, depth, Cull::None, Coverage::Off),
        shape,
    };
    let Ok(wgsl) = program::check(&create, wgsl, &gpu.device().limits()) else {
        panic!("quad program compiles");
    };
    let program = kept.ids.next();
    kept.programs.keep(program, MAKER, pipeline(gpu, &create, &wgsl, kept.picker.layout()));

    ProgramId { id: program }
}

/// Places a full-window quad owned by `owner` into `Interface`.
pub(in crate::host::renderer) fn placed_in_interface(
    gpu: &Gpu,
    kept: &mut Kept,
    (owner, program): (ActorId, ProgramId),
    span: (f32, f32),
) -> PlacementId {
    placed_in_pass(gpu, kept, (owner, program, PassName::of::<Interface>()), span, [0.2, 0.8, 0.4, 1.0])
}

/// Places a quad owned by `owner` into `pass` of the test window's main frame.
pub(in crate::host::renderer) fn placed_in_pass(
    gpu: &Gpu,
    kept: &mut Kept,
    (owner, program, pass): (ActorId, ProgramId, PassName),
    (left, right): (f32, f32),
    tint: [f32; 4],
) -> PlacementId {
    let vertices: Vec<u8> =
        [left, -1.0, right, -1.0, right, 1.0, left, 1.0].iter().flat_map(|value| value.to_ne_bytes()).collect();
    let indices: Vec<u8> = [0_u32, 1, 2, 0, 2, 3].iter().flat_map(|value| value.to_ne_bytes()).collect();
    let mesh = Mesh {
        vertices: upload(gpu, &vertices, wgpu::BufferUsages::VERTEX),
        indices: upload(gpu, &indices, wgpu::BufferUsages::INDEX),
        counted: Counted { vertices: 4, indices: 6 },
        layout: corners(),
    };
    let mesh_id = kept.ids.next();
    kept.meshes.keep(mesh_id, owner, mesh);
    let bytes: Vec<u8> = tint.iter().flat_map(|value| value.to_ne_bytes()).collect();
    let uniforms = kept.ids.next();
    kept.uniforms.keep(
        uniforms,
        owner,
        Uniforms { buffer: upload(gpu, &bytes, wgpu::BufferUsages::UNIFORM), size: 16 },
    );
    let bindings = vec![Bind { group: 0, binding: 0, to: Resource::Uniforms(UniformsId { id: uniforms }) }];
    let join = Join { frame: Frame::Main(window()), pass, program, bindings };
    let place = Place { mesh: MeshId { id: mesh_id }, instances: Drawn::Count(1), joins: vec![join] };
    assert_eq!(placement::check(&place, &*kept), Ok(()));
    let made = kept.placement(gpu.device(), &place);
    let Ok(made) = made else {
        panic!("the placement is refused: {:?}", made.err());
    };
    let id = kept.ids.next();
    kept.placements.keep(id, owner, made);

    PlacementId { id }
}

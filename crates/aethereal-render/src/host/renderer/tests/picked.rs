//! Picking (ADR-0055): on the device that draws nothing, the number each draw's call is given in the order the lists
//! are walked, and the stacks answered from what the GPU wrote; and, where the machine has a GPU adapter, the stack
//! the step writes at a probe under overlapping placements, in the order they are drawn and at the depths they are
//! drawn at.

// The GPU test says which adapter drew, or that there was none and the run was skipped.
#![allow(clippy::print_stderr)]

use super::lists::{adapter_device, drawn, placed, quads, tinted};
use super::*;
use crate::draw_list::Clip;
use crate::host::check::draw_list::Reaching;
use crate::host::picking::{MOST_PROBES, STACK};
use crate::inspect::InspectHit;
use aethereal_actor::{ProtocolRef, SeatNumber, Seated};
use aethereal_math::Vec2;
use aethereal_window::{Cursor, Hearing, Picked, Pinned, Reach};

/// A program that draws a quad's corners at the depth its uniforms' last holds, opaque in the colour of the rest.
const DEEP: &str = "
@group(0) @binding(0) var<uniform> tint: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, tint.w, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return vec4(tint.rgb, 1.0);
}
";

/// What reaches the entry `entry` of [`MAKER`]'s list, blocking the pointer as `blocks` says.
fn reaching(entry: u32, blocks: bool) -> Reaching {
    let actor = ProtocolRef::found(Seated { id: MAKER, seat: SeatNumber::new(1) });

    Reaching { actor, entry, hearing: Hearing::Everything { blocks, cursor: Cursor::Default } }
}

/// The entry `entry` of [`MAKER`]'s list, drawn at the window's origin, which blocks the pointer as `blocks` says.
pub(super) fn reach(entry: u32, blocks: bool) -> Reach {
    reaching(entry, blocks).at(Vec2::ZERO)
}

/// What reaches the entry `entry` of [`MAKER`]'s list, blocking the pointer as `blocks` says.
pub(super) fn reaches(entry: u32, blocks: bool) -> Picks {
    Picks::Reaches(reaching(entry, blocks))
}

/// A hit in the window's main frame's pass [`Main`], over `rect`, reaching what `picks` says.
pub(super) fn hit(rect: Rect2, picks: Picks) -> Listed {
    Listed::Hit { frame: Frame::Main(window()), pass: PassName::of::<Main>(), rect, entry: 0, picks }
}

/// A quad by [`MAKER`] over the whole window, tinted grey.
fn whole(gpu: &Gpu, kept: &mut Kept, program: ProgramId) -> PlacementId {
    placed(gpu, kept, (MAKER, program), (-1.0, 1.0), [0.5, 0.5, 0.5, 0.5])
}

/// A window 4 by 4 of the window's format, to draw into and copy from.
pub(super) fn window_frame(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ColourFormat::Bgra8.wgpu(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// The window's stacks once `kept` on `gpu` draws a `Render` into `frame` with the pointer heard at `x`, `y`, and a
/// place pinned there too when `pinned`, as a press or release pins it: the commands recorded and submitted, and the
/// stacks copied, not yet read.
pub(super) fn probed(gpu: &Gpu, kept: &mut Kept, frame: &wgpu::Texture, (x, y, pinned): (f32, f32, bool)) -> Stacks {
    let (device, queue) = (gpu.device(), gpu.queue());
    kept.fit(device, window(), Size { width: frame.width(), height: frame.height() });
    let heard = Probed { window: window(), at: 1, x, y, pinned };
    for windowed in &mut kept.windows {
        windowed.probing.heard(&heard);
    }
    let windows = [(window(), frame.create_view(&wgpu::TextureViewDescriptor::default()))];
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let (_, mut stacks, _) = kept.run_all(&mut encoder, (device, queue), &windows, None, &mut Tally::Off);
    queue.submit([encoder.finish()]);

    let Some(stacks) = stacks.pop() else {
        panic!("the window is probed");
    };

    stacks
}

/// What a GPU would have left at the probes: at the first, the calls `pointer`, the highest first, and at the second,
/// `pinned`.
pub(super) fn written(pointer: &[u32], pinned: &[u32]) -> Vec<u8> {
    let mut words = vec![0_u32; MOST_PROBES * STACK];
    words[..pointer.len()].copy_from_slice(pointer);
    words[STACK..STACK + pinned.len()].copy_from_slice(pinned);

    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

#[test]
fn calls_are_numbered_in_the_walk_s_order_so_a_list_reordered_reorders_the_stack_and_an_ignored_draw_is_not_there() {
    // Catches calls numbered in an order of their own, by placement id or as the GPU drew them, so the stack's top is
    // not what is seen there; a parent's new list that leaves its children's places in the stack where they were; a
    // draw that ignores the pointer given a number, and so a place in the stack; and a hit over the probe left out, or
    // one elsewhere let in.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);
    let program = tinted(&gpu, &mut kept);
    let [a, ignored, b] = [(); 3].map(|()| whole(&gpu, &mut kept, program));
    let frame = window_frame(&device);
    let over = Rect2 { min: Vec2::new(0.0, 0.0), max: Vec2::new(4.0, 4.0) };
    let elsewhere = Rect2 { min: Vec2::new(3.0, 3.0), max: Vec2::new(4.0, 4.0) };

    let listed = vec![
        drawn(a, reaches(0, true)),
        drawn(ignored, Picks::Ignores),
        hit(over, reaches(2, false)),
        hit(elsewhere, reaches(3, true)),
        drawn(b, reaches(4, false)),
    ];
    assert_eq!(kept.listed(listed, MAKER), Ok(()));
    let stacks = probed(&gpu, &mut kept, &frame, (1.5, 1.5, false));
    let (_, picked) = stacks.picked(&written(&[4, 1], &[]));

    assert_eq!(picked.pointer, vec![reach(4, false), reach(2, false), reach(0, true)]);

    let reordered = vec![drawn(b, reaches(4, false)), drawn(a, reaches(0, true)), drawn(ignored, Picks::Ignores)];
    assert_eq!(kept.listed(reordered, MAKER), Ok(()));
    let stacks = probed(&gpu, &mut kept, &frame, (1.5, 1.5, false));
    let (_, picked) = stacks.picked(&written(&[2, 1], &[]));

    assert_eq!(picked.pointer, vec![reach(0, true), reach(4, false)]);
}

#[test]
fn a_place_pinned_is_answered_by_its_own_number_and_goes_once() {
    // Catches a press or release answered without the number of the event it is, so the window cannot find whose
    // stack it is; and a place pinned probed again in the next frame, as though it were pressed or released twice.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);
    let program = tinted(&gpu, &mut kept);
    let a = whole(&gpu, &mut kept, program);
    assert_eq!(kept.listed(vec![drawn(a, reaches(0, true))], MAKER), Ok(()));
    let frame = window_frame(&device);

    let pinned = probed(&gpu, &mut kept, &frame, (1.5, 1.5, true)).picked(&written(&[1], &[1])).1;
    let then = probed(&gpu, &mut kept, &frame, (1.5, 1.5, false)).picked(&written(&[1], &[])).1;

    assert_eq!(pinned.pinned, vec![Pinned { at: 1, stack: vec![reach(0, true)] }]);
    assert_eq!(then.pinned, vec![]);
}

/// The stack the GPU writes at the pointer, at the middle of the window's second row's second pixel, as `kept` on
/// `gpu` draws what it lists.
fn read_back(gpu: &Gpu, kept: &mut Kept) -> Vec<Reach> {
    read_back_at(gpu, kept, (1.5, 1.5))
}

/// The stack the GPU writes at the pointer, at `x`, `y` of the window, as `kept` on `gpu` draws what it lists.
pub(super) fn read_back_at(gpu: &Gpu, kept: &mut Kept, (x, y): (f32, f32)) -> Vec<Reach> {
    let frame = window_frame(gpu.device());
    let stacks = probed(gpu, kept, &frame, (x, y, false));
    stacks.buffer.map_async(wgpu::MapMode::Read, .., |mapped| mapped.expect("the stacks map"));
    gpu.device().poll(wgpu::PollType::wait_indefinitely()).expect("the GPU finishes");
    let Some((_, picked)) = mapped_bytes(&stacks.buffer, |bytes| stacks.picked(bytes)) else {
        panic!("the stacks are read");
    };

    picked.pointer
}

/// The stack the GPU writes under the pointer once `kept` on `gpu` draws `count` overlapping quads, each over the
/// whole window, the pointer reaching each but the last, listed in that order, each its own entry.
fn stacked(gpu: &Gpu, count: u32) -> Vec<Reach> {
    let mut kept = kept(gpu.device());
    let program = tinted(gpu, &mut kept);
    let listed = (0..count)
        .map(|entry| {
            let quad = whole(gpu, &mut kept, program);
            let ignored = entry + 1 == count;
            let picks = if ignored {
                Picks::Ignores
            } else {
                reaches(entry, false)
            };
            drawn(quad, picks)
        })
        .collect();
    assert_eq!(kept.listed(listed, MAKER), Ok(()));

    read_back(gpu, &mut kept)
}

/// The stack the GPU writes under the pointer once `kept` on `gpu` draws two quads over the whole window in the pass
/// [`Main`], which tests depth, each writing its depth, a near one, entry 0, and a far one, entry 1, called in
/// `order`.
fn at_depths(gpu: &Gpu, order: [usize; 2]) -> Vec<Reach> {
    let mut kept = kept(gpu.device());
    let program = quads(gpu, &mut kept, DEEP, Depth::TestWrite);
    let listed = (MAKER, program);
    let near = placed(gpu, &mut kept, listed, (-1.0, 1.0), [1.0, 0.0, 0.0, 0.25]);
    let far = placed(gpu, &mut kept, listed, (-1.0, 1.0), [0.0, 0.0, 1.0, 0.75]);
    let entries = [(near, 0), (far, 1)];
    let calls = order.map(|at| drawn(entries[at].0, reaches(entries[at].1, false))).to_vec();
    assert_eq!(kept.listed(calls, MAKER), Ok(()));

    read_back(gpu, &mut kept)
}

// What the step writes on a GPU: under quads drawn over one another, the stack holds the last drawn the pointer
// reaches, the last on top, never more than its slots, and never the one that ignores the pointer, though it is drawn
// last. A machine with no adapter, as CI's, skips it and says so.
#[test]
fn on_a_gpu_a_probe_s_stack_holds_the_last_drawn_that_reach_it_on_top_and_no_more_than_its_slots() {
    let Some((device, queue, adapter)) = adapter_device("to pick on") else {
        return;
    };
    let gpu = Gpu::new(device, queue);

    assert_eq!(stacked(&gpu, 3), vec![reach(1, false), reach(0, false)], "on {adapter}");
    let total = u32::try_from(STACK + 4).unwrap_or(20);
    let top_interactive = total - 2;
    let lowest_kept = top_interactive + 1 - u32::try_from(STACK).unwrap_or(16);
    let deep: Vec<Reach> = (lowest_kept..=top_interactive).rev().map(|entry| reach(entry, false)).collect();
    assert_eq!(stacked(&gpu, total), deep, "on {adapter}");
}

// What the step writes on a GPU in a pass that tests depth: under a near quad and a far one, the near one, which is
// what is seen there, stands on top, whether it is called first or last. A machine with no adapter, as CI's, skips it
// and says so.
#[test]
fn on_a_gpu_the_nearest_stands_on_top_in_a_pass_that_tests_depth_whatever_the_order_of_the_calls() {
    let Some((device, queue, adapter)) = adapter_device("to pick on") else {
        return;
    };
    let gpu = Gpu::new(device, queue);
    let near_on_top = vec![reach(0, false), reach(1, false)];

    assert_eq!(at_depths(&gpu, [0, 1]), near_on_top, "near called first, on {adapter}");
    assert_eq!(at_depths(&gpu, [1, 0]), near_on_top, "near called last, on {adapter}");
}

/// Runs a `Render` into `frame` with optional pointer probe and one or more inspection probes, waits for the GPU,
/// and returns `(Option<Picked>, Vec<(u64, Vec<InspectHit>)>)`.
fn inspect_on_gpu(
    gpu: &Gpu,
    kept: &mut Kept,
    frame: &wgpu::Texture,
    pointer: Option<(f32, f32)>,
    inspects: &[(u64, [u32; 2])],
) -> (Option<Picked>, Vec<(u64, Vec<InspectHit>)>) {
    let (device, queue) = (gpu.device(), gpu.queue());
    kept.fit(device, window(), Size { width: frame.width(), height: frame.height() });
    for windowed in &mut kept.windows {
        if let Some((x, y)) = pointer {
            windowed.probing.heard(&Probed { window: window(), at: 1, x, y, pinned: false });
        }
        for &(serial, pixel) in inspects {
            windowed.probing.inspect(serial, pixel);
        }
    }
    let windows = [(window(), frame.create_view(&wgpu::TextureViewDescriptor::default()))];
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let (_, mut stacks, _) = kept.run_all(&mut encoder, (device, queue), &windows, None, &mut Tally::Off);
    queue.submit([encoder.finish()]);
    let Some(stacks) = stacks.pop() else {
        panic!("the window is probed");
    };
    stacks.buffer.map_async(wgpu::MapMode::Read, .., |mapped| mapped.expect("the stacks map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU finishes");
    let Some(resolved) = mapped_bytes(&stacks.buffer, |bytes| stacks.resolve(bytes)) else {
        panic!("the stacks are read");
    };

    (resolved.pointer.map(|(_, picked)| picked), resolved.inspects)
}

#[test]
fn on_a_gpu_inspect_pixel_sees_all_actors_and_ignored_draws_without_polluting_pointer_picks() {
    let Some((device, queue, adapter)) = adapter_device("to inspect on") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);

    let scene_actor = ActorId::new(10);
    let ui_actor = ActorId::new(11);
    let scene_path = aethereal_data::ActorPath::new("game.world/game.paddle:left");
    let ui_path = aethereal_data::ActorPath::new("bloomery.desk");
    kept.lists.set_meta(MAKER, aethereal_data::ActorPath::new("root.board"), None);
    kept.lists.set_meta(scene_actor, scene_path, None);
    kept.lists.set_meta(ui_actor, ui_path, None);

    // 3D depth-tested Main pass meshes (both Pointer::Ignores) from scene_actor.
    let main_prog = quads(&gpu, &mut kept, DEEP, Depth::TestWrite);
    let far_mesh = placed(&gpu, &mut kept, (scene_actor, main_prog), (-1.0, 1.0), [0.0, 0.0, 1.0, 0.8]);
    let near_mesh = placed(&gpu, &mut kept, (scene_actor, main_prog), (-1.0, 1.0), [1.0, 0.0, 0.0, 0.2]);
    assert_eq!(
        kept.listed(
            vec![
                Listed::Draw { placement: far_mesh.id, entry: 0, picks: Picks::Ignores },
                Listed::Draw { placement: near_mesh.id, entry: 1, picks: Picks::Ignores },
            ],
            scene_actor,
        ),
        Ok(())
    );

    // Interface pass UI draws from ui_actor: one interactive button + one Pointer::Ignores label on top.
    let ui_prog = lists::interface_tinted(&gpu, &mut kept);
    let btn_quad = lists::placed_in_interface(&gpu, &mut kept, (ui_actor, ui_prog), (-1.0, 1.0));
    let label_quad = lists::placed_in_interface(&gpu, &mut kept, (ui_actor, ui_prog), (-1.0, 1.0));
    assert_eq!(
        kept.listed(
            vec![
                Listed::Draw { placement: btn_quad.id, entry: 4, picks: reaches(4, true) },
                Listed::Draw { placement: label_quad.id, entry: 5, picks: Picks::Ignores },
            ],
            ui_actor,
        ),
        Ok(())
    );

    // Root calls scene_actor and ui_actor.
    assert_eq!(
        kept.listed(
            vec![
                Listed::Call { child: scene_actor, area: Area::WINDOW },
                Listed::Call { child: ui_actor, area: Area::WINDOW },
            ],
            MAKER,
        ),
        Ok(())
    );

    let frame = window_frame(&device);
    let (picked, inspects) = inspect_on_gpu(&gpu, &mut kept, &frame, Some((1.5, 1.5)), &[(42, [1, 1]), (43, [1, 1])]);

    // Normal pointer picking MUST NOT see any Pointer::Ignores draws.
    let picked = picked.expect("pointer probe present");
    assert_eq!(picked.pointer, vec![reach(4, true)], "pointer probe stayed clean on {adapter}");

    // Both deduplicated InspectPixel requests receive identical Interface -> Main (nearest depth first) stacks.
    assert_eq!(inspects.len(), 2);
    for (idx, expected_serial) in [42_u64, 43_u64].into_iter().enumerate() {
        let (serial, hits) = &inspects[idx];
        assert_eq!(*serial, expected_serial);
        let summary: Vec<(&str, u32, &str, bool)> =
            hits.iter().map(|h| (h.actor.as_str(), h.entry, h.pass_label.as_str(), h.interactive)).collect();
        assert_eq!(
            summary,
            vec![
                ("bloomery.desk", 5, "aether.render.interface", false),
                ("bloomery.desk", 4, "aether.render.interface", true),
                ("game.world/game.paddle:left", 1, "aether.render.main", false),
                ("game.world/game.paddle:left", 0, "aether.render.main", false),
            ],
            "universal inspect stack mismatch on {adapter}"
        );
    }

    // Headless InspectPixel with ZERO pointer events also works cleanly.
    for windowed in &mut kept.windows {
        windowed.probing = Probing::new(&device);
    }
    let (picked_none, inspects_headless) = inspect_on_gpu(&gpu, &mut kept, &frame, None, &[(99, [1, 1])]);
    assert!(picked_none.is_none(), "no pointer probe when pointer never moved");
    assert_eq!(inspects_headless.len(), 1);
    assert_eq!(inspects_headless[0].0, 99);
    assert_eq!(inspects_headless[0].1.len(), 4);
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end GPU multi-pass post-processing frame setup and assertions")]
fn on_a_gpu_inspect_pixel_is_unaffected_by_post_processing_effects_and_unpicked_fx_passes() {
    use crate::frame::{Attachment, CreateFrame, TargetSpec};
    use crate::pass::Pass;
    use aethereal_data::text;

    #[derive(aethereal_data::Plain)]
    #[kind(name = "test.pass.scene")]
    struct ScenePass;
    impl Pass for ScenePass {}

    #[derive(aethereal_data::Plain)]
    #[kind(name = "test.pass.fx_glow")]
    struct FxGlowPass;
    impl Pass for FxGlowPass {}

    #[derive(aethereal_data::Plain)]
    #[kind(name = "test.pass.motion_blur")]
    struct MotionBlurPass;
    impl Pass for MotionBlurPass {}

    #[derive(aethereal_data::Plain)]
    #[kind(name = "test.pass.bloom")]
    struct BloomPass;
    impl Pass for BloomPass {}

    let Some((device, queue, adapter)) = adapter_device("to test post-fx immunity on") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);

    // Two post-processing effects: MotionBlur (reads hdr -> blur) and Bloom (reads hdr + blur -> End).
    let blur_wgsl = "
@group(0) @binding(0) var src: texture_2d<f32>;
@fragment
fn shade(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(src, vec2<u32>(at.xy), 0);
}
";
    let bloom_wgsl = "
@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var blur_tex: texture_2d<f32>;
@fragment
fn shade(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(scene_tex, vec2<u32>(at.xy), 0) + textureLoad(blur_tex, vec2<u32>(at.xy), 0) * 0.25;
}
";
    let blur_create = CreateEffect {
        wgsl: blob(),
        fragment: text!("shade"),
        reads: vec![Read::Float],
        bindings: Vec::new(),
        blend: Blend::Opaque,
        shape: Shape::flat(ColourFormat::Rgba16Float),
    };
    assert_eq!(effect::check(&blur_create, blur_wgsl, &device.limits()), Ok(()));
    let blur_id = kept.ids.next();
    kept.programs.keep(blur_id, MAKER, effect_pipeline(&device, &blur_create, blur_wgsl));
    let blur_eff = ProgramId { id: blur_id };

    let bloom_create = CreateEffect {
        wgsl: blob(),
        fragment: text!("shade"),
        reads: vec![Read::Float, Read::Float],
        bindings: Vec::new(),
        blend: Blend::Opaque,
        shape: Shape::flat(ColourFormat::Bgra8),
    };
    assert_eq!(effect::check(&bloom_create, bloom_wgsl, &device.limits()), Ok(()));
    let bloom_id = kept.ids.next();
    kept.programs.keep(bloom_id, MAKER, effect_pipeline(&device, &bloom_create, bloom_wgsl));
    let bloom_eff = ProgramId { id: bloom_id };

    let create_frame = CreateFrame {
        ends: Ends::Window(window()),
        targets: vec![
            TargetSpec {
                kind: TargetKind::Float,
                size: crate::frame::TargetSize::Scaled(Scale::Full),
                samples: Samples::One,
            },
            TargetSpec {
                kind: TargetKind::Depth,
                size: crate::frame::TargetSize::Scaled(Scale::Full),
                samples: Samples::One,
            },
            TargetSpec {
                kind: TargetKind::Float,
                size: crate::frame::TargetSize::Scaled(Scale::Full),
                samples: Samples::One,
            },
        ],
        passes: vec![
            PassSpec::of::<ScenePass>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(0))],
                depth: DepthUse::Write(Target::Texture(1)),
                reads: Vec::new(),
            }),
            PassSpec::of::<FxGlowPass>(Does::Draw {
                into: vec![Attachment::keep(Target::Texture(0))],
                depth: DepthUse::Off,
                reads: Vec::new(),
            })
            .unpicked(),
            PassSpec::of::<MotionBlurPass>(Does::Effect {
                program: blur_eff,
                reads: vec![Target::Texture(0)],
                into: Target::Texture(2),
                bindings: Vec::new(),
            }),
            PassSpec::of::<BloomPass>(Does::Effect {
                program: bloom_eff,
                reads: vec![Target::Texture(0), Target::Texture(2)],
                into: Target::End,
                bindings: Vec::new(),
            }),
        ],
    };
    assert!(matches!(kept.frame(&device, create_frame, MAKER), Ok(Framed::Made(_))));

    let hero_actor = ActorId::new(20);
    let glow_actor = ActorId::new(21);
    let hud_actor = ActorId::new(22);
    kept.lists.set_meta(MAKER, aethereal_data::ActorPath::new("game.root"), None);
    kept.lists.set_meta(hero_actor, aethereal_data::ActorPath::new("game.world/game.hero"), None);
    kept.lists.set_meta(glow_actor, aethereal_data::ActorPath::new("game.vfx/game.glow_quad"), None);
    kept.lists.set_meta(hud_actor, aethereal_data::ActorPath::new("game.hud"), None);

    // Draw hero in ScenePass (Rgba16Float + depth).
    let scene_prog =
        lists::quads_with_shape(&gpu, &mut kept, DEEP, Shape::with_depth(ColourFormat::Rgba16Float), Depth::TestWrite);
    let hero_place = lists::placed_in_pass(
        &gpu,
        &mut kept,
        (hero_actor, scene_prog, PassName::of::<ScenePass>()),
        (-1.0, 1.0),
        [0.8, 0.2, 0.1, 0.3],
    );
    assert_eq!(
        kept.listed(vec![Listed::Draw { placement: hero_place.id, entry: 7, picks: Picks::Ignores }], hero_actor),
        Ok(())
    );

    // Draw fullscreen glow quad in unpicked FxGlowPass (Rgba16Float, no depth).
    let glow_prog = lists::quads_with_shape(&gpu, &mut kept, DEEP, Shape::flat(ColourFormat::Rgba16Float), Depth::Off);
    let glow_place = lists::placed_in_pass(
        &gpu,
        &mut kept,
        (glow_actor, glow_prog, PassName::of::<FxGlowPass>()),
        (-1.0, 1.0),
        [1.0, 1.0, 0.0, 0.1],
    );
    assert_eq!(
        kept.listed(vec![Listed::Draw { placement: glow_place.id, entry: 0, picks: Picks::Ignores }], glow_actor),
        Ok(())
    );

    // Draw HUD in Interface.
    let ui_prog = lists::interface_tinted(&gpu, &mut kept);
    let hud_place = lists::placed_in_interface(&gpu, &mut kept, (hud_actor, ui_prog), (-1.0, 1.0));
    assert_eq!(
        kept.listed(vec![Listed::Draw { placement: hud_place.id, entry: 2, picks: reaches(2, true) }], hud_actor),
        Ok(())
    );

    assert_eq!(
        kept.listed(
            vec![
                Listed::Call { child: hero_actor, area: Area::WINDOW },
                Listed::Call { child: glow_actor, area: Area::WINDOW },
                Listed::Call { child: hud_actor, area: Area::WINDOW },
            ],
            MAKER,
        ),
        Ok(())
    );

    let frame = window_frame(&device);
    let (_, inspects) = inspect_on_gpu(&gpu, &mut kept, &frame, None, &[(7, [1, 1])]);
    assert_eq!(inspects.len(), 1);
    let summary: Vec<(&str, u32, &str)> =
        inspects[0].1.iter().map(|h| (h.actor.as_str(), h.entry, h.pass_label.as_str())).collect();
    assert_eq!(
        summary,
        vec![("game.hud", 2, "aether.render.interface"), ("game.world/game.hero", 7, "test.pass.scene"),],
        "post-fx effects and unpicked glow pass must not pollute inspection on {adapter}"
    );
}

#[test]
fn on_a_gpu_inspect_pixel_captures_deep_nested_stack_and_respects_clip() {
    let Some((device, queue, adapter)) = adapter_device("to test deep inspect stack on") else {
        return;
    };
    let gpu = Gpu::new(device.clone(), queue);
    let mut kept = kept(&device);
    let ui_prog = lists::interface_tinted(&gpu, &mut kept);

    let child_actor = ActorId::new(30);
    kept.lists.set_meta(MAKER, aethereal_data::ActorPath::new("ui.root"), None);
    kept.lists.set_meta(child_actor, aethereal_data::ActorPath::new("ui.root/ui.card:0"), None);

    // 10 overlapping Pointer::Ignores draws in root + 2 in child inside Clip::To covering pixel (1, 1),
    // plus 1 draw clipped to pixel (3, 3) that must NOT appear at (1, 1).
    let mut root_list = Vec::new();
    for entry in 0_u32..10 {
        let q = lists::placed_in_interface(&gpu, &mut kept, (MAKER, ui_prog), (-1.0, 1.0));
        root_list.push(Listed::Draw { placement: q.id, entry, picks: Picks::Ignores });
    }
    root_list.push(Listed::Call {
        child: child_actor,
        area: Area::Inherit {
            origin: Vec2::new(0.0, 0.0),
            clip: Clip::To(Rect2 { min: Vec2::new(0.0, 0.0), max: Vec2::new(2.0, 2.0) }),
        },
    });
    let clipped_out = lists::placed_in_interface(&gpu, &mut kept, (MAKER, ui_prog), (-1.0, 1.0));
    root_list.push(Listed::Shift {
        origin: Vec2::ZERO,
        clip: Clip::To(Rect2 { min: Vec2::new(3.0, 3.0), max: Vec2::new(4.0, 4.0) }),
    });
    root_list.push(Listed::Draw { placement: clipped_out.id, entry: 12, picks: Picks::Ignores });
    root_list.push(Listed::Unshift);
    assert_eq!(kept.listed(root_list, MAKER), Ok(()));

    let c0 = lists::placed_in_interface(&gpu, &mut kept, (child_actor, ui_prog), (-1.0, 1.0));
    let c1 = lists::placed_in_interface(&gpu, &mut kept, (child_actor, ui_prog), (-1.0, 1.0));
    assert_eq!(
        kept.listed(
            vec![
                Listed::Draw { placement: c0.id, entry: 0, picks: Picks::Ignores },
                Listed::Draw { placement: c1.id, entry: 1, picks: Picks::Ignores },
            ],
            child_actor,
        ),
        Ok(())
    );

    let frame = window_frame(&device);
    let (_, inspects) = inspect_on_gpu(&gpu, &mut kept, &frame, None, &[(1, [1, 1])]);
    let hits = &inspects[0].1;
    assert_eq!(hits.len(), 12, "all 12 unclipped layers captured in STACK=16 on {adapter}");
    assert_eq!(hits[0].actor.as_str(), "ui.root/ui.card:0");
    assert_eq!(hits[0].entry, 1);
    assert_eq!(hits[1].actor.as_str(), "ui.root/ui.card:0");
    assert_eq!(hits[1].entry, 0);
    assert_eq!(hits[2].actor.as_str(), "ui.root");
    assert_eq!(hits[2].entry, 9);
    assert_eq!(hits[11].actor.as_str(), "ui.root");
    assert_eq!(hits[11].entry, 0);
    assert!(hits.iter().all(|h| h.entry != 12), "clipped draw outside (1,1) must not appear on {adapter}");
}

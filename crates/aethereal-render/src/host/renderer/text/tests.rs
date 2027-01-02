//! Text as the render root keeps and draws it: on the device that draws nothing, what a text shows as its glyphs come
//! and as it is written, who may write and release it, the order its placements draw in among meshes', and the joins
//! refused; and, where the machine has a GPU adapter, the pixels a glyph covers.

// The GPU test says which adapter drew, or that there was none and the run was skipped.
#![allow(clippy::print_stderr)]

use super::*;
use crate::frame::{Attachment, CreateFrame, Does, Ends, FrameId, Framed, PassSpec, Target, TargetKind, TargetSpec};
use crate::harness::gpu;
use crate::host::check::frame as frame_check;
use crate::host::renderer::tests::lists::{OTHER, drawn_in_main, main_list, placed as mesh, tinted};
use crate::host::renderer::tests::{MAKER, kept, window};
use crate::host::renderer::{Reading, copy_frame, mapped_bytes};
use crate::host::text::faces::FontKey;
use crate::host::text::faces::tests::faces;
use crate::host::text::generate::{Ink, generate};
use crate::pass::{Main, Pass};
use crate::placement::JoinRefused;
use crate::readback::Region;
use crate::shape::{ColourFormat, Samples};
use crate::text::{Clip, Colour, Font, Layer, Run, TextJoin, TextPlacementRefused, widest_outline};
use crate::text::{Slant, Weight};
use crate::texture::TextureFormat;
use crate::{Gpu, frame};
use aethereal_data::Str;
use aethereal_data::{Plain, text};
use aethereal_math::{Rect2, Vec2};

/// A pass that reads the target the pass before it drew.
#[derive(Plain)]
#[kind(name = "aether.test.overlay")]
struct Overlay;

impl Pass for Overlay {}

/// A text of `text` in white, in the renderer's own proportional font at `size`, made by `maker` and kept in `kept`.
fn made(kept: &mut Kept, maker: ActorId, text: &str, size: f32) -> TextId {
    outlined(kept, maker, (text, size), Outline::None)
}

/// A text of `text` in white, in the renderer's own proportional font at `size`, outlined as `outline`, made by
/// `maker` and kept in `kept`.
fn outlined(kept: &mut Kept, maker: ActorId, (text, size): (&str, f32), outline: Outline) -> TextId {
    let create = CreateText {
        font: Font::Sans,
        size,
        runs: vec![Run::new(Str::copy_str(text), Colour::WHITE)],
        wrap: Wrap::None,
        align: Align::Left,
        outline,
    };
    let Ok((made, _)) = kept.text.text(create) else {
        panic!("the text is made");
    };
    let id = kept.ids.next();
    kept.text.keep_text(id, maker, made);

    TextId { id }
}

/// Generates the glyphs the texts in `kept` wait on at once, as their job would, and writes them into the atlas on
/// `gpu`.
fn generated(kept: &mut Kept, gpu: Opened<'_>) {
    let Some((wanted, Generating::Text { batch })) = kept.text.wanted() else {
        return;
    };
    let (fields, pixels) = generate(&wanted.glyphs, &wanted.images);
    let fields: Vec<Field> = fields.into_iter().map(Field::from).collect();
    assert_eq!(kept.text.generated(gpu, batch, &fields, &pixels), Vec::new(), "every glyph fits");
}

/// The glyphs of the layout `text` shows, each once: none while it shows nothing.
fn shown(kept: &Kept, text: TextId) -> Option<Vec<GlyphKey>> {
    match &kept.text.made.get(text.id)?.shown {
        Shown::Ready { shown } | Shown::Rewriting { shown, .. } => {
            Some(kept.text.made.get(text.id)?.faces.keys(&shown.laid).collect())
        }
        Shown::Waiting { .. } => None,
    }
}

/// The glyphs the renderer's own proportional font draws `text` with, each once, in the order a layout keys them.
fn keys_of(kept: &Kept, text: &str) -> Vec<GlyphKey> {
    let Some(sans) = kept.text.faces.typeface(text::Face::regular(Font::Sans)) else {
        panic!("the renderer's own font is kept");
    };
    let mut keys: Vec<GlyphKey> = text
        .chars()
        .filter_map(|character| {
            Some(GlyphKey {
                font: FontKey::Sans(Weight::Regular, Slant::Upright),
                glyph: sans.own.font.metrics().glyph(character)?,
            })
        })
        .collect();
    keys.sort_unstable();
    keys.dedup();

    keys
}

/// A placement by `maker` of `text`, its top left at `at`, over the window's main frame's pass [`Main`], made and kept
/// in `kept`.
fn placed_text(kept: &mut Kept, device: &wgpu::Device, (maker, text): (ActorId, TextId), at: Vec2) -> PlacementId {
    let join = TextJoin::to::<Main>(Frame::Main(window()));
    let place = PlaceText { text, at, layer: Layer::Over, opacity: 1.0, clip: Clip::None, joins: vec![join] };
    let made = kept.place_text(device, &place);
    let Ok(made) = made else {
        panic!("the text is placed: {:?}", made.err());
    };
    let id = kept.ids.next();
    kept.text.keep_placement(id, maker, made);

    PlacementId { id }
}

/// Moves `placement`, made by [`MAKER`], to `at`, drawn as it was, as `MoveText` does.
fn move_placed(kept: &mut Kept, placement: PlacementId, at: Vec2) {
    let Some(placing) = kept.text.placed.get(placement.id).map(|placed| placed.placing) else {
        panic!("the placement is kept");
    };
    assert_eq!(kept.text.move_placement(placement.id, MAKER, Placing { at, ..placing }), Owned::Mine(()));
}

/// Fits the window's main frame of `kept` to `width` by `height`, gets its texts ready, and draws it into `frame`.
fn drawn_into(kept: &mut Kept, gpu: Opened<'_>, frame: &wgpu::Texture) -> wgpu::CommandEncoder {
    let (device, _) = gpu;
    kept.fit(device, window(), Size { width: frame.width(), height: frame.height() });
    assert!(kept.ready_texts(gpu).is_none(), "every glyph is in the atlas");
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let windows = [(window(), frame.create_view(&wgpu::TextureViewDescriptor::default()))];
    kept.run_all(&mut encoder, gpu, &windows, None, &mut Tally::Off);

    encoder
}

/// A texture `side` by `side` of the window's format, drawn into and copied from as its surface would be.
fn surface(device: &wgpu::Device, side: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ColourFormat::Bgra8.wgpu(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// Draws the window's main frame of `kept` on `gpu` into a surface `side` by `side`, and answers its pixels, four
/// bytes each, row by row from the top.
fn drawn_pixels(kept: &mut Kept, gpu: Opened<'_>, side: u32) -> Vec<u8> {
    let (device, queue) = gpu;
    let frame = surface(device, side);
    let mut encoder = drawn_into(kept, gpu, &frame);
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
}

/// The one glyph `text`, of `size` pixels to the em, shows, and its quad in the frame's pixels
/// when the text's top left is at `at`: where the layout and the field say the glyph's box is, from the field's place
/// at the base size.
fn quad_of(kept: &Kept, text: TextId, size: f32, at: Vec2) -> (GlyphKey, Rect2) {
    let Some(laid) = shown(kept, text).and_then(|keys| keys.first().copied()) else {
        panic!("the text shows its glyph");
    };
    let Some(slot) = kept.text.atlas.slot(laid) else {
        panic!("the glyph is in the atlas");
    };
    let Some(sans) = kept.text.faces.typeface(text::Face::regular(Font::Sans)) else {
        panic!("the renderer's own font is kept");
    };
    let sans = sans.own.font.metrics();
    let ascender = f32::from(sans.line_metrics().ascender) * sans.pixels_per_unit(size);
    let factor = size / font::msdf::BASE_PIXELS_PER_EM;
    // A field's place and size are some tens of texels, which an f32 holds exactly.
    #[allow(clippy::cast_precision_loss, clippy::suboptimal_flops)]
    let min = Vec2::new(at.x + slot.field.left as f32 * factor, at.y + ascender - slot.field.top as f32 * factor);
    #[allow(clippy::cast_precision_loss)]
    let extent = Vec2::new(slot.field.width as f32, slot.field.height as f32) * factor;

    (laid, Rect2 { min, max: min + extent })
}

#[test]
fn a_new_text_shows_nothing_until_its_glyphs_are_in_and_a_written_one_shows_what_it_was_until_its_new_ones_are() {
    // Catches a text drawn with half its glyphs before the atlas holds them all, and a written text that blanks, or
    // shows its new glyphs where they are not yet, until its new glyphs come: a line that flickers as it changes.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = (&device, &queue);
    let mut kept = kept(&device);
    let text = made(&mut kept, MAKER, "ab", 20.0);

    kept.text.refresh(gpu);
    assert_eq!(shown(&kept, text), None, "its glyphs are not generated");
    generated(&mut kept, gpu);
    kept.text.refresh(gpu);
    assert_eq!(shown(&kept, text), Some(keys_of(&kept, "ab")));

    let write = WriteText { text, runs: vec![Run::new(text!("xy"), Colour::WHITE)] };
    assert!(matches!(kept.text.write(&write, MAKER), Owned::Mine(Ok(_))));
    kept.text.refresh(gpu);
    assert_eq!(shown(&kept, text), Some(keys_of(&kept, "ab")), "what it was, until x and y are in");
    generated(&mut kept, gpu);
    kept.text.refresh(gpu);
    assert_eq!(shown(&kept, text), Some(keys_of(&kept, "xy")));
}

#[test]
fn a_new_text_waits_until_every_glyph_it_draws_is_in_and_never_on_a_space() {
    // Catches a new text answered before its glyphs are in, which its asker lists beside panels that then show a frame
    // or more before it; and one that waits on what is never generated, a space, so it is never answered at all.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = (&device, &queue);
    let mut kept = kept(&device);
    let text = made(&mut kept, MAKER, "a b", 20.0);
    let blank = made(&mut kept, MAKER, " ", 20.0);

    let waited = kept.text.waits(text.id);
    generated(&mut kept, gpu);
    let again = made(&mut kept, MAKER, "b a", 20.0);

    assert!(waited, "a and b are not generated");
    assert!(!kept.text.waits(blank.id), "a space has no glyph to generate");
    assert!(!kept.text.waits(text.id), "a and b are in");
    assert!(!kept.text.waits(again.id), "a text of glyphs already in waits on nothing");
}

#[test]
fn only_a_text_s_maker_writes_or_releases_it_and_releasing_it_takes_every_placement_of_it() {
    // Catches a write or release by another actor let through; and a released text's placements left behind, drawing
    // a text that is gone, or left in another actor's list, found missing at `Render`.
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    let text = made(&mut kept, MAKER, "hi", 16.0);
    let mine = placed_text(&mut kept, &device, (MAKER, text), Vec2::ZERO);
    let theirs = placed_text(&mut kept, &device, (OTHER, text), Vec2::ZERO);
    assert_eq!(kept.listed(main_list(&[mine]), MAKER), Ok(()));
    assert_eq!(kept.listed(main_list(&[theirs]), OTHER), Ok(()));
    assert_eq!(drawn_in_main(&kept), vec![mine.id, theirs.id]);

    let write = WriteText { text, runs: vec![Run::new(text!("no"), Colour::WHITE)] };
    assert!(matches!(kept.text.write(&write, OTHER), Owned::NotOwner));
    assert_eq!(kept.release_placement(mine.id, OTHER), Owned::NotOwner);
    assert_eq!(kept.text.release_text(text.id, OTHER, &mut kept.lists), Owned::NotOwner);
    assert_eq!(drawn_in_main(&kept), vec![mine.id, theirs.id]);

    assert_eq!(kept.text.release_text(text.id, MAKER, &mut kept.lists), Owned::Mine(()));
    assert_eq!(drawn_in_main(&kept), Vec::<u64>::new());
    assert_eq!(kept.lists.all().count(), 0, "the other's list lets go of its placement");
}

#[test]
fn releasing_unrelated_texts_does_not_retry_unfit_glyphs_and_oversized_glyphs_stay_unfit() {
    // Catches releasing a waiting text or a text whose atlas glyphs stay pinned by another text clearing every unfit
    // glyph and spawning a job per release; and a glyph larger than the atlas itself being retried even after room is
    // freed.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = (&device, &queue);
    let mut kept = kept(&device);
    kept.text = Texts::new(&device, 64, kept.picker.layout(), faces());

    let field_of = |side| Field { width: side, height: side, left: 0, top: 0, ink: Ink::Field };
    assert!(kept.text.atlas.can_fit(field_of(63)));
    assert!(!kept.text.atlas.can_fit(field_of(64)));
    assert!(kept.text.atlas.can_fit(field_of(0)));
    assert!(!kept.text.atlas.can_fit(Field { width: u32::MAX, height: 1, left: 0, top: 0, ink: Ink::Field }));

    let first = made(&mut kept, MAKER, "a", 20.0);
    let shared = made(&mut kept, OTHER, "a", 20.0);
    let first_placed = placed_text(&mut kept, &device, (MAKER, first), Vec2::ZERO);
    let shared_placed = placed_text(&mut kept, &device, (OTHER, shared), Vec2::ZERO);
    assert_eq!(kept.listed(main_list(&[first_placed]), MAKER), Ok(()));
    assert_eq!(kept.listed(main_list(&[shared_placed]), OTHER), Ok(()));

    let Some((_, Generating::Text { batch })) = kept.text.wanted() else {
        panic!("a is wanted");
    };
    let filled = vec![0u8; 60 * 60 * 4];
    assert_eq!(kept.text.generated(gpu, batch, &[field_of(60)], &filled), Vec::new());
    kept.text.refresh(gpu);
    kept.text.mark_drawn(&kept.lists);

    let _crowded = made(&mut kept, MAKER, "b", 20.0);
    let Some((_, Generating::Text { batch })) = kept.text.wanted() else {
        panic!("b is wanted");
    };
    assert_eq!(kept.text.generated(gpu, batch, &[field_of(60)], &filled), keys_of(&kept, "b"));

    let _oversized = made(&mut kept, MAKER, "c", 20.0);
    let Some((_, Generating::Text { batch })) = kept.text.wanted() else {
        panic!("c is wanted");
    };
    let huge = vec![0u8; 80 * 80 * 4];
    assert_eq!(kept.text.generated(gpu, batch, &[field_of(80)], &huge), keys_of(&kept, "c"));
    assert!(kept.text.wanted().is_none(), "both crowded and oversized glyphs are not retried");

    let waiting = made(&mut kept, MAKER, "d", 20.0);
    assert_eq!(kept.text.release_text(waiting.id, MAKER, &mut kept.lists), Owned::Mine(()));
    assert!(kept.text.wanted().is_none(), "releasing a waiting text frees no atlas slot");

    assert_eq!(kept.text.release_text(first.id, MAKER, &mut kept.lists), Owned::Mine(()));
    assert!(kept.text.wanted().is_none(), "a stays pinned at the latest render by the other text");

    kept.text.ended(OTHER, &mut kept.lists);
    let Some((wanted, Generating::Text { batch })) = kept.text.wanted() else {
        panic!("releasing the last text pinning a retries the crowded glyph b");
    };
    assert_eq!(wanted.glyphs.len(), 1, "only the crowded glyph b is retried, not the oversized glyph c");
    assert_eq!(kept.text.batches.last().map(|batched| batched.keys.as_slice()), Some(keys_of(&kept, "b").as_slice()));
    assert_eq!(kept.text.batches.last().map(|batched| batched.batch), Some(batch));
}

#[test]
fn placed_texts_draw_only_where_listed_in_their_list_s_order_among_the_maker_s_meshes() {
    // Catches a list that names a placed text refused as naming no placement, a placed text drawn before any list
    // names it or in another order than its list's, and a placed text the device refuses to draw.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device.clone(), queue.clone());
    let mut kept = kept(&device);
    let program = tinted(&gpu, &mut kept);
    let quad = mesh(&gpu, &mut kept, (MAKER, program), (-1.0, 1.0), [0.5; 4]);
    let text = made(&mut kept, MAKER, "Ag", 24.0);
    let placed = placed_text(&mut kept, &device, (MAKER, text), Vec2::ZERO);
    assert_eq!(drawn_in_main(&kept), Vec::<u64>::new());

    assert_eq!(kept.listed(main_list(&[placed, quad]), MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), vec![placed.id, quad.id]);
    assert_eq!(kept.listed(main_list(&[quad, placed]), MAKER), Ok(()));
    assert_eq!(drawn_in_main(&kept), vec![quad.id, placed.id]);

    generated(&mut kept, (&device, &queue));
    let encoder = drawn_into(&mut kept, (&device, &queue), &surface(&device, 8));
    queue.submit([encoder.finish()]);
}

#[test]
fn a_placement_is_refused_a_pass_that_reads_targets_a_pass_twice_and_a_text_or_frame_not_kept() {
    // Catches a text joined to a pass that reads targets, where the glyph program, which binds the atlas where the pass
    // binds what it reads, would not draw; a pass joined twice; and a text, a frame, or a placement not drawable.
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    let glow = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::Texture(0))],
        depth: DepthUse::Off,
        reads: Vec::new(),
    });
    let over = PassSpec::of::<Overlay>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Off,
        reads: vec![Target::Texture(0)],
    });
    let create = CreateFrame {
        ends: Ends::Texture { size: Size { width: 4, height: 4 }, format: TextureFormat::Rgba8 },
        targets: vec![TargetSpec {
            kind: TargetKind::Float,
            size: crate::frame::TargetSize::Scaled(frame::Scale::Full),
            samples: Samples::One,
        }],
        passes: vec![glow, over],
    };
    assert_eq!(frame_check::check(&create, &kept), Ok(()));
    let Ok(Framed::Texture { frame, .. }) = kept.frame(&device, create, MAKER) else {
        panic!("the frame is made");
    };
    let text = made(&mut kept, MAKER, "a", 12.0);
    let place = |joins| PlaceText { text, at: Vec2::ZERO, layer: Layer::Over, opacity: 1.0, clip: Clip::None, joins };
    let main = TextJoin::to::<Main>(Frame::Texture(frame));
    let overlay = TextJoin::to::<Overlay>(Frame::Texture(frame));
    let refused = |join, why| Some(TextPlacementRefused::Join { join, why });

    assert!(kept.place_text(&device, &place(vec![main])).is_ok());
    assert_eq!(kept.place_text(&device, &place(vec![main, overlay])).err(), refused(1, JoinRefused::Reads));
    assert_eq!(kept.place_text(&device, &place(vec![main, main])).err(), refused(1, JoinRefused::Twice));
    let gone = TextJoin::to::<Main>(Frame::Texture(FrameId { id: 999 }));
    assert_eq!(kept.place_text(&device, &place(vec![gone])).err(), refused(0, JoinRefused::Frame));
    assert_eq!(kept.place_text(&device, &place(Vec::new())).err(), Some(TextPlacementRefused::Unjoined));
    let unknown = PlaceText { text: TextId { id: 999 }, ..place(vec![main]) };
    assert_eq!(kept.place_text(&device, &unknown).err(), Some(TextPlacementRefused::Text));
    let faint = PlaceText { opacity: 1.5, ..place(vec![main]) };
    assert_eq!(kept.place_text(&device, &faint).err(), Some(TextPlacementRefused::Opacity));
}

// A machine with no adapter, as CI's, skips it and says so.
#[test]
fn on_a_gpu_a_glyph_covers_the_pixels_inside_its_edge_where_it_is_placed_and_none_elsewhere() {
    // Catches a glyph program that samples the atlas at the wrong place, reads the field's distance the wrong way
    // round, or sets the quad off its layout: nothing drawn, a box drawn, or the glyph drawn somewhere else.
    let Some((device, queue, adapter)) = gpu::primary("to draw the glyph on") else {
        return;
    };
    let gpu = (&device, &queue);
    let mut kept = kept(&device);
    let at = Vec2::new(16.0, 8.0);
    let text = made(&mut kept, MAKER, "I", 40.0);
    let placed = placed_text(&mut kept, &device, (MAKER, text), at);
    assert_eq!(kept.listed(main_list(&[placed]), MAKER), Ok(()));
    generated(&mut kept, gpu);

    let side = 64;
    let pixels = drawn_pixels(&mut kept, gpu, side);
    let (_, bounds) = quad_of(&kept, text, 40.0, at);
    // A glyph's place and size are some tens of pixels, inside the frame.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let quad = Region {
        x: bounds.min.x.floor() as u32,
        y: bounds.min.y.floor() as u32,
        width: (bounds.max.x - bounds.min.x).ceil() as u32 + 1,
        height: (bounds.max.y - bounds.min.y).ceil() as u32 + 1,
    };
    let inside =
        |x: u32, y: u32| (quad.x..quad.x + quad.width).contains(&x) && (quad.y..quad.y + quad.height).contains(&y);
    let red = |x: u32, y: u32| pixels[((y * side + x) * 4) as usize];
    let lit: Vec<(u32, u32)> =
        (0..side).flat_map(|y| (0..side).map(move |x| (x, y))).filter(|(x, y)| red(*x, *y) > 0).collect();
    let solid = lit.iter().filter(|(x, y)| red(*x, *y) == u8::MAX).count();

    assert!(solid >= 60, "a 40-pixel I's stem is solid white over some 60 pixels or more, not {solid}, on {adapter}");
    let outside: Vec<&(u32, u32)> = lit.iter().filter(|(x, y)| !inside(*x, *y)).collect();
    assert!(outside.is_empty(), "nothing is drawn outside the glyph's quad {quad:?}: {outside:?} on {adapter}");
    // The field reaches some 3 pixels past the glyph's edge at this size, so the quad's corners lie outside it.
    let corners = [(quad.x + 1, quad.y + 1), (quad.x + quad.width - 2, quad.y + quad.height - 2)];
    let padding: Vec<u8> = corners.iter().map(|(x, y)| red(*x, *y)).collect();
    assert_eq!(padding, [0, 0], "the field's padding inside the quad is not drawn, on {adapter}");
    let edged = lit.iter().any(|(x, y)| red(*x, *y) < u8::MAX);
    assert!(edged, "the stem's edge is covered in part, not cut square, on {adapter}");
}

// A machine with no adapter, as CI's, skips it and says so.
#[test]
fn on_a_gpu_the_widest_outline_is_a_rim_around_the_glyph_and_its_quad_past_the_field_s_reach_is_not_drawn() {
    // Catches an outline allowed as wide as the field reaches: where the field holds nothing nearer than its reach, the
    // rim's half-pixel smoothing still covers half of every pixel, and each glyph draws a dark box over its whole quad.
    let Some((device, queue, adapter)) = gpu::primary("to draw the outlined glyph on") else {
        return;
    };
    let gpu = (&device, &queue);
    let opened = Gpu::new(device.clone(), queue.clone());
    let at = Vec2::new(16.0, 8.0);
    let side = 192;

    for size in [8.0, 12.0, 18.0, 48.0, 128.0] {
        let mut kept = kept(&device);
        let program = tinted(&opened, &mut kept);
        let sand = [1.0, 0.85, 0.55, 1.0];
        let ground = mesh(&opened, &mut kept, (MAKER, program), (-1.0, 1.0), sand);
        let outline = Outline::Of { width: widest_outline(size), colour: Colour::BLACK };
        let text = outlined(&mut kept, MAKER, ("o", size), outline);
        let placed = placed_text(&mut kept, &device, (MAKER, text), at);
        assert_eq!(kept.listed(main_list(&[ground, placed]), MAKER), Ok(()));
        generated(&mut kept, gpu);

        let pixels = drawn_pixels(&mut kept, gpu, side);
        let (laid, quad) = quad_of(&kept, text, size, at);
        let Some(field) = kept.text.faces.typeface(text::Face::regular(Font::Sans)).and_then(|sans| {
            sans.own.font.msdf(laid.glyph, font::msdf::BASE_PIXELS_PER_EM, font::msdf::DEFAULT_PADDING)
        }) else {
            panic!("the glyph has a field");
        };
        let pixel = |x: u32, y: u32| {
            let at = ((y * side + x) * 4) as usize;
            [pixels[at], pixels[at + 1], pixels[at + 2]]
        };
        let background = pixel(0, 0);
        let factor = size / font::msdf::BASE_PIXELS_PER_EM;
        // A pixel's centre is some hundreds of pixels in, which an f32 holds exactly.
        #[allow(clippy::cast_precision_loss)]
        let centre = |x: u32, y: u32| Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
        let in_quad = |at: Vec2| quad.contains_point(at);
        // Where the field holds nothing nearer than its reach: well outside any rim it allows.
        let beyond = |at: Vec2| {
            let texel = (at - quad.min) * (1.0 / factor);
            field.median(texel.x, texel.y) == 0.0
        };
        let probes: Vec<(u32, u32)> = (0..side)
            .flat_map(|y| (0..side).map(move |x| (x, y)))
            .filter(|&(x, y)| in_quad(centre(x, y)) && beyond(centre(x, y)))
            .collect();
        // The glyph is white and the background below it in every channel, so only the black rim darkens a pixel.
        let rimmed = (0..side)
            .flat_map(|y| (0..side).map(move |x| (x, y)))
            .any(|(x, y)| pixel(x, y).into_iter().zip(background).all(|(drawn, under)| drawn < under));

        assert!(!probes.is_empty(), "the {size} px o's quad has corners past its field's reach, on {adapter}");
        let drawn: Vec<&(u32, u32)> = probes.iter().filter(|&&(x, y)| pixel(x, y) != background).collect();
        assert!(
            drawn.is_empty(),
            "at {size} px, the quad {quad:?} past the field's reach is drawn: {drawn:?} on {adapter}"
        );
        assert!(rimmed, "at {size} px, a dark rim is drawn around the o, on {adapter}");
    }
}

// A machine with no adapter, as CI's, skips it and says so.
#[test]
fn on_a_gpu_an_emoji_is_drawn_in_its_own_colours_not_its_text_s() {
    // Catches a colour glyph drawn as a distance field, which draws a box or nothing; drawn in its text's colour, which
    // turns a yellow face white; or drawn with its sRGB taken as linear light, or its alpha left multiplied in.
    let Some((device, queue, adapter)) = gpu::primary("to draw the emoji on") else {
        return;
    };
    let gpu = (&device, &queue);
    let mut kept = kept(&device);
    let at = Vec2::new(8.0, 8.0);
    let text = made(&mut kept, MAKER, "\u{1f600}", 40.0);
    let placed = placed_text(&mut kept, &device, (MAKER, text), at);
    assert_eq!(kept.listed(main_list(&[placed]), MAKER), Ok(()));
    generated(&mut kept, gpu);

    let side = 64;
    let pixels = drawn_pixels(&mut kept, gpu, side);
    let yellow = pixels.chunks_exact(4).filter(|pixel| pixel[0] > 200 && pixel[1] > 150 && pixel[2] < 100).count();
    let white = pixels.chunks_exact(4).filter(|pixel| pixel[..3].iter().all(|channel| *channel > 240)).count();

    // The face is some 35 pixels across at 40 to the em: most of its disc is yellow.
    assert!(yellow >= 400, "a grinning face is drawn yellow over some 400 pixels or more, not {yellow}, on {adapter}");
    assert!(white < yellow / 4, "the face is not drawn in its text's white: {white} white pixels, on {adapter}");
}

#[test]
fn a_still_frame_skips_text_uniform_writes_and_a_move_or_resize_writes_again() {
    // Catches still frames re-uploading unchanged text uniforms, a move failing to re-write only the moved
    // placement's uniforms, a frame resize failing to re-write every placement in that frame, and a changed outline
    // left out of a still frame's uniforms.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    let first_text = made(&mut kept, MAKER, "a", 24.0);
    let second_text = made(&mut kept, MAKER, "b", 24.0);
    let first = placed_text(&mut kept, &device, (MAKER, first_text), Vec2::new(8.0, 8.0));
    let _second = placed_text(&mut kept, &device, (MAKER, second_text), Vec2::new(32.0, 8.0));
    let small = Size { width: 64, height: 64 };
    let large = Size { width: 128, height: 96 };

    let initial = kept.text.write_uniforms(&queue, |_| Some(small));
    assert_eq!(initial, 2, "both unwritten joins upload on the first frame");

    let still = kept.text.write_uniforms(&queue, |_| Some(small));
    assert_eq!(still, 0, "a still frame writes no text uniforms");

    move_placed(&mut kept, first, Vec2::new(16.0, 20.0));
    let after_move = kept.text.write_uniforms(&queue, |_| Some(small));
    assert_eq!(after_move, 1, "moving one placement writes only its join");

    let still_after_move = kept.text.write_uniforms(&queue, |_| Some(small));
    assert_eq!(still_after_move, 0, "the next still frame writes nothing");

    let after_resize = kept.text.write_uniforms(&queue, |_| Some(large));
    assert_eq!(after_resize, 2, "resizing the frame writes every placement in it");

    let still_after_resize = kept.text.write_uniforms(&queue, |_| Some(large));
    assert_eq!(still_after_resize, 0, "a still frame at the new size writes nothing");

    let outline = Some(Outline::Of { width: 1.0, colour: Colour::BLACK });
    let update = UpdateText { text: first_text, size: None, runs: None, wrap: None, align: None, outline };
    assert!(matches!(kept.text.update(&update, MAKER), Owned::Mine(Ok(_))));
    let after_outline = kept.text.write_uniforms(&queue, |_| Some(large));
    assert_eq!(after_outline, 1, "a changed outline writes its text's placement again");
}

// A machine with no adapter, as CI's, skips it and says so.
#[test]
fn on_a_gpu_drawn_text_follows_a_move_and_a_frame_resize() {
    // Catches skipping uniform writes leaving stale placing or frame size in a placement's uniform buffer after
    // MoveText or a frame resize, so the rendered glyph stays at its old position or wrong scale.
    let Some((device, queue, adapter)) = gpu::primary("to draw moved/resized text on") else {
        return;
    };
    let gpu = (&device, &queue);
    let mut kept = kept(&device);
    let start = Vec2::new(8.0, 8.0);
    let moved_to = Vec2::new(40.0, 12.0);
    let text = made(&mut kept, MAKER, "I", 32.0);
    let placed = placed_text(&mut kept, &device, (MAKER, text), start);
    assert_eq!(kept.listed(main_list(&[placed]), MAKER), Ok(()));
    generated(&mut kept, gpu);

    let assert_glyph_at = |kept: &mut Kept, at: Vec2, side: u32, label: &str| {
        let pixels = drawn_pixels(kept, gpu, side);
        let (_, bounds) = quad_of(kept, text, 32.0, at);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let quad = Region {
            x: bounds.min.x.floor() as u32,
            y: bounds.min.y.floor() as u32,
            width: (bounds.max.x - bounds.min.x).ceil() as u32 + 1,
            height: (bounds.max.y - bounds.min.y).ceil() as u32 + 1,
        };
        let inside =
            |x: u32, y: u32| (quad.x..quad.x + quad.width).contains(&x) && (quad.y..quad.y + quad.height).contains(&y);
        let red = |x: u32, y: u32| pixels[((y * side + x) * 4) as usize];
        let lit: Vec<(u32, u32)> =
            (0..side).flat_map(|y| (0..side).map(move |x| (x, y))).filter(|(x, y)| red(*x, *y) > 0).collect();
        let solid = lit.iter().filter(|(x, y)| red(*x, *y) == u8::MAX).count();
        let outside: Vec<&(u32, u32)> = lit.iter().filter(|(x, y)| !inside(*x, *y)).collect();

        assert!(solid >= 30, "{label}: glyph stem is lit ({solid} solid pixels) on {adapter}");
        assert!(outside.is_empty(), "{label}: nothing drawn outside {quad:?}: {outside:?} on {adapter}");
    };

    assert_glyph_at(&mut kept, start, 64, "initial frame");
    assert_glyph_at(&mut kept, start, 64, "still frame");

    move_placed(&mut kept, placed, moved_to);
    assert_glyph_at(&mut kept, moved_to, 64, "after move");
    assert_glyph_at(&mut kept, moved_to, 128, "after resize");
}

#[test]
fn mark_drawn_recomputes_only_when_lists_change_and_keeps_exact_glyph_recency() {
    // Catches still frames rebuilding the listed-text set on every Render, stale recency for texts that stay listed
    // across still frames, and lost last-drawn stamps when a text is removed from lists or released.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = (&device, &queue);
    let mut kept = kept(&device);
    let text_a = made(&mut kept, MAKER, "A", 20.0);
    let text_b = made(&mut kept, MAKER, "B", 20.0);
    let place_a = placed_text(&mut kept, &device, (MAKER, text_a), Vec2::new(4.0, 4.0));
    let place_b = placed_text(&mut kept, &device, (MAKER, text_b), Vec2::new(4.0, 28.0));
    generated(&mut kept, gpu);
    kept.text.refresh(gpu);

    let key_a = keys_of(&kept, "A")[0];
    let key_b = keys_of(&kept, "B")[0];

    // Render 1: empty lists, no recompute needed.
    assert!(!kept.text.mark_drawn(&kept.lists), "initial empty lists match initial generation");
    assert_eq!(kept.text.recency().get(&key_a), Some(&0));

    // Render 2: both texts listed -> recomputes once.
    assert_eq!(kept.listed(main_list(&[place_a, place_b]), MAKER), Ok(()));
    assert!(kept.text.mark_drawn(&kept.lists), "list change triggers recompute");
    let rec = kept.text.recency();
    assert_eq!((rec.get(&key_a), rec.get(&key_b)), (Some(&2), Some(&2)));

    // Renders 3 & 4: still frames skip recompute while recency still advances to current render.
    assert!(!kept.text.mark_drawn(&kept.lists), "still frame skips recompute");
    assert!(!kept.text.mark_drawn(&kept.lists), "second still frame skips recompute");
    let rec = kept.text.recency();
    assert_eq!((rec.get(&key_a), rec.get(&key_b)), (Some(&4), Some(&4)));

    // Render 5: list drops text_a, keeps text_b -> text_a freezes at 4, text_b advances to 5.
    assert_eq!(kept.listed(main_list(&[place_b]), MAKER), Ok(()));
    assert!(kept.text.mark_drawn(&kept.lists), "updated list triggers recompute");
    let rec = kept.text.recency();
    assert_eq!((rec.get(&key_a), rec.get(&key_b)), (Some(&4), Some(&5)));

    // Render 6: still frame -> text_a stays at 4, text_b advances to 6 without recomputing.
    assert!(!kept.text.mark_drawn(&kept.lists), "still frame after edit skips recompute");
    let rec = kept.text.recency();
    assert_eq!((rec.get(&key_a), rec.get(&key_b)), (Some(&4), Some(&6)));

    // Releasing text_b's placement edits the list and triggers recompute on Render 7; text_b freezes at 6.
    assert_eq!(kept.text.release_placement(place_b.id, MAKER, &mut kept.lists), Owned::Mine(()));
    assert!(kept.text.mark_drawn(&kept.lists), "releasing a listed placement triggers recompute");
    let rec = kept.text.recency();
    assert_eq!((rec.get(&key_a), rec.get(&key_b)), (Some(&4), Some(&6)));
}

#[test]
fn standalone_glyph_atlas_shares_atlas_packer_and_generates_msdf_and_fallback_colour_glyphs() {
    // Catches broken deduplication, bad shelf packing/blitting, empty MSDF fields, or dropped fallback colour glyphs.
    use crate::host::text::generate::generate;
    use crate::text::{Face, Font, GlyphInk, Slant, Weight};

    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let kept = kept(&device);
    let mono = Face { font: Font::Mono, weight: Weight::Regular, slant: Slant::Upright };
    let Some(typeface) = kept.text.faces.typeface(mono) else {
        panic!("bundled mono face is registered");
    };

    let chars = [' ', 'A', 'w', '~', 'A', '🌊'];
    let (pending, sources, images) = prepare_standalone_atlas(typeface, &chars);
    assert_eq!(pending.unique_keys.len(), 5, "duplicate 'A' is generated and packed only once");

    let (generated_fields, pixels) = generate(&sources, &images);
    let fields: Vec<Field> = generated_fields.into_iter().map(Field::from).collect();
    let Some(packed) = pack_standalone_atlas(kept.longest, &pending.unique_keys, &fields, &pixels) else {
        panic!("five glyphs fit in standalone atlas");
    };
    assert_eq!(packed.rgba.len(), (packed.width * packed.height * 4) as usize);

    let entries = build_glyph_entries(&pending.requested, &packed.atlas);
    assert_eq!(entries.len(), chars.len());
    assert_eq!((entries[0].width, entries[0].height), (0, 0), "space has empty field");
    assert_eq!(entries[1], entries[4], "duplicate characters reference the identical packed slot");
    assert_eq!(entries[1].ink, GlyphInk::Field);
    assert_eq!(entries[5].ink, GlyphInk::Colour, "fallback emoji keeps colour ink");

    for entry in [&entries[1], &entries[2], &entries[3], &entries[5]] {
        assert!(entry.width > 0 && entry.height > 0);
        assert!(entry.x + entry.width <= packed.width);
        assert!(entry.y + entry.height <= packed.height);
    }

    let entry_a = entries[1];
    let has_lit_interior = (entry_a.y..entry_a.y + entry_a.height).any(|y| {
        (entry_a.x..entry_a.x + entry_a.width).any(|x| {
            let offset = ((y * packed.width + x) * 4) as usize;
            packed.rgba[offset] > 128 && packed.rgba[offset + 1] > 128 && packed.rgba[offset + 2] > 128
        })
    });
    assert!(has_lit_interior, "packed MSDF glyph 'A' has lit interior texels");
}

#[test]
fn rewrap_text_updates_wrapping_in_place_and_validates_owner_and_width() {
    // Catches RewrapText ignoring ownership or invalid wrap widths, failing to re-break lines in place, or losing the
    // updated wrap width on subsequent WriteText updates.
    use crate::text::{Align, CreateText, Font, Outline, RewrapText, Run, TextId, TextRefused, Wrap, WriteText};

    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    let owner = ActorId::new(1);
    let other = ActorId::new(2);
    let runs = vec![Run::new(text!("alpha beta gamma delta epsilon zeta"), Colour::WHITE)];
    let (made, _) = kept
        .text
        .text(CreateText {
            font: Font::Sans,
            size: 14.0,
            runs,
            wrap: Wrap::At { width: 400.0 },
            align: Align::Left,
            outline: Outline::None,
        })
        .expect("initial text created");
    kept.text.made.keep(1, owner, made);
    let text = TextId { id: 1 };

    let initial_lines = match &kept.text.made.get(1).expect("kept text").shown {
        Shown::Waiting { next } => next.lines,
        Shown::Ready { shown } | Shown::Rewriting { shown, .. } => shown.laid.lines,
    };
    assert_eq!(initial_lines, 1);

    assert!(matches!(kept.text.rewrap(RewrapText { text, wrap: Wrap::At { width: 70.0 } }, other), Owned::NotOwner));
    assert!(matches!(
        kept.text.rewrap(RewrapText { text, wrap: Wrap::At { width: 0.0 } }, owner),
        Owned::Mine(Err(TextRefused::Wrap))
    ));
    assert!(matches!(
        kept.text.rewrap(RewrapText { text, wrap: Wrap::At { width: 70.0 } }, owner),
        Owned::Mine(Ok(()))
    ));

    let wrapped_lines = match &kept.text.made.get(1).expect("kept text").shown {
        Shown::Waiting { next } | Shown::Rewriting { next, .. } => next.lines,
        Shown::Ready { shown } => shown.laid.lines,
    };
    assert!(wrapped_lines > 1, "narrower wrap width must break into multiple lines, got {wrapped_lines}");

    // Subsequent WriteText keeps the updated wrap width.
    let write = WriteText { text, runs: vec![Run::new(text!("one two three four five six"), Colour::WHITE)] };
    assert!(matches!(kept.text.write(&write, owner), Owned::Mine(Ok(_))));
    let after_write_lines = match &kept.text.made.get(1).expect("kept text").shown {
        Shown::Waiting { next } | Shown::Rewriting { next, .. } => next.lines,
        Shown::Ready { shown } => shown.laid.lines,
    };
    assert!(after_write_lines > 1, "write after rewrap must retain updated wrap width");

    // Refresh with noop gpu exercises Built::new / Built::rewrite cleanly.
    let _ = kept.ready_texts((&device, &queue));
}

#[test]
fn colour_only_write_and_ellipsis_rewrap_update_in_place() {
    use crate::text::{Align, CreateText, Font, Outline, RewrapText, Run, TextId, TextRefused, Wrap, WriteText};

    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    let owner = ActorId::new(1);
    let label = text!("Read workspace/example/src/panels/inspector/mod.rs");
    let (made, _) = kept
        .text
        .text(CreateText {
            font: Font::Sans,
            size: 14.0,
            runs: vec![Run::new(label.clone(), Colour::WHITE)],
            wrap: Wrap::MiddleEllipsis { width: 140.0 },
            align: Align::Left,
            outline: Outline::None,
        })
        .expect("middle-ellipsis text created");
    kept.text.made.keep(1, owner, made);
    let text = TextId { id: 1 };

    let blue = Colour::opaque(0.2, 0.5, 1.0);
    let write = WriteText { text, runs: vec![Run::new(label, blue)] };
    assert!(matches!(kept.text.write(&write, owner), Owned::Mine(Ok(ref missing)) if missing.is_empty()));
    let all_blue = match &kept.text.made.get(1).expect("kept text").shown {
        Shown::Waiting { next } | Shown::Rewriting { next, .. } => next.glyphs.iter().all(|g| g.colour == blue),
        Shown::Ready { shown } => shown.laid.glyphs.iter().all(|g| g.colour == blue),
    };
    assert!(all_blue, "colour-only write must recolour every glyph in place");

    assert!(matches!(
        kept.text.rewrap(RewrapText { text, wrap: Wrap::Ellipsis { width: -5.0 } }, owner),
        Owned::Mine(Err(TextRefused::Wrap))
    ));
    assert!(matches!(
        kept.text.rewrap(RewrapText { text, wrap: Wrap::Ellipsis { width: 100.0 } }, owner),
        Owned::Mine(Ok(()))
    ));
    let width_after = match &kept.text.made.get(1).expect("kept text").shown {
        Shown::Waiting { next } | Shown::Rewriting { next, .. } => next.width,
        Shown::Ready { shown } => shown.laid.width,
    };
    assert!(width_after <= 100.0, "rewrapped ellipsis text must fit within 100px: got {width_after}");

    let _ = kept.ready_texts((&device, &queue));
}

#[test]
fn update_text_restyles_and_coalesces_in_place_with_atomic_validation() {
    use crate::text::{Align, CreateText, Font, Outline, Run, TextId, TextRefused, UpdateText, Wrap};

    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    let owner = ActorId::new(1);
    let other = ActorId::new(2);
    let runs = vec![Run::new(text!("alpha beta gamma delta epsilon"), Colour::WHITE)];
    let (made, _) = kept
        .text
        .text(CreateText {
            font: Font::Sans,
            size: 14.0,
            runs,
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
        })
        .expect("initial text created");
    kept.text.made.keep(1, owner, made);
    let text = TextId { id: 1 };

    // Non-owner is refused.
    let bad_owner = UpdateText { text, size: Some(18.0), runs: None, wrap: None, align: None, outline: None };
    assert!(matches!(kept.text.update(&bad_owner, other), Owned::NotOwner));

    // Atomic validation: invalid outline against the new size refuses and leaves size/wrap untouched.
    let bad_outline = UpdateText {
        text,
        size: Some(20.0),
        runs: None,
        wrap: Some(Wrap::At { width: 80.0 }),
        align: Some(Align::Centre),
        outline: Some(Outline::Of { width: 99.0, colour: Colour::BLACK }),
    };
    assert!(matches!(kept.text.update(&bad_outline, owner), Owned::Mine(Err(TextRefused::Outline))));
    let still = kept.text.made.get(1).expect("kept text");
    assert_eq!(still.size, 14.0);
    assert_eq!(still.wrap, Wrap::None);
    assert_eq!(still.align, Align::Left);
    assert_eq!(still.outline, Outline::None);

    // Coalesced size + wrap + align + outline + runs update succeeds in one pass.
    let green = Colour::opaque(0.1, 0.8, 0.3);
    let coalesced = UpdateText {
        text,
        size: Some(18.0),
        runs: Some(vec![Run::new(text!("one two three four five six"), green)]),
        wrap: Some(Wrap::At { width: 80.0 }),
        align: Some(Align::Right),
        outline: Some(Outline::Of { width: 1.0, colour: Colour::BLACK }),
    };
    assert!(matches!(kept.text.update(&coalesced, owner), Owned::Mine(Ok(_))));
    let updated = kept.text.made.get(1).expect("kept text");
    assert_eq!(updated.size, 18.0);
    assert_eq!(updated.align, Align::Right);
    assert_eq!(updated.outline, Outline::Of { width: 1.0, colour: Colour::BLACK });
    let lines = match &updated.shown {
        Shown::Waiting { next } | Shown::Rewriting { next, .. } => next.lines,
        Shown::Ready { shown } => shown.laid.lines,
    };
    assert!(lines > 1, "coalesced wrap must break into multiple lines, got {lines}");

    // Outline-only update succeeds cleanly and leaves layout intact.
    let outline_only =
        UpdateText { text, size: None, runs: None, wrap: None, align: None, outline: Some(Outline::None) };
    assert!(matches!(kept.text.update(&outline_only, owner), Owned::Mine(Ok(ref missing)) if missing.is_empty()));
    assert_eq!(kept.text.made.get(1).expect("kept text").outline, Outline::None);

    let _ = kept.ready_texts((&device, &queue));
}

#[test]
fn wanted_tracks_only_dirty_texts_and_recovers_after_failed_batch_or_atlas_repack() {
    // Catches `wanted()` rescanning every live waiting text on each CreateText / WriteText / RewrapText / UpdateText /
    // Render (O(N^2) during text bursts), marking dirty on no-op or refused edits, or failing to re-request glyphs
    // after an ungenerated batch or an atlas repack eviction.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = (&device, &queue);
    let mut state = kept(&device);

    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    let first = made(&mut state, MAKER, "ab", 20.0);
    assert_eq!(state.text.pending_wanted, PendingWanted::Texts(vec![first.id]));

    let Some((_, Generating::Text { batch })) = state.text.wanted() else {
        panic!("a and b are wanted");
    };
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);
    assert!(state.text.wanted().is_none(), "draining leaves no clean waiting text to rescan");

    // A failed glyph batch schedules a full rescan so waiting texts re-request their glyphs.
    state.text.ungenerated(batch);
    assert_eq!(state.text.pending_wanted, PendingWanted::All);
    generated(&mut state, gpu);
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    // Bursting many texts whose glyphs are already in the atlas marks only each new text and drains to Clean.
    for _ in 0..200 {
        let id = made(&mut state, MAKER, "ab", 20.0);
        assert_eq!(state.text.pending_wanted, PendingWanted::Texts(vec![id.id]));
        assert!(state.text.wanted().is_none());
        assert_eq!(state.text.pending_wanted, PendingWanted::Clean);
    }

    // Refused and no-op writes leave pending_wanted Clean; an accepted write marks only the written text.
    let refused = WriteText { text: first, runs: vec![Run::new(text!("cd"), Colour::WHITE)] };
    assert!(matches!(state.text.write(&refused, OTHER), Owned::NotOwner));
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    let noop = WriteText { text: first, runs: vec![Run::new(text!("ab"), Colour::WHITE)] };
    assert!(matches!(state.text.write(&noop, MAKER), Owned::Mine(Ok(_))));
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    let accepted = WriteText { text: first, runs: vec![Run::new(text!("cd"), Colour::WHITE)] };
    assert!(matches!(state.text.write(&accepted, MAKER), Owned::Mine(Ok(_))));
    assert_eq!(state.text.pending_wanted, PendingWanted::Texts(vec![first.id]));
    generated(&mut state, gpu);
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    // Rewrap and UpdateText mark dirty only when layout actually changes.
    let same_wrap = RewrapText { text: first, wrap: Wrap::None };
    assert!(matches!(state.text.rewrap(same_wrap, MAKER), Owned::Mine(Ok(()))));
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    let changed_wrap = RewrapText { text: first, wrap: Wrap::At { width: 120.0 } };
    assert!(matches!(state.text.rewrap(changed_wrap, MAKER), Owned::Mine(Ok(()))));
    assert_eq!(state.text.pending_wanted, PendingWanted::Texts(vec![first.id]));
    assert!(state.text.wanted().is_none());
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    let outline_only = UpdateText {
        text: first,
        size: None,
        runs: None,
        wrap: None,
        align: None,
        outline: Some(Outline::Of { width: 1.0, colour: Colour::BLACK }),
    };
    assert!(matches!(state.text.update(&outline_only, MAKER), Owned::Mine(Ok(_))));
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    let changed_runs = UpdateText {
        text: first,
        size: None,
        runs: Some(vec![Run::new(text!("ef"), Colour::WHITE)]),
        wrap: None,
        align: None,
        outline: None,
    };
    assert!(matches!(state.text.update(&changed_runs, MAKER), Owned::Mine(Ok(_))));
    assert_eq!(state.text.pending_wanted, PendingWanted::Texts(vec![first.id]));
    generated(&mut state, gpu);
    assert_eq!(state.text.pending_wanted, PendingWanted::Clean);

    // An atlas repack that evicts an older glyph schedules a rescan so the lost text requests it again.
    let mut small = kept(&device);
    small.text = Texts::new(&device, 64, small.picker.layout(), faces());
    let field_of = |side| Field { width: side, height: side, left: 0, top: 0, ink: Ink::Field };
    let filled = vec![0u8; 40 * 40 * 4];

    let old = made(&mut small, MAKER, "a", 20.0);
    let old_placed = placed_text(&mut small, &device, (MAKER, old), Vec2::ZERO);
    assert_eq!(small.listed(main_list(&[old_placed]), MAKER), Ok(()));
    let Some((_, Generating::Text { batch })) = small.text.wanted() else {
        panic!("a is wanted");
    };
    assert_eq!(small.text.generated(gpu, batch, &[field_of(40)], &filled), Vec::new());
    small.text.refresh(gpu);
    small.text.mark_drawn(&small.lists);

    // Stop drawing `old` and draw `newer` on a later render so repacking drops `a` to make room for `b`.
    let newer = made(&mut small, MAKER, "b", 20.0);
    let newer_placed = placed_text(&mut small, &device, (MAKER, newer), Vec2::ZERO);
    assert_eq!(small.listed(main_list(&[newer_placed]), MAKER), Ok(()));
    small.text.mark_drawn(&small.lists);
    let Some((_, Generating::Text { batch })) = small.text.wanted() else {
        panic!("b is wanted");
    };
    assert_eq!(small.text.generated(gpu, batch, &[field_of(40)], &filled), Vec::new());
    assert_eq!(small.text.pending_wanted, PendingWanted::All);
    small.text.refresh(gpu);
    let Some((wanted, Generating::Text { .. })) = small.text.wanted() else {
        panic!("evicted glyph a on live text is re-requested after repack");
    };
    assert_eq!(wanted.glyphs.len(), 1);
    assert_eq!(small.text.batches.last().map(|batched| batched.keys.as_slice()), Some(keys_of(&small, "a").as_slice()));
}

#[test]
fn geometric_triangles_and_common_symbols_emit_no_missing_glyph_warnings_in_sans_or_mono() {
    // Catches `Texts::text` logging missing-glyph warnings (`unlogged`) or resolving `.notdef` glyphs for common UI
    // disclosure triangles and symbols in `Font::Sans` and `Font::Mono`.
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut state = kept(&device);
    let sample = "▾ ▸ ▴ ◂ ▼ ▶ ◀ ✓ ✗ • … → ← ↔ ● ○ ⌘";

    for font in [Font::Sans, Font::Mono] {
        let create = CreateText {
            font,
            size: 16.0,
            runs: vec![Run::new(Str::copy_str(sample), Colour::WHITE)],
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
        };
        let Ok((made, unlogged)) = state.text.text(create) else {
            panic!("{font:?} text creation should succeed");
        };
        assert!(unlogged.is_empty(), "{font:?} logged missing glyphs: {unlogged:?}");
        let Shown::Waiting { next } = &made.shown else {
            panic!("new text starts waiting on its laid-out glyphs");
        };
        assert!(
            next.glyphs.iter().all(|glyph| glyph.glyph != crate::font::GlyphId::MISSING),
            "{font:?} resolved a `.notdef` glyph"
        );
    }
}

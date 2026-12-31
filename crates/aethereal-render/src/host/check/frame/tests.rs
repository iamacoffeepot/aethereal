//! A frame's check, and its builder: what WebGPU would refuse as the frame is drawn is refused as it is made, and the
//! builder builds what the check lets through.

use super::*;
use crate::effect::{EffectId, MadeEffect};
use crate::frame::builder::FrameBuilder;
use crate::frame::builder::{Effect, Float, Onto, Uint, depth, samples, scale};
use crate::frame::{Attachment, Frame, TargetSpec};
use crate::host::check::dispatch::Use;
use crate::host::check::placement::{Fits, KeptTexture, Reads, Texture3dInfo};
use crate::instances::InstancesId;
use crate::mesh::{MeshId, VertexLayout};
use crate::pass::Compute;
use crate::pass::{Pass, PassName};
use crate::placement::{Bind, JoinRefused, Resource};
use crate::program::BindingKind;
use crate::storage::StorageId;
use crate::texture::{Texture3dId, TextureFormat, TextureId};
use crate::uniforms::UniformsId;
use aethereal_data::Plain;
use aethereal_data::{Budget, from_bytes};

/// The window opened `nth`, as a host's window capability numbers it.
fn window(nth: u64) -> WindowId {
    let Ok(window) = from_bytes(&nth.to_le_bytes(), &mut Budget::new(8)) else {
        panic!("a window's id is its number");
    };

    window
}

/// The effect that glazes a target of floats with one of whole numbers onto the window, binding uniforms of 16 bytes.
const GLAZE: ProgramId = ProgramId { id: 7 };
/// The effect that blurs a target of floats into another.
const BLUR: ProgramId = ProgramId { id: 8 };
/// The effect that draws a sky into a target of floats, reading nothing.
const SKY: ProgramId = ProgramId { id: 9 };
/// The effect that lays one target of floats over another onto the window.
const LAY: ProgramId = ProgramId { id: 10 };
/// Uniforms of 16 bytes.
const TINT: UniformsId = UniformsId { id: 4 };
/// The longest side of a texture the test's GPU makes.
const LONGEST: u32 = 2048;

/// What a test keeps: the window [`window`] `0`, of `Bgra8`; [`GLAZE`]; [`BLUR`]; [`SKY`]; [`LAY`]; and [`TINT`].
struct Kept {
    glaze: (Vec<Read>, Vec<Binding>),
    blur: Vec<Read>,
}

impl Kept {
    fn new() -> Self {
        let tint = Binding { group: 1, binding: 0, kind: BindingKind::Uniform { bytes: 16 } };

        Self { glaze: (vec![Read::Float, Read::Uint], vec![tint]), blur: vec![Read::Float] }
    }
}

impl Finds for Kept {
    fn pass(&self, _: Frame, _: PassName) -> Result<Fits, JoinRefused> {
        Err(JoinRefused::Frame)
    }

    fn program(&self, _: ProgramId) -> Option<Reads<'_>> {
        None
    }

    fn mesh(&self, _: MeshId) -> Option<&VertexLayout> {
        None
    }

    fn instances(&self, _: InstancesId) -> Option<&VertexLayout> {
        None
    }

    fn uniforms(&self, id: UniformsId) -> Option<u32> {
        (id == TINT).then_some(16)
    }

    fn storage(&self, _: StorageId) -> Option<u64> {
        None
    }

    fn texture(&self, _: TextureId) -> Option<KeptTexture> {
        None
    }

    fn drawn_by(&self, _: TextureId) -> Option<u64> {
        None
    }

    fn reads(&self) -> Vec<(u64, u64)> {
        Vec::new()
    }

    fn uses(&self, _: StorageId) -> Vec<Use> {
        Vec::new()
    }

    fn texture_3d_uses(&self, _: Texture3dId) -> Vec<Use> {
        Vec::new()
    }

    fn texture_3d(&self, _: Texture3dId) -> Option<Texture3dInfo> {
        None
    }
}

impl Holds for Kept {
    fn window(&self, window: WindowId) -> Option<ColourFormat> {
        (window == self::window(0)).then_some(ColourFormat::Bgra8)
    }

    fn longest(&self) -> u32 {
        LONGEST
    }

    fn effect(&self, id: ProgramId) -> Option<EffectReads<'_>> {
        let (reads, bindings, colour) = match id {
            GLAZE => (self.glaze.0.as_slice(), self.glaze.1.as_slice(), ColourFormat::Bgra8),
            BLUR => (self.blur.as_slice(), [].as_slice(), ColourFormat::Rgba16Float),
            SKY => ([].as_slice(), [].as_slice(), ColourFormat::Rgba16Float),
            LAY => ([Read::Float, Read::Float].as_slice(), [].as_slice(), ColourFormat::Bgra8),
            _ => return None,
        };

        Some(EffectReads { reads, bindings, shape: Shape::flat(colour) })
    }
}

/// Passes named by types, as actors name them.
macro_rules! passes {
    ($($name:ident $kind:literal),*) => {$(
        #[derive(Plain)]
        #[kind(name = $kind)]
        struct $name;

        impl Pass for $name {}
    )*};
}

passes!(Surfaces "aether.test.surfaces", Splats "aether.test.splats", Glaze "aether.test.glaze", Blur "aether.test.blur", Ids "aether.test.ids", Simulate "aether.test.simulate", Sky "aether.test.sky", Floor "aether.test.floor", Rims "aether.test.rims", Lay "aether.test.lay");

/// [`GLAZE`], as the builder takes it.
fn glaze() -> EffectId<(Float, Uint)> {
    let made = MadeEffect { program: GLAZE, reads: vec![Read::Float, Read::Uint] };
    let Some(glaze) = EffectId::of(&made) else {
        panic!("the glaze reads floats and whole numbers");
    };

    glaze
}

/// A target holding `kind`, of the end's size.
const fn full(kind: TargetKind) -> TargetSpec {
    TargetSpec { kind, size: crate::frame::TargetSize::Scaled(Scale::Full), samples: Samples::One }
}

/// The glaze bound to [`TINT`].
fn tinted() -> Vec<Bind> {
    vec![Bind { group: 1, binding: 0, to: Resource::Uniforms(TINT) }]
}

/// A frame onto the window: surfaces drawn into whole numbers, writing depth; splats drawn into floats, tested against
/// it; and the glaze of both onto the window.
fn frame() -> CreateFrame {
    let mut frame = FrameBuilder::on(Ends::Window(window(0)));
    let (ids, depth) = frame.draw(Surfaces, Uint, scale::Full, samples::One, depth::Write, ());
    let splats = frame.draw(Splats, Float, scale::Full, samples::One, depth::Test(&depth), ());
    let Ok(create) = frame.finish(Glaze, Effect::new(&glaze(), (splats, ids)).bound(tinted())) else {
        panic!("the frame's passes are of types of their own");
    };

    create
}

#[test]
fn the_builder_describes_each_pass_over_the_targets_it_returned() {
    // Catches a pass described over a target other than the one its handle names, a depth written where it is
    // tested, a load that keeps what was never drawn, and an effect reading its targets out of order.
    let expected = CreateFrame {
        ends: Ends::Window(window(0)),
        targets: vec![full(TargetKind::Uint), full(TargetKind::Depth), full(TargetKind::Float)],
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(0))],
                depth: DepthUse::Write(Target::Texture(1)),
                reads: Vec::new(),
            }),
            PassSpec::of::<Splats>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(2))],
                depth: DepthUse::Test(Target::Texture(1)),
                reads: Vec::new(),
            }),
            PassSpec::of::<Glaze>(Does::Effect {
                program: GLAZE,
                reads: vec![Target::Texture(2), Target::Texture(0)],
                into: Target::End,
                bindings: tinted(),
            }),
        ],
    };

    assert_eq!(frame(), expected);
    assert_eq!(check(&frame(), &Kept::new()), Ok(()));
}

#[test]
fn the_builder_refuses_two_passes_of_one_type_before_anything_is_sent() {
    // Catches a frame whose placements would join one of two passes of a name, whichever the renderer found first.
    let mut frame = FrameBuilder::on(Ends::Window(window(0)));
    let (ids, depth) = frame.draw(Surfaces, Uint, scale::Full, samples::One, depth::Write, ());
    let splats = frame.draw(Surfaces, Float, scale::Full, samples::One, depth::Test(&depth), ());

    assert_eq!(frame.finish(Glaze, Effect::new(&glaze(), (splats, ids))), Err(FrameRefused::Repeated { pass: 1 }));
}

#[test]
fn a_frame_drawing_over_kept_targets_keeps_what_its_draws_left() {
    // Catches a draw over a target described as cleared, which would draw on black what the passes before drew.
    let mut frame = FrameBuilder::on(Ends::Window(window(0)));
    let (scene, depth) = frame.draw(Surfaces, Float, scale::Full, samples::One, depth::Write, ());
    let scene = frame.draw_over(Splats, scene, depth::Test(&depth), ());
    let blur = MadeEffect { program: BLUR, reads: vec![Read::Float] };
    let Some(blur) = EffectId::<(Float,)>::of(&blur) else {
        panic!("the blur reads floats");
    };
    let blurred = frame.effect(Blur, Effect::new(&blur, (scene,)), Float, scale::Full);
    let ids = frame.draw(Ids, Uint, scale::Full, samples::One, depth::Off, ());
    let Ok(create) = frame.finish(Glaze, Effect::new(&glaze(), (blurred, ids)).bound(tinted())) else {
        panic!("the frame's passes are of types of their own");
    };

    let over = Does::Draw {
        into: vec![Attachment::keep(Target::Texture(0))],
        depth: DepthUse::Test(Target::Texture(1)),
        reads: Vec::new(),
    };
    assert_eq!(create.passes[1].does, over);
    assert_eq!(check(&create, &Kept::new()), Ok(()));
}

#[test]
fn a_frame_begins_with_an_effect_that_reads_nothing() {
    // Catches an effect reading nothing described as reading something, and the check refusing it as the first pass,
    // which no earlier pass wrote for: what it draws into is its own, begun from black.
    let mut frame = FrameBuilder::on(Ends::Window(window(0)));
    let sky = MadeEffect { program: SKY, reads: Vec::new() };
    let Some(sky) = EffectId::<()>::of(&sky) else {
        panic!("the sky reads nothing");
    };
    let sky = frame.effect(Sky, Effect::new(&sky, ()), Float, scale::Full);
    let scene = frame.draw_over(Splats, sky, depth::Off, ());
    let ids = frame.draw(Ids, Uint, scale::Full, samples::One, depth::Off, ());
    let Ok(create) = frame.finish(Glaze, Effect::new(&glaze(), (scene, ids)).bound(tinted())) else {
        panic!("the frame's passes are of types of their own");
    };

    let begun = Does::Effect { program: SKY, reads: Vec::new(), into: Target::Texture(0), bindings: Vec::new() };
    assert_eq!(create.passes[0].does, begun);
    assert_eq!(check(&create, &Kept::new()), Ok(()));
}

/// [`frame`], with `change` made to it.
fn changed(change: impl FnOnce(&mut CreateFrame)) -> CreateFrame {
    let mut frame = frame();
    change(&mut frame);

    frame
}

/// What the check answers `frame` of its pass `pass`, refused for `why`.
const fn refused(pass: u32, why: PassRefused) -> Result<(), FrameRefused> {
    Err(FrameRefused::Pass { pass, why })
}

#[test]
fn a_frame_on_no_window_without_passes_or_not_ending_on_its_end_is_refused() {
    // Catches a frame on a window nothing draws to, one that draws nothing, two passes a placement could not tell
    // apart, two whose GPU times a person could not, a pass of a frame on a window that takes the name of the
    // interface pass the renderer adds after it, and a frame whose end nothing writes, which shows what the window
    // last held.
    let kept = Kept::new();
    let elsewhere = changed(|frame| frame.ends = Ends::Window(window(1)));
    let empty = changed(|frame| frame.passes.clear());
    let repeated = changed(|frame| frame.passes[1].name = frame.passes[0].name);
    let relabelled = changed(|frame| frame.passes[1].label = frame.passes[0].label.clone());
    let interface = changed(|frame| frame.passes[1].name = PassName::of::<Interface>());
    let unended = changed(|frame| {
        frame.passes.pop();
    });

    assert_eq!(check(&elsewhere, &kept), Err(FrameRefused::Window));
    assert_eq!(check(&empty, &kept), Err(FrameRefused::Empty));
    assert_eq!(check(&repeated, &kept), Err(FrameRefused::Repeated { pass: 1 }));
    assert_eq!(check(&relabelled, &kept), Err(FrameRefused::Repeated { pass: 1 }));
    assert_eq!(check(&interface, &kept), Err(FrameRefused::Repeated { pass: 1 }));
    assert_eq!(check(&unended, &kept), Err(FrameRefused::Unended));
}

#[test]
fn a_pass_using_a_target_the_frame_has_not_or_of_the_other_sort_is_refused() {
    // Catches a target past the last one, colour drawn into depth, and depth that is colour: each is a texture the
    // pass cannot be begun with.
    let kept = Kept::new();
    let past = changed(|frame| {
        frame.passes[0].does =
            Does::Draw { into: vec![Attachment::clear(Target::Texture(9))], depth: DepthUse::Off, reads: Vec::new() }
    });
    let into_depth = changed(|frame| {
        frame.passes[0].does =
            Does::Draw { into: vec![Attachment::clear(Target::Texture(1))], depth: DepthUse::Off, reads: Vec::new() }
    });
    let colour_depth = changed(|frame| {
        frame.passes[0].does = Does::Draw {
            into: vec![Attachment::clear(Target::Texture(0))],
            depth: DepthUse::Write(Target::Texture(2)),
            reads: Vec::new(),
        };
    });
    let depth_past = changed(|frame| {
        frame.passes[0].does = Does::Draw {
            into: vec![Attachment::clear(Target::Texture(0))],
            depth: DepthUse::Write(Target::Texture(9)),
            reads: Vec::new(),
        };
    });

    assert_eq!(check(&past, &kept), refused(0, PassRefused::Target));
    assert_eq!(check(&into_depth, &kept), refused(0, PassRefused::Colour));
    assert_eq!(check(&colour_depth, &kept), refused(0, PassRefused::Depth));
    assert_eq!(check(&depth_past, &kept), refused(0, PassRefused::Target));
}

#[test]
fn a_pass_reading_keeping_or_testing_what_no_earlier_pass_wrote_is_refused() {
    // Catches order unchecked: a pass reading a target a later pass writes would read what the frame before left, or
    // nothing.
    let kept = Kept::new();
    let tests_first = changed(|frame| frame.passes.swap(0, 1));
    let keeps_first = changed(|frame| {
        frame.passes[0].does = Does::Draw {
            into: vec![Attachment::keep(Target::Texture(0))],
            depth: DepthUse::Write(Target::Texture(1)),
            reads: Vec::new(),
        };
    });
    let reads_unwritten = changed(|frame| {
        frame.passes.remove(1);
    });

    assert_eq!(check(&tests_first, &kept), refused(0, PassRefused::Unwritten));
    assert_eq!(check(&keeps_first, &kept), refused(0, PassRefused::Unwritten));
    assert_eq!(check(&reads_unwritten, &kept), refused(1, PassRefused::Unwritten));
}

/// [`frame`] with its glaze's reads `reads`.
fn reading(reads: Vec<Target>) -> CreateFrame {
    changed(|frame| {
        if let Does::Effect { reads: read, .. } = &mut frame.passes[2].does {
            *read = reads;
        }
    })
}

#[test]
fn an_effect_reading_the_end_itself_or_other_kinds_than_it_was_made_for_is_refused() {
    // Catches an effect bound a texture it draws into, which WebGPU refuses as the pass is begun, the end read, which
    // nothing binds, and reads that are not the effect's, which its bind group would not fit.
    let kept = Kept::new();
    let end = reading(vec![Target::End, Target::Texture(0)]);
    let swapped = reading(vec![Target::Texture(0), Target::Texture(2)]);
    let fewer = reading(vec![Target::Texture(2)]);
    let none = reading(Vec::new());
    let sky_reading = changed(|frame| {
        frame.passes[2].does = Does::Effect {
            program: SKY,
            reads: vec![Target::Texture(0)],
            into: Target::Texture(2),
            bindings: Vec::new(),
        };
    });
    let itself = changed(|frame| {
        frame.passes[2].does = Does::Effect {
            program: BLUR,
            reads: vec![Target::Texture(2)],
            into: Target::Texture(2),
            bindings: Vec::new(),
        };
        frame.passes.push(PassSpec::of::<Blur>(frame.passes[1].does.clone()));
    });

    assert_eq!(check(&end, &kept), refused(2, PassRefused::End));
    assert_eq!(check(&swapped, &kept), refused(2, PassRefused::Reads));
    assert_eq!(check(&fewer, &kept), refused(2, PassRefused::Reads));
    assert_eq!(check(&none, &kept), refused(2, PassRefused::Reads));
    assert_eq!(check(&sky_reading, &kept), refused(2, PassRefused::Reads));
    assert_eq!(check(&itself, &kept), refused(2, PassRefused::Itself));
}

#[test]
fn an_effect_released_made_for_another_shape_or_bound_otherwise_is_refused() {
    // Catches an effect drawn into a target of another format than its pipeline's, or with a bind group short of what
    // it binds: WebGPU refuses each as the pass draws it.
    let kept = Kept::new();
    let effect = |program: ProgramId, bindings: Vec<Bind>| {
        changed(move |frame| {
            if let Does::Effect { program: drawn, bindings: bound, .. } = &mut frame.passes[2].does {
                (*drawn, *bound) = (program, bindings);
            }
        })
    };
    let released = effect(ProgramId { id: 99 }, tinted());
    let unbound = effect(GLAZE, Vec::new());
    let other_shape = changed(|frame| {
        frame.passes[2].does =
            Does::Effect { program: BLUR, reads: vec![Target::Texture(2)], into: Target::End, bindings: Vec::new() };
    });

    assert_eq!(check(&released, &kept), refused(2, PassRefused::Effect));
    assert_eq!(
        check(&unbound, &kept),
        refused(2, PassRefused::Bindings { why: JoinRefused::Unbound { group: 1, binding: 0 } })
    );
    assert_eq!(check(&other_shape, &kept), refused(2, PassRefused::Shape));
}

#[test]
fn each_pass_is_shaped_by_what_it_draws_into() {
    // Catches a pass shaped by the window where it draws into a target, or with depth it does not hold: programs made
    // for it would not join it, or would be refused as it draws.
    let frame = frame();
    let shape = |into: Target, depth: DepthUse| frame.shape(into, depth, EndFormat::Colour(ColourFormat::Bgra8));

    assert_eq!(
        shape(Target::Texture(0), DepthUse::Write(Target::Texture(1))),
        Shape::with_depth(ColourFormat::R32Uint)
    );
    assert_eq!(
        shape(Target::Texture(2), DepthUse::Test(Target::Texture(1))),
        Shape::with_depth(ColourFormat::Rgba16Float)
    );
    assert_eq!(shape(Target::End, DepthUse::Off), Shape::flat(ColourFormat::Bgra8));
}

#[test]
fn a_compute_pass_draws_into_nothing_and_never_ends_a_frame() {
    // Catches a compute pass taken as writing a target, which would let a later pass keep or read what nothing drew,
    // or a frame let end on one, which would show what the window last held: a forged one must fail as the builder,
    // whose `finish` takes a pass that writes the end, would never build it.
    let mut built = FrameBuilder::on(Ends::Window(window(0)));
    built.compute(Simulate, ());
    let (ids, depth) = built.draw(Surfaces, Uint, scale::Full, samples::One, depth::Write, ());
    let splats = built.draw(Splats, Float, scale::Full, samples::One, depth::Test(&depth), ());
    let Ok(built) = built.finish(Glaze, Effect::new(&glaze(), (splats, ids)).bound(tinted())) else {
        panic!("the frame's passes are of types of their own");
    };
    let compute = PassSpec::of::<Simulate>(Does::Compute { reads: Vec::new() });
    let last = changed(|frame| frame.passes.push(compute.clone()));
    let kept_over_compute = changed(|frame| {
        frame.passes.insert(0, compute.clone());
        frame.passes[1].does = Does::Draw {
            into: vec![Attachment::keep(Target::Texture(0))],
            depth: DepthUse::Write(Target::Texture(1)),
            reads: Vec::new(),
        };
    });
    let kept = Kept::new();

    assert_eq!(built.passes[0], compute);
    assert_eq!(check(&built, &kept), Ok(()));
    assert_eq!(check(&last, &kept), Err(FrameRefused::Unended));
    assert_eq!(check(&kept_over_compute, &kept), refused(1, PassRefused::Unwritten));
    assert_eq!(check(&CreateFrame::own(window(0)), &kept), Ok(()));
}

#[test]
fn a_compute_pass_reads_what_any_pass_of_its_frame_writes_and_no_other_target() {
    // Catches the depth the last `Render` left refused to a compute pass that begins the frame, as a draw is refused what
    // no earlier pass wrote; and let through, a target no pass ever writes, a depth of four samples, the end, or a
    // target the frame has not, each read as zeros for good or refused by WebGPU as the frame is made.
    let culled = |reads: Vec<Target>, change: fn(&mut CreateFrame)| {
        changed(|frame| {
            frame.passes.insert(0, PassSpec::of::<Simulate>(Does::Compute { reads }));
            change(frame);
        })
    };
    let kept = Kept::new();
    let (ids, depth) = (Target::Texture(0), Target::Texture(1));
    let unwritten = |frame: &mut CreateFrame| {
        frame.targets.push(TargetSpec {
            kind: TargetKind::Depth,
            size: crate::frame::TargetSize::Scaled(Scale::Full),
            samples: Samples::One,
        });
    };
    let sampled = |frame: &mut CreateFrame| {
        frame.targets.push(TargetSpec {
            kind: TargetKind::Depth,
            size: crate::frame::TargetSize::Scaled(Scale::Full),
            samples: Samples::Four,
        });
        frame.targets.push(TargetSpec {
            kind: TargetKind::Float,
            size: crate::frame::TargetSize::Scaled(Scale::Full),
            samples: Samples::Four,
        });
        let rims = Does::Draw {
            into: vec![Attachment::clear(Target::Texture(4))],
            depth: DepthUse::Write(Target::Texture(3)),
            reads: Vec::new(),
        };
        frame.passes.insert(1, PassSpec::of::<Compute>(rims));
    };

    assert_eq!(check(&culled(vec![depth, ids], |_| {}), &kept), Ok(()));
    assert_eq!(check(&culled(vec![Target::Texture(3)], unwritten), &kept), refused(0, PassRefused::Unwritten));
    assert_eq!(check(&culled(vec![Target::Texture(3)], sampled), &kept), refused(0, PassRefused::ReadsSamples));
    assert_eq!(check(&culled(vec![Target::Texture(4)], sampled), &kept), Ok(()), "the four samples are read resolved");
    assert_eq!(check(&culled(vec![Target::End], |_| {}), &kept), refused(0, PassRefused::End));
    assert_eq!(check(&culled(vec![Target::Texture(9)], |_| {}), &kept), refused(0, PassRefused::Target));
}

#[test]
fn a_compute_pass_binds_what_the_last_cycle_left_after_what_this_one_wrote_in_the_order_given() {
    // Catches the last cycle's targets bound ahead of those `compute` was given, or in the order of the frame's targets,
    // which the shader would read each other's in place of when they are of one kind, with nothing to refuse it.
    let mut built = FrameBuilder::on(Ends::Window(window(0)));
    let (ids, depth) = built.draw(Surfaces, Uint, scale::Full, samples::One, depth::Write, ());
    let cull = built.compute(Simulate, (depth, ids));
    let (splats, over) = built.draw(Splats, Float, scale::Full, samples::One, depth::Write, ());
    built.reads_last(cull, (over,));
    built.reads_last(cull, (splats,));
    let Ok(built) = built.finish(Glaze, Effect::new(&glaze(), (splats, ids)).bound(tinted())) else {
        panic!("each target is read once, and the last cycle's before a pass writes them");
    };
    let reads = [1, 0, 3, 2].map(Target::Texture).to_vec();

    assert_eq!(built.passes[1].does, Does::Compute { reads });
    assert_eq!(check(&built, &Kept::new()), Ok(()));
}

#[test]
fn reading_the_last_cycle_of_a_target_already_written_or_one_target_twice_or_in_another_frame_s_pass_is_refused() {
    // Catches a pass told to read what the last cycle left quietly reading this cycle's drawing, as an earlier pass wrote
    // the target, its colour or its depth; one target bound twice, by one call or by two, and by a description sent whole;
    // and another builder's pass taken for the one at its place, so what it was to read is lost or read by another.
    let finished = |frame: FrameBuilder| frame.finish(Glaze, Onto(depth::Off, ())).map(drop);
    let drawn = |frame: &mut FrameBuilder| frame.draw(Surfaces, Uint, scale::Full, samples::One, depth::Write, ());
    let started = || FrameBuilder::on(Ends::Window(window(0)));

    let mut after_colour = started();
    let (ids, _) = drawn(&mut after_colour);
    let cull = after_colour.compute(Simulate, ());
    after_colour.reads_last(cull, (ids,));
    let mut after_depth = started();
    let (_, depth) = drawn(&mut after_depth);
    let cull = after_depth.compute(Simulate, ());
    after_depth.reads_last(cull, (depth,));
    let mut twice = started();
    let cull = twice.compute(Simulate, ());
    let (_, depth) = drawn(&mut twice);
    twice.reads_last(cull, (depth,));
    twice.reads_last(cull, (depth,));
    let mut onto_draw = started();
    let (_, depth) = drawn(&mut onto_draw);
    onto_draw.reads_last(cull, (depth,));
    let mut onto_other = started();
    onto_other.compute(Compute, ());
    let (_, depth) = drawn(&mut onto_other);
    onto_other.reads_last(cull, (depth,));
    let forged = changed(|frame| {
        let reads = vec![Target::Texture(1); 2];
        frame.passes.insert(0, PassSpec::of::<Simulate>(Does::Compute { reads }));
    });

    assert_eq!(finished(after_colour), refused(1, PassRefused::Overwritten));
    assert_eq!(finished(after_depth), refused(1, PassRefused::Overwritten));
    assert_eq!(finished(twice), refused(0, PassRefused::ReadsTwice));
    assert_eq!(finished(onto_draw), refused(0, PassRefused::NotCompute));
    assert_eq!(finished(onto_other), refused(0, PassRefused::NotCompute));
    assert_eq!(check(&forged, &Kept::new()), refused(0, PassRefused::ReadsTwice));
}

/// A frame onto a texture `width` by `height`: one pass drawing into it.
fn onto_texture(width: u32, height: u32) -> CreateFrame {
    let frame = FrameBuilder::on(Ends::Texture { size: Size { width, height }, format: TextureFormat::Rgba8 });
    let Ok(create) = frame.finish(Surfaces, Onto(depth::Off, ())) else {
        panic!("a frame of one pass is of types of its own");
    };

    create
}

#[test]
fn a_frame_onto_a_texture_of_a_size_the_gpu_makes_is_made() {
    // Catches a texture frame's size left unchecked, which WebGPU refuses as the texture is made, or checked against
    // a bound one side short.
    let kept = Kept::new();

    assert_eq!(check(&onto_texture(64, 64), &kept), Ok(()));
    assert_eq!(check(&onto_texture(LONGEST, 1), &kept), Ok(()));
    assert_eq!(check(&onto_texture(0, 64), &kept), Err(FrameRefused::Size { width: 0, height: 64, most: LONGEST }));
    assert_eq!(
        check(&onto_texture(64, LONGEST + 1), &kept),
        Err(FrameRefused::Size { width: 64, height: LONGEST + 1, most: LONGEST })
    );
}

/// A frame onto a texture of `format`: the sky, made for floats, drawn into it.
fn sky_onto(format: TextureFormat) -> CreateFrame {
    let frame = FrameBuilder::on(Ends::Texture { size: Size { width: 64, height: 64 }, format });
    let sky = MadeEffect { program: SKY, reads: Vec::new() };
    let Some(sky) = EffectId::<()>::of(&sky) else {
        panic!("the sky reads nothing");
    };
    let Ok(create) = frame.finish(Sky, Effect::new(&sky, ())) else {
        panic!("a frame of one pass is of types of their own");
    };

    create
}

#[test]
fn the_pass_that_writes_a_texture_end_is_shaped_by_the_end_s_format() {
    // Catches a texture end drawn in one format whatever format it was asked in: an effect made for floats would be
    // refused the float end it fits, or let draw into an end of bytes, which WebGPU refuses as it draws.
    let kept = Kept::new();

    assert_eq!(check(&sky_onto(TextureFormat::Rgba16Float), &kept), Ok(()));
    assert_eq!(check(&sky_onto(TextureFormat::Rgba8), &kept), refused(0, PassRefused::Shape));
}

#[test]
fn only_the_owner_of_a_window_s_main_frame_replaces_it() {
    // Catches a window's main frame replaced by whoever asks last, which would show whichever actor's mail came
    // last, or its owner refused its own replacement.
    let (owner, other) = (ActorId::new(1), ActorId::new(2));

    assert_eq!(may_replace(None, other), Ok(()));
    assert_eq!(may_replace(Some(owner), owner), Ok(()));
    assert_eq!(may_replace(Some(owner), other), Err(FrameRefused::Owned { owner }));
}

#[test]
fn a_scale_divides_each_side_of_the_end_rounding_up_to_at_least_a_pixel() {
    // Catches a side divided rounding down, which loses an odd end's last column and makes a target of no pixels
    // of an end narrower than its divisor, which WebGPU refuses as the target is made.
    let end = Size { width: 1281, height: 7 };

    assert_eq!(end.scaled(Scale::Full), end);
    assert_eq!(end.scaled(Scale::Half), Size { width: 641, height: 4 });
    assert_eq!(end.scaled(Scale::Quarter), Size { width: 321, height: 2 });
    assert_eq!(end.scaled(Scale::Eighth), Size { width: 161, height: 1 });
    assert_eq!(Size::PIXEL.scaled(Scale::Eighth), Size::PIXEL);
    assert_eq!(Size { width: 16, height: 8 }.scaled(Scale::Eighth), Size { width: 2, height: 1 });
}

/// A frame onto the window at reduced resolution: surfaces drawn at half size, writing a depth of that size, splats
/// over them tested against it, the blur of them into a quarter-size target, and the glaze of the blur and of ids
/// drawn at the end's size onto the window.
fn reduced() -> CreateFrame {
    let mut frame = FrameBuilder::on(Ends::Window(window(0)));
    let (scene, depth) = frame.draw(Surfaces, Float, scale::Half, samples::One, depth::Write, ());
    let scene = frame.draw_over(Splats, scene, depth::Test(&depth), ());
    let blur = MadeEffect { program: BLUR, reads: vec![Read::Float] };
    let Some(blur) = EffectId::<(Float,)>::of(&blur) else {
        panic!("the blur reads floats");
    };
    let blurred = frame.effect(Blur, Effect::new(&blur, (scene,)), Float, scale::Quarter);
    let ids = frame.draw(Ids, Uint, scale::Full, samples::One, depth::Off, ());
    let Ok(create) = frame.finish(Glaze, Effect::new(&glaze(), (blurred, ids)).bound(tinted())) else {
        panic!("the frame's passes are of types of their own");
    };

    create
}

#[test]
fn the_builder_gives_each_target_the_scale_of_the_pass_that_draws_it() {
    // Catches a target described at the end's size whatever scale it was drawn at, and a depth written at another
    // scale than the colour drawn beside it, which WebGPU refuses as the pass begins.
    let scales: Vec<(TargetKind, crate::frame::TargetSize)> =
        reduced().targets.iter().map(|target| (target.kind, target.size)).collect();

    assert_eq!(
        scales,
        vec![
            (TargetKind::Float, crate::frame::TargetSize::Scaled(Scale::Half)),
            (TargetKind::Depth, crate::frame::TargetSize::Scaled(Scale::Half)),
            (TargetKind::Float, crate::frame::TargetSize::Scaled(Scale::Quarter)),
            (TargetKind::Uint, crate::frame::TargetSize::Scaled(Scale::Full)),
        ]
    );
    assert_eq!(check(&reduced(), &Kept::new()), Ok(()));
}

#[test]
fn a_pass_whose_depth_is_of_another_scale_than_its_colour_is_refused() {
    // Catches a forged frame whose pass draws into a target of one size with a depth of another, which WebGPU
    // refuses as the pass begins, at `Render`: a frame that is made can be drawn.
    let kept = Kept::new();
    let writes_full_depth = {
        let mut frame = reduced();
        frame.targets[1].size = crate::frame::TargetSize::Scaled(Scale::Full);
        frame
    };
    let tests_quarter_depth = {
        let mut frame = reduced();
        frame.targets.push(TargetSpec {
            kind: TargetKind::Depth,
            size: crate::frame::TargetSize::Scaled(Scale::Quarter),
            samples: Samples::One,
        });
        frame.passes[1].does = Does::Draw {
            into: vec![Attachment::keep(Target::Texture(0))],
            depth: DepthUse::Test(Target::Texture(4)),
            reads: Vec::new(),
        };
        frame
    };
    let onto_end_at_half = {
        let mut frame = reduced();
        let onto = Does::Draw {
            into: vec![Attachment::clear(Target::End)],
            depth: DepthUse::Test(Target::Texture(1)),
            reads: Vec::new(),
        };
        frame.passes.push(PassSpec::of::<Sky>(onto));
        frame
    };

    assert_eq!(check(&writes_full_depth, &kept), refused(0, PassRefused::DepthScale));
    assert_eq!(check(&tests_quarter_depth, &kept), refused(1, PassRefused::DepthScale));
    assert_eq!(check(&onto_end_at_half, &kept), refused(5, PassRefused::DepthScale));
}

/// A frame onto the window: a floor drawn into floats of one sample, writing depth; rims drawn into floats of four
/// samples with a depth of their own, reading the floor's; and the rims laid over the floor onto the window.
fn rims() -> CreateFrame {
    let made = MadeEffect { program: LAY, reads: vec![Read::Float, Read::Float] };
    let Some(lay) = EffectId::<(Float, Float)>::of(&made) else {
        panic!("the lay reads two targets of floats");
    };
    let mut frame = FrameBuilder::on(Ends::Window(window(0)));
    let (floor, under) = frame.draw(Floor, Float, scale::Full, samples::One, depth::Write, ());
    let (rims, _) = frame.draw(Rims, Float, scale::Full, samples::Four, depth::Write, (under,));
    let Ok(create) = frame.finish(Lay, Effect::new(&lay, (floor, rims))) else {
        panic!("the frame's passes are of types of their own");
    };

    create
}

/// [`rims`], with `change` made to it.
fn rims_changed(change: impl FnOnce(&mut CreateFrame)) -> CreateFrame {
    let mut frame = rims();
    change(&mut frame);

    frame
}

#[test]
fn the_builder_describes_a_draw_into_four_samples_reading_a_depth_an_earlier_pass_wrote() {
    // Catches a target's samples dropped from its description, a depth written at other samples than the colour
    // beside it, and a draw's reads described out of order or not at all.
    let four = |kind| TargetSpec { kind, size: crate::frame::TargetSize::Scaled(Scale::Full), samples: Samples::Four };
    let targets =
        vec![full(TargetKind::Float), full(TargetKind::Depth), four(TargetKind::Float), four(TargetKind::Depth)];
    let drawn = Does::Draw {
        into: vec![Attachment::clear(Target::Texture(2))],
        depth: DepthUse::Write(Target::Texture(3)),
        reads: vec![Target::Texture(1)],
    };

    assert_eq!(rims().targets, targets);
    assert_eq!(rims().passes[1].does, drawn);
    assert_eq!(check(&rims(), &Kept::new()), Ok(()));
}

#[test]
fn a_pass_of_colour_and_depth_of_other_samples_or_whole_numbers_or_an_effect_of_four_is_refused() {
    // Catches what WebGPU refuses as a pass is begun or a texture made: a colour and a depth of other counts of
    // samples, whole numbers of four, drawn or named by no pass, and an effect's one triangle drawn into four samples.
    let kept = Kept::new();
    let depth_of_one = rims_changed(|frame| frame.targets[3].samples = Samples::One);
    let colour_of_one = rims_changed(|frame| frame.targets[2].samples = Samples::One);
    let whole = changed(|frame| frame.targets[0].samples = Samples::Four);
    let unnamed = changed(|frame| {
        frame.targets.push(TargetSpec {
            kind: TargetKind::Uint,
            size: crate::frame::TargetSize::Scaled(Scale::Full),
            samples: Samples::Four,
        });
    });
    let effect = rims_changed(|frame| {
        let made = Does::Effect { program: SKY, reads: Vec::new(), into: Target::Texture(2), bindings: Vec::new() };
        frame.passes[1].does = made;
    });

    assert_eq!(check(&depth_of_one, &kept), refused(1, PassRefused::Samples));
    assert_eq!(check(&colour_of_one, &kept), refused(1, PassRefused::Samples));
    assert_eq!(check(&whole, &kept), refused(0, PassRefused::Samples));
    assert_eq!(check(&unnamed, &kept), refused(0, PassRefused::Samples));
    assert_eq!(check(&effect, &kept), refused(1, PassRefused::Samples));
}

#[test]
fn a_pass_reading_a_depth_of_four_samples_is_refused() {
    // Catches a depth of four samples bound as a texture to read, which WebGPU resolves to none and binds only as
    // another kind of texture: by a draw, or by an effect.
    let kept = Kept::new();
    let drawn = rims_changed(|frame| {
        let over = PassSpec::of::<Splats>(Does::Draw {
            into: vec![Attachment::keep(Target::Texture(0))],
            depth: DepthUse::Off,
            reads: vec![Target::Texture(3)],
        });
        frame.passes.insert(2, over);
    });
    let effect = rims_changed(|frame| {
        let Does::Effect { reads, .. } = &mut frame.passes[2].does else {
            panic!("the last pass is the lay");
        };
        reads[1] = Target::Texture(3);
    });

    assert_eq!(check(&drawn, &kept), refused(2, PassRefused::ReadsSamples));
    assert_eq!(check(&effect, &kept), refused(2, PassRefused::ReadsSamples));
}

#[test]
fn a_draw_reading_its_own_targets_the_end_or_what_no_earlier_pass_wrote_is_refused() {
    // Catches a draw's reads checked less than an effect's: a target it draws into or a depth it tests or writes,
    // which WebGPU refuses bound while the pass draws it; the end, which nothing reads; one past the last; and one a
    // later pass writes, which would be read as the frame before left it.
    let kept = Kept::new();
    let reading = |reads: Vec<Target>| {
        rims_changed(|frame| {
            let Does::Draw { reads: drawn, .. } = &mut frame.passes[1].does else {
                panic!("the rims are drawn");
            };
            *drawn = reads;
        })
    };

    assert_eq!(check(&reading(vec![Target::Texture(2)]), &kept), refused(1, PassRefused::Itself));
    assert_eq!(check(&reading(vec![Target::Texture(3)]), &kept), refused(1, PassRefused::Itself));
    assert_eq!(check(&reading(vec![Target::End]), &kept), refused(1, PassRefused::End));
    assert_eq!(check(&reading(vec![Target::Texture(9)]), &kept), refused(1, PassRefused::Target));
    let early = rims_changed(|frame| {
        let Does::Draw { reads, .. } = &mut frame.passes[0].does else {
            panic!("the floor is drawn");
        };
        *reads = vec![Target::Texture(2)];
    });
    assert_eq!(check(&early, &kept), refused(0, PassRefused::Unwritten));
}

#[test]
fn compute_only_frame_accepts_compute_passes_and_refuses_targets_or_draw_passes() {
    // Catches `Ends::Compute` requiring a trailing draw pass, accepting targets with no end size, or allowing draw
    // passes inside a compute-only frame.
    let kept = Kept::new();

    let mut builder = FrameBuilder::compute_only();
    builder.compute(Compute, ());
    builder.compute(Splats, ());
    let valid = builder.finish_compute();
    let Ok(create) = valid else {
        panic!("two compute passes finish cleanly: {valid:?}");
    };
    assert_eq!(check(&create, &kept), Ok(()));

    assert_eq!(FrameBuilder::compute_only().finish_compute(), Err(FrameRefused::Empty));

    let mut repeated = FrameBuilder::compute_only();
    repeated.compute(Compute, ());
    repeated.compute(Compute, ());
    assert_eq!(repeated.finish_compute(), Err(FrameRefused::Repeated { pass: 1 }));

    let with_targets = CreateFrame {
        ends: Ends::Compute,
        targets: vec![TargetSpec {
            kind: TargetKind::Float,
            size: crate::frame::TargetSize::Scaled(Scale::Full),
            samples: Samples::One,
        }],
        passes: vec![PassSpec::of::<Compute>(Does::Compute { reads: Vec::new() })],
    };
    assert_eq!(check(&with_targets, &kept), Err(FrameRefused::Targets));

    let with_draw = CreateFrame {
        ends: Ends::Compute,
        targets: Vec::new(),
        passes: vec![
            PassSpec::of::<Compute>(Does::Compute { reads: Vec::new() }),
            PassSpec::of::<Splats>(Does::Draw {
                into: vec![Attachment::clear(Target::End)],
                depth: DepthUse::Off,
                reads: Vec::new(),
            }),
        ],
    };
    assert_eq!(check(&with_draw, &kept), Err(FrameRefused::Pass { pass: 1, why: PassRefused::ComputeOnly }));
}

#[test]
fn depth_only_pass_writes_depth16_and_refuses_missing_or_colour_target() {
    // Catches depth-only passes missing a depth target (`DepthUse::Off`), targeting a colour target, testing an
    // unwritten depth target, or reading their own depth target, and verifies `Depth16` produces a `Depth16Unorm`
    // depth-only shape.
    use crate::frame::builder::Depth16;
    use crate::shape::DepthFormat;

    let mut kept = Kept::new();
    kept.glaze = (vec![Read::Depth], Vec::new());
    let lit = EffectId::<(Depth16,)>::of(&MadeEffect { program: GLAZE, reads: vec![Read::Depth] })
        .unwrap_or_else(|| panic!("depth effect id"));

    let mut builder = FrameBuilder::on(Ends::Window(window(0)));
    let shadow = builder.depth(Surfaces, Depth16, scale::Full, samples::One, ());
    let built = builder.finish(Glaze, Effect::new(&lit, (shadow,)));
    let Ok(create) = built else {
        panic!("depth-only shadow frame builds: {built:?}");
    };
    assert_eq!(check(&create, &kept), Ok(()));
    assert_eq!(
        create.depth_only_shape(DepthUse::Write(Target::Texture(0)), EndFormat::Colour(ColourFormat::Bgra8)),
        Shape::depth_only(DepthFormat::Depth16Unorm)
    );

    let mut no_depth = create.clone();
    no_depth.passes[0].does = Does::Depth { depth: DepthUse::Off, reads: Vec::new() };
    assert_eq!(check(&no_depth, &kept), refused(0, PassRefused::Depth));

    let mut colour_as_depth = create.clone();
    colour_as_depth.targets[0].kind = TargetKind::Float;
    assert_eq!(check(&colour_as_depth, &kept), refused(0, PassRefused::Depth));

    let mut unwritten = create.clone();
    unwritten.passes[0].does = Does::Depth { depth: DepthUse::Test(Target::Texture(0)), reads: Vec::new() };
    assert_eq!(check(&unwritten, &kept), refused(0, PassRefused::Unwritten));

    let mut reads_self = create;
    reads_self.passes[0].does =
        Does::Depth { depth: DepthUse::Write(Target::Texture(0)), reads: vec![Target::Texture(0)] };
    assert_eq!(check(&reads_self, &kept), refused(0, PassRefused::Itself));
}

#[test]
fn mrt_draw_pass_refuses_out_of_range_duplicate_mismatched_scale_or_mismatched_samples_targets() {
    // Catches empty or >4 MRT attachment lists, duplicate attachment targets in one pass, mixed target scales, and
    // mixed sample counts slipping past frame::check into WebGPU render-pass validation.
    let kept = Kept::new();
    let end_only = PassSpec::of::<Splats>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Off,
        reads: Vec::new(),
    });

    // 0 targets refused.
    let empty_into = CreateFrame {
        ends: Ends::Window(window(0)),
        targets: Vec::new(),
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Draw { into: Vec::new(), depth: DepthUse::Off, reads: Vec::new() }),
            end_only.clone(),
        ],
    };
    assert_eq!(check(&empty_into, &kept), refused(0, PassRefused::Targets));

    // 5 targets (> MAX_COLOUR_TARGETS) refused.
    let five_targets = vec![full(TargetKind::Float); 5];
    let five_into = CreateFrame {
        ends: Ends::Window(window(0)),
        targets: five_targets,
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Draw {
                into: (0..5).map(|i| Attachment::clear(Target::Texture(i))).collect(),
                depth: DepthUse::Off,
                reads: Vec::new(),
            }),
            end_only.clone(),
        ],
    };
    assert_eq!(check(&five_into, &kept), refused(0, PassRefused::Targets));

    // Duplicate colour target in one pass refused.
    let dup = CreateFrame {
        ends: Ends::Window(window(0)),
        targets: vec![full(TargetKind::Float)],
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(0)), Attachment::clear(Target::Texture(0))],
                depth: DepthUse::Off,
                reads: Vec::new(),
            }),
            end_only.clone(),
        ],
    };
    assert_eq!(check(&dup, &kept), refused(0, PassRefused::DuplicateTarget));

    // Mixed scale across colour targets in one pass refused.
    let mixed_scale = CreateFrame {
        ends: Ends::Window(window(0)),
        targets: vec![
            TargetSpec {
                kind: TargetKind::Float,
                size: crate::frame::TargetSize::Scaled(Scale::Full),
                samples: Samples::One,
            },
            TargetSpec {
                kind: TargetKind::Rgba8,
                size: crate::frame::TargetSize::Scaled(Scale::Half),
                samples: Samples::One,
            },
        ],
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(0)), Attachment::clear(Target::Texture(1))],
                depth: DepthUse::Off,
                reads: Vec::new(),
            }),
            end_only.clone(),
        ],
    };
    assert_eq!(check(&mixed_scale, &kept), refused(0, PassRefused::TargetScale));

    // Mixed sample count across colour targets in one pass refused.
    let mixed_samples = CreateFrame {
        ends: Ends::Window(window(0)),
        targets: vec![
            TargetSpec {
                kind: TargetKind::Float,
                size: crate::frame::TargetSize::Scaled(Scale::Full),
                samples: Samples::One,
            },
            TargetSpec {
                kind: TargetKind::Rgba8,
                size: crate::frame::TargetSize::Scaled(Scale::Full),
                samples: Samples::Four,
            },
        ],
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(0)), Attachment::clear(Target::Texture(1))],
                depth: DepthUse::Off,
                reads: Vec::new(),
            }),
            end_only,
        ],
    };
    assert_eq!(check(&mixed_samples, &kept), refused(0, PassRefused::Samples));
}

#[test]
fn depth_ending_frame_checks_format_size_passes_and_shape() {
    // Catches `Ends::Depth` accepting `DepthFormat::None`, missing size bounds, allowing colour writes or effects onto
    // a depth end, allowing `Target::End` depth writes on a colour frame, or reporting the wrong depth-only shape.
    use crate::frame::builder::OntoDepth;

    let kept = Kept::new();
    let size = Size { width: 64, height: 64 };

    for format in [DepthFormat::Depth32Float, DepthFormat::Depth16Unorm] {
        let Ok(frame) = FrameBuilder::on(Ends::Depth { size, format }).finish(Surfaces, OntoDepth(())) else {
            panic!("depth-ending frame builds for {format:?}");
        };
        assert!(frame.targets.is_empty());
        assert_eq!(check(&frame, &kept), Ok(()));
        assert_eq!(
            frame.depth_only_shape(DepthUse::Write(Target::End), EndFormat::Depth(format)),
            Shape::depth_only(format)
        );
    }

    let built = |ends| {
        FrameBuilder::on(ends).finish(Surfaces, OntoDepth(())).unwrap_or_else(|why| panic!("builder builds: {why:?}"))
    };

    // `DepthFormat::None` is refused as an invalid depth-end format.
    let none_format = built(Ends::Depth { size, format: DepthFormat::None });
    assert_eq!(check(&none_format, &kept), Err(FrameRefused::Format));

    // Zero or oversized dimensions are refused.
    let zero = built(Ends::Depth { size: Size { width: 0, height: 64 }, format: DepthFormat::Depth32Float });
    assert_eq!(check(&zero, &kept), Err(FrameRefused::Size { width: 0, height: 64, most: kept.longest() }));

    // Multi-pass depth-ending frame: write `Target::End` then test/draw over `Target::End` succeeds, while testing
    // before writing is refused as `Unwritten`.
    let two_pass = CreateFrame {
        ends: Ends::Depth { size, format: DepthFormat::Depth32Float },
        targets: Vec::new(),
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Depth { depth: DepthUse::Write(Target::End), reads: Vec::new() }),
            PassSpec::of::<Splats>(Does::Depth { depth: DepthUse::Test(Target::End), reads: Vec::new() }),
        ],
    };
    assert_eq!(check(&two_pass, &kept), Ok(()));

    let unwritten_end = CreateFrame {
        ends: Ends::Depth { size, format: DepthFormat::Depth32Float },
        targets: Vec::new(),
        passes: vec![PassSpec::of::<Surfaces>(Does::Depth { depth: DepthUse::Test(Target::End), reads: Vec::new() })],
    };
    assert_eq!(check(&unwritten_end, &kept), refused(0, PassRefused::Unwritten));

    // Colour draw or effect onto a depth end is refused with `PassRefused::Colour`.
    let colour_onto_depth = CreateFrame {
        ends: Ends::Depth { size, format: DepthFormat::Depth32Float },
        targets: Vec::new(),
        passes: vec![PassSpec::of::<Surfaces>(Does::Draw {
            into: vec![Attachment::clear(Target::End)],
            depth: DepthUse::Off,
            reads: Vec::new(),
        })],
    };
    assert_eq!(check(&colour_onto_depth, &kept), refused(0, PassRefused::Colour));

    // Depth-only pass writing `Target::End` on a colour frame is refused with `PassRefused::Depth`.
    let depth_onto_colour = built(Ends::Texture { size, format: TextureFormat::Rgba8 });
    assert_eq!(check(&depth_onto_colour, &kept), refused(0, PassRefused::Depth));
}

#[test]
fn fixed_target_size_validates_bounds_and_same_pass_size_matching() {
    // Catches a `TargetSize::Fixed` target bypassing the `1..=max_texture_dimension_2d` bounds check or a draw pass
    // combining mismatched fixed/scaled colour and depth attachments that WebGPU would reject at render time.
    let kept = Kept::new();
    let fixed_size = Size { width: 128, height: 64 };
    let depth_pass =
        PassSpec::of::<Surfaces>(Does::Depth { depth: DepthUse::Write(Target::Texture(0)), reads: Vec::new() });
    let main_pass = PassSpec::of::<Splats>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Off,
        reads: vec![Target::Texture(0)],
    });
    let valid = CreateFrame {
        ends: Ends::Window(window(0)),
        targets: vec![TargetSpec {
            kind: TargetKind::Depth,
            size: crate::frame::TargetSize::Fixed(fixed_size),
            samples: Samples::One,
        }],
        passes: vec![depth_pass.clone(), main_pass.clone()],
    };
    assert_eq!(check(&valid, &kept), Ok(()));

    for bad in [
        Size { width: 0, height: 64 },
        Size { width: 64, height: 0 },
        Size { width: kept.longest() + 1, height: 64 },
        Size { width: 64, height: kept.longest() + 1 },
    ] {
        let mut frame = valid.clone();
        frame.targets[0].size = crate::frame::TargetSize::Fixed(bad);
        assert_eq!(
            check(&frame, &kept),
            Err(FrameRefused::Size { width: bad.width, height: bad.height, most: kept.longest() }),
        );
    }

    // Matching fixed colour + fixed depth in one pass succeeds; mismatched fixed dimensions or fixed vs scaled fails.
    let fixed_draw = |colour_size, depth_size| CreateFrame {
        ends: Ends::Texture { size: Size { width: 32, height: 32 }, format: TextureFormat::Rgba8 },
        targets: vec![
            TargetSpec { kind: TargetKind::Float, size: colour_size, samples: Samples::One },
            TargetSpec { kind: TargetKind::Depth, size: depth_size, samples: Samples::One },
        ],
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(0))],
                depth: DepthUse::Write(Target::Texture(1)),
                reads: Vec::new(),
            }),
            PassSpec::of::<Splats>(Does::Draw {
                into: vec![Attachment::clear(Target::End)],
                depth: DepthUse::Off,
                reads: vec![Target::Texture(0)],
            }),
        ],
    };
    assert_eq!(
        check(
            &fixed_draw(crate::frame::TargetSize::Fixed(fixed_size), crate::frame::TargetSize::Fixed(fixed_size),),
            &kept,
        ),
        Ok(()),
    );
    assert_eq!(
        check(
            &fixed_draw(
                crate::frame::TargetSize::Fixed(fixed_size),
                crate::frame::TargetSize::Fixed(Size { width: 64, height: 64 }),
            ),
            &kept,
        ),
        Err(FrameRefused::Pass { pass: 0, why: PassRefused::DepthScale }),
    );
    assert_eq!(
        check(
            &fixed_draw(crate::frame::TargetSize::Fixed(fixed_size), crate::frame::TargetSize::Scaled(Scale::Full),),
            &kept,
        ),
        Err(FrameRefused::Pass { pass: 0, why: PassRefused::DepthScale }),
    );

    // Mismatched MRT colour targets (fixed vs scaled or two different fixed sizes) are refused with `TargetScale`.
    let mrt_mismatch = CreateFrame {
        ends: Ends::Texture { size: Size { width: 32, height: 32 }, format: TextureFormat::Rgba8 },
        targets: vec![
            TargetSpec {
                kind: TargetKind::Float,
                size: crate::frame::TargetSize::Fixed(Size { width: 64, height: 64 }),
                samples: Samples::One,
            },
            TargetSpec {
                kind: TargetKind::Rgba8,
                size: crate::frame::TargetSize::Fixed(Size { width: 32, height: 32 }),
                samples: Samples::One,
            },
        ],
        passes: vec![
            PassSpec::of::<Surfaces>(Does::Draw {
                into: vec![Attachment::clear(Target::Texture(0)), Attachment::clear(Target::Texture(1))],
                depth: DepthUse::Off,
                reads: Vec::new(),
            }),
            PassSpec::of::<Splats>(Does::Draw {
                into: vec![Attachment::clear(Target::End)],
                depth: DepthUse::Off,
                reads: vec![Target::Texture(0)],
            }),
        ],
    };
    assert_eq!(check(&mrt_mismatch, &kept), Err(FrameRefused::Pass { pass: 0, why: PassRefused::TargetScale }),);
}

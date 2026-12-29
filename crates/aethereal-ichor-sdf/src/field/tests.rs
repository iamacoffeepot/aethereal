use super::*;
use crate::samples::{Samples, bare, last};
use crate::{
    BoneId, Expression, ExpressionId, Form, FormRefused, MaterialId, NodeChange, NodeId, SdfNode, Shape, Solid, Stroke,
};
use aethereal_data::{Digest, text};
use std::vec;
use std::vec::Vec;

fn field(form: &Form) -> FormField {
    FormField::new(form, form.solids[0].node).unwrap_or_else(|refused| panic!("a sound form: {refused:?}"))
}

fn paint(material: u16, ink: f32) -> Paint {
    Paint { material: MaterialId(material), pigment: [200, 120, 40, 255], ink }
}

fn limb(from: Vec3, to: Vec3, radius: f32, bone: u16) -> SdfNode {
    let shape = Shape::RoundCone { from, to, from_radius_meters: radius, to_radius_meters: radius };
    SdfNode::Shape { shape, paint: paint(bone, 0.0), bone: BoneId(bone) }
}

fn one_solid(nodes: Vec<SdfNode>) -> Form {
    Form { solids: vec![Solid::new(last(&nodes))], nodes, ..bare() }
}

/// An elbow bent by a right angle: an upper arm of bone 0 and a forearm of bone 1.
fn elbow(blend_meters: f32) -> Form {
    one_solid(vec![
        limb(Vec3::new(0.0, 0.3, 0.0), Vec3::ZERO, 0.05, 0),
        limb(Vec3::ZERO, Vec3::new(0.3, 0.0, 0.0), 0.04, 1),
        SdfNode::Join { left: NodeId(0), right: NodeId(1), blend_meters },
    ])
}

fn pull(sample: &Sample, bone: u16) -> f32 {
    sample.influences.bones().iter().find(|(held, _)| held.0 == bone).map_or(0.0, |(_, pull)| *pull)
}

#[test]
fn the_pulls_of_every_point_of_a_random_form_sum_to_one() {
    // Catches a weight lost or counted twice as it is handed back through joins, cuts, strokes, and hard edges; a
    // number that is none; and a sample whose distance is not the field's.
    let mut samples = Samples::new(4);
    let mut scratch = FormScratch::default();
    let mut shared = 0_u32;
    for _ in 0..200 {
        let field = field(&samples.form());
        for _ in 0..100 {
            let at = samples.place(0.8);
            let sample = field.sample(at, &mut scratch);
            let bones = sample.influences.bones();
            let sum = bones.iter().map(|(_, pull)| pull).sum::<f32>() + sample.influences.rest();

            assert!((sum - 1.0).abs() < 1e-5, "{sum} at {at:?}");
            assert!(bones.iter().all(|(_, pull)| pull.is_finite() && *pull > 0.0), "{bones:?}");
            assert!(bones.windows(2).all(|pair| pair[0].1 >= pair[1].1), "{bones:?}");
            assert!((0.0..=1.0).contains(&sample.paint.ink));
            assert!(sample.distance.is_finite());
            assert_eq!(sample.distance.to_bits(), field.distance(at, &mut scratch).to_bits());
            shared += u32::from(bones.len() > 2);
        }
    }

    assert!(shared > 1000, "only {shared} points were pulled by three bones");
}

#[test]
fn a_field_keeps_within_its_box_and_its_steepness() {
    // Catches a box that leaves out what a blend or a strip adds, which the extraction would cut open, and a
    // steepness below the field's, by which it would skip a cell that the surface passes through.
    let mut samples = Samples::new(5);
    let mut scratch = FormScratch::default();
    let mut within = 0_u32;
    for _ in 0..200 {
        let field = field(&samples.form());
        for _ in 0..200 {
            let at = samples.place(0.9);
            let near = at + samples.place(0.01);
            let distance = field.distance(at, &mut scratch);
            let change = (field.distance(near, &mut scratch) - distance).abs();
            let inside = distance < 0.0;

            assert!(!inside || field.bounds().contains_point(at), "{at:?} is solid, outside {:?}", field.bounds());
            assert!(change <= field.steepness() * (near - at).length() + 1e-6, "{change} from {at:?} to {near:?}");
            within += u32::from(inside);
        }
    }

    assert!(within > 500, "only {within} points were solid");
}

#[test]
fn a_bone_s_pull_is_how_much_its_shape_moves_the_surface() {
    // Catches a chain rule that hands a share to the wrong side or skips a join: a bone's shapes are swelled by a
    // little, and the surface must come out by its pull of that.
    let swell = 1.0 / 1024.0;
    let joints = [Vec3::ZERO, Vec3::new(0.2, 0.05, 0.0), Vec3::new(0.35, 0.2, 0.05), Vec3::new(0.3, 0.4, 0.0)];
    let arm = |swelled: u16| {
        let limb = |bone: u16, from: usize, to: usize| {
            let radius = 0.05
                + if bone == swelled {
                    swell
                } else {
                    0.0
                };
            limb(joints[from], joints[to], radius, bone)
        };
        field(&one_solid(vec![
            limb(0, 0, 1),
            limb(1, 1, 2),
            SdfNode::Join { left: NodeId(0), right: NodeId(1), blend_meters: 0.12 },
            limb(2, 2, 3),
            limb(0, 3, 0),
            SdfNode::Join { left: NodeId(3), right: NodeId(4), blend_meters: 0.1 },
            SdfNode::Join { left: NodeId(5), right: NodeId(2), blend_meters: 0.15 },
        ]))
    };
    let still = arm(u16::MAX);
    let mut scratch = FormScratch::default();
    let mut samples = Samples::new(6);
    for bone in 0..3 {
        let swelled = arm(bone);
        for _ in 0..500 {
            let at = samples.place(0.5);
            let sample = still.sample(at, &mut scratch);
            let moved = (sample.distance - swelled.distance(at, &mut scratch)) / swell;

            assert!((moved - pull(&sample, bone)).abs() < 0.02, "bone {bone} at {at:?}: {moved} of {sample:?}");
        }
    }
}

/// The greatest jump in the slope of bone 1's pull along a line through a bent elbow's blend, walked in `steps`.
fn slope_jump(field: &FormField, steps: u16) -> f32 {
    let (from, to) = (Vec3::new(-0.05, 0.16, 0.03), Vec3::new(0.16, -0.05, 0.03));
    let mut scratch = FormScratch::default();
    let pulls: Vec<f32> = (0..=steps)
        .map(|step| pull(&field.sample(from.lerp(to, f32::from(step) / f32::from(steps)), &mut scratch), 1))
        .collect();
    let step = (to - from).length() / f32::from(steps);
    pulls.windows(3).map(|pulls| ((pulls[2] - pulls[1]) - (pulls[1] - pulls[0])).abs() / step).fold(0.0, f32::max)
}

#[test]
fn the_pulls_across_a_bent_elbow_have_no_jump_in_slope() {
    // Catches a blend whose shares have a corner where its band begins or its sides trade places, as the quadratic
    // smooth minimum's do: sampled twice as finely such a jump stays, and a smooth slope's change halves.
    let field = field(&elbow(0.08));
    let jumps = [100, 200, 400, 800].map(|steps| slope_jump(&field, steps));

    assert!(jumps[0] > 0.5, "the line crosses the blend: {jumps:?}");
    assert!(jumps.windows(2).all(|pair| pair[1] < 0.6 * pair[0]), "{jumps:?}");
}

#[test]
fn a_join_takes_the_heavier_side_s_material_and_mixes_ink() {
    // Catches a material taken from the first or the last shape, and ink that jumps where the material does.
    let mut form = elbow(0.08);
    for (place, ink) in [(0, 1.0), (1, 0.0)] {
        if let SdfNode::Shape { paint, .. } = &mut form.nodes[place] {
            paint.ink = ink;
        }
    }
    let field = field(&form);
    let mut scratch = FormScratch::default();
    let mut samples = Samples::new(7);
    for _ in 0..500 {
        let sample = field.sample(samples.place(0.1), &mut scratch);

        assert_eq!(sample.paint.material.0, sample.influences.bones()[0].0.0);
        assert!((sample.paint.ink - pull(&sample, 0)).abs() < 1e-6);
    }
}

#[test]
fn a_cut_and_a_stroke_shape_a_surface_and_pull_nothing() {
    // Catches a cutter that paints or pulls what it cuts, a cut that keeps what the cutter holds, and clay laid
    // inward.
    let at = Vec3::new(0.0, 0.1, 0.05);
    let ball = |bone: u16, radius: f32| limb(at, at, radius, bone);
    let strip = Stroke::Strip { from: at, to: at, width_meters: 0.1, height_meters: 0.02, sharpness: 1.0 };
    let crease = Stroke::Crease { from: at, to: at, width_meters: 0.1, depth_meters: 0.03 };
    let hollow = Stroke::Hollow { center: at, radii_meters: Vec3::splat(0.1), depth_meters: 0.04 };
    let clay = |stroke: Stroke| one_solid(vec![ball(0, 0.2), SdfNode::Clay { base: NodeId(0), stroke }]);
    let cut = one_solid(vec![
        ball(0, 0.2),
        ball(1, 0.1),
        SdfNode::Carve { from: NodeId(0), cutter: NodeId(1), blend_meters: 0.0 },
    ]);
    let expected = [(clay(strip), -0.22), (clay(crease), -0.17), (clay(hollow), -0.16), (cut, 0.1)];
    for (form, distance) in expected {
        let sample = field(&form).sample(at, &mut FormScratch::default());

        assert!((sample.distance - distance).abs() < 1e-6, "{} of {distance}: {form:?}", sample.distance);
        assert_eq!(sample.influences.bones(), [(BoneId(0), 1.0)]);
        assert_eq!(sample.paint, paint(0, 0.0));
    }
}

#[test]
fn clay_that_stands_out_of_a_shape_is_within_the_box() {
    // Catches a box taken from the shape beneath a strip, whose top the extraction would cut flat. Random strips are
    // too low, and too seldom at a form's very edge, to show it.
    let pole = Vec3::new(0.0, 0.2, 0.0);
    let stroke = Stroke::Strip { from: pole, to: pole, width_meters: 0.1, height_meters: 0.05, sharpness: 0.0 };
    let form = one_solid(vec![limb(Vec3::ZERO, Vec3::ZERO, 0.2, 0), SdfNode::Clay { base: NodeId(0), stroke }]);
    let field = field(&form);
    let top = pole + Vec3::Y * 0.03;

    assert!(field.distance(top, &mut FormScratch::default()) < 0.0);
    assert!(field.bounds().contains_point(top), "{:?}", field.bounds());
}

#[test]
fn many_joins_do_not_swell_the_box() {
    // Catches a box that grows by a part of the blend at every join, which gives the extraction a figure's worth of
    // empty cells: a line of a hundred balls has a box little wider than the ball and the one blend beside it.
    let ball = |place: u8| {
        let at = Vec3::Y * (f32::from(place) * 0.017);
        limb(at, at, 0.1, 0)
    };
    let mut nodes = vec![ball(0)];
    for place in 1..100 {
        let left = last(&nodes);
        nodes.push(ball(place));
        nodes.push(SdfNode::Join { left, right: last(&nodes), blend_meters: 0.03 });
    }
    let half = field(&one_solid(nodes)).bounds().max.x;

    assert!((0.1..0.1 + 0.03 + 1e-4).contains(&half), "{half}");
}

#[test]
fn an_expression_changes_its_nodes_and_no_others() {
    // Catches an expression read from the form's own nodes, or one that leaves its change in them.
    let mut form = elbow(0.0);
    let to = limb(Vec3::ZERO, Vec3::new(0.3, 0.0, 0.0), 0.06, 1);
    form.expressions = vec![Expression { name: text!("flex"), changes: vec![NodeChange { node: NodeId(1), to }] }];
    let flexed = FormField::expressing(&form, NodeId(2), ExpressionId(0));
    let mut scratch = FormScratch::default();
    let at = Vec3::new(0.2, 0.1, 0.0);

    let still = field(&form).distance(at, &mut scratch);
    let moved = flexed.map(|field| field.distance(at, &mut scratch));

    assert!((still - 0.06).abs() < 1e-6, "{still}");
    assert!(moved.is_ok_and(|moved| (moved - 0.04).abs() < 1e-6), "{moved:?}");
}

#[test]
fn a_field_is_refused_what_the_form_does_not_have() {
    // Catches a solid or an expression that is not there read past the end of its list, and a node the form lists as
    // no solid, whose reach nothing else has checked, given a box with no end.
    let mut form = elbow(0.0);
    let plane = Shape::HalfSpace { point: Vec3::ZERO, normal: Vec3::Y };
    form.nodes.push(SdfNode::Shape { shape: plane, paint: paint(0, 0.0), bone: BoneId(0) });
    let solid = NodeId(2);

    assert_eq!(FormField::new(&form, NodeId(4)), Err(FormRefused::Node { node: NodeId(4) }));
    assert_eq!(FormField::new(&form, NodeId(3)), Err(FormRefused::Unbounded { node: NodeId(3) }));
    let missing = ExpressionId(0);
    assert_eq!(FormField::expressing(&form, solid, missing), Err(FormRefused::Expression { expression: missing }));
}

/// Every bit of what random forms give at random points.
fn sampled_bytes() -> Vec<u8> {
    let mut samples = Samples::new(8);
    let mut scratch = FormScratch::default();
    let mut bytes = Vec::new();
    for _ in 0..40 {
        let field = field(&samples.form());
        for _ in 0..100 {
            let sample = field.sample(samples.place(0.6), &mut scratch);
            bytes.extend(sample.distance.to_bits().to_le_bytes());
            bytes.extend(sample.paint.ink.to_bits().to_le_bytes());
            bytes.extend(sample.paint.pigment);
            for (bone, pull) in sample.influences.bones() {
                bytes.extend(bone.0.to_le_bytes());
                bytes.extend(pull.to_bits().to_le_bytes());
            }
        }
    }
    bytes
}

#[test]
fn a_field_has_the_same_bits_on_every_host() {
    // Tripwire: a field is made with `f32` arithmetic and `libm` alone, so these are the bits of every host and every
    // build (ICDR-0001). A change of any shape, blend, or stroke changes them, and changes every mesh baked before it.
    let digest = Digest::of(&sampled_bytes());

    assert_eq!(std::format!("{digest}"), "fa941445de775b5850291c742d845ed6e57a016699b3b45b40e9fe503849c079");
}

#[test]
fn a_field_narrowed_to_a_region_is_the_same_there() {
    // Catches a node let go of that still pulls on the region: one a blend away, one a stroke has lifted, a cutter
    // beside the region, or a half space whose point is far off. A mesh cut region by region would crack between two.
    let mut samples = Samples::new(12);
    let mut scratch = FormScratch::default();
    let mut lighter = 0_u32;
    for _ in 0..200 {
        let whole = field(&samples.form());
        for _ in 0..40 {
            let half = Vec3::new(samples.between(0.0, 0.1), samples.between(0.0, 0.1), samples.between(0.0, 0.1));
            let region = Aabb::from_half_extents(half).translate(samples.place(0.6));
            let narrow = whole.within(region, &mut scratch);
            let inside = Vec3::new(samples.between(0.0, 1.0), samples.between(0.0, 1.0), samples.between(0.0, 1.0));
            let size = region.size();
            let chosen = region.min + Vec3::new(size.x * inside.x, size.y * inside.y, size.z * inside.z);
            for at in region.corners().into_iter().chain([chosen]) {
                assert_eq!(narrow.sample(at, &mut scratch), whole.sample(at, &mut scratch), "at {at:?} of {region:?}");
            }

            // Within the region of what is narrow already: what is searched by halves is narrowed again and again.
            let smaller = Aabb::from_half_extents(half * 0.25).translate(region.center());
            let narrower = narrow.within(smaller, &mut scratch);
            assert_eq!(narrower, whole.within(smaller, &mut scratch));
            assert!(narrower.steepness() <= narrow.steepness() && narrow.steepness() <= whole.steepness());
            lighter += u32::from(narrow.steepness() < whole.steepness());
        }
    }

    assert!(lighter > 1000, "only {lighter} regions were rid of a stroke");
}

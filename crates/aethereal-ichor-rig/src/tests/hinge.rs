//! A bone that an expression turns: an eyelid that comes down as far as the blink shows.

use super::figure::{BLINK, EYES, HEAD, HIPS, LEGS, SMILE, form, joint, posed, smiling, spec};
use crate::ground::Plane;
use crate::{Hinge, Intent, Posed, Rig, RigRefused, RigSpec};
use aethereal_ichor_sdf::{BoneId, ExpressionId, RigidPose};
use aethereal_math::{Quat, Vec3};
use core::f32::consts::PI;
use std::vec;

/// How far the lid comes down, about an axis that is not one of its parent's.
const TURN: Vec3 = Vec3::new(0.72, 0.0, 0.21);

fn lidded(expression: ExpressionId) -> RigSpec {
    let mut spec = spec();
    spec.gaze.retain(|joint| joint.bone != EYES);
    spec.hinges = vec![Hinge { bone: EYES, expression, turn: TURN }];
    spec
}

fn made(spec: &RigSpec) -> Result<Rig, RigRefused> {
    Rig::new(&form(), spec, RigidPose::IDENTITY)
}

/// How far a point of the lid is from where a turn by `weight` of the whole about its joint puts it on the head.
fn off(posed: &Posed, weight: f32) -> f32 {
    let from_joint = Vec3::new(0.0, 0.03, 0.02);
    let turned = Quat::from_axis_angle(TURN, TURN.length() * weight) * from_joint;
    let head = posed.palette[usize::from(HEAD.0)];
    let lid = posed.palette[usize::from(EYES.0)];
    (lid.point(joint(EYES) + from_joint) - head.point(joint(EYES) + turned)).length()
}

fn shows(posed: &Posed, expression: ExpressionId) -> f32 {
    posed.expressions.iter().find(|shown| shown.expression == expression).map_or(0.0, |shown| shown.weight)
}

#[test]
fn a_lid_is_down_as_far_as_its_blink_shows() -> Result<(), RigRefused> {
    // Catches a lid that comes a step behind the brow the same blink moves, or is carried on a turn of its own once the
    // blink is over, and one left on its head's look: the character blinks unasked as it walks and turns.
    let mut rig = made(&lidded(BLINK))?;
    let (mut most, mut least) = (0.0_f32, 1.0_f32);
    let walking = Intent { velocity: Vec3::X, facing: Vec3::X, ..Intent::REST };
    for _ in 0..1200 {
        rig.step(&walking, &Plane::level(0.0));
        for between in [0.3, 1.0] {
            let posed = posed(&rig, between);
            let weight = shows(&posed, BLINK);
            assert!(off(&posed, weight) < 2e-5, "{} off at {weight}", off(&posed, weight));
            (most, least) = (most.max(weight), least.min(weight));
        }
    }
    assert!(most >= 1.0 && least <= 0.0, "from {least} to {most}");
    Ok(())
}

#[test]
fn a_new_form_finds_its_lid_where_the_old_one_had_it() -> Result<(), RigRefused> {
    // Catches a refit that takes the hinge's turn for one left over, and eases it away on top of what the hinge gives.
    let spec = lidded(SMILE);
    let mut rig = made(&spec)?;
    for _ in 0..200 {
        rig.step(&smiling(0.6), &Plane::level(0.0));
    }
    let mut refitted = rig.refitted(&form(), &form(), &spec)?;
    for _ in 0..30 {
        let posed = posed(&refitted, 1.0);
        assert!((shows(&posed, SMILE) - 0.6).abs() < 1e-3);
        assert!(off(&posed, shows(&posed, SMILE)) < 2e-5);
        refitted.step(&smiling(0.6), &Plane::level(0.0));
    }
    Ok(())
}

#[test]
fn a_hinge_that_nothing_could_turn_is_refused() {
    // Catches a bone moved by a hinge and by something else, a turn past half round, whose short way is the other, and an
    // expression read past the end of the list.
    let refused = |spoil: &dyn Fn(&mut Hinge)| {
        let mut spec = lidded(BLINK);
        spoil(&mut spec.hinges[0]);
        made(&spec).err()
    };
    let missing = ExpressionId(9);

    assert_eq!(refused(&|_| {}), None);
    assert_eq!(refused(&|hinge| hinge.bone = BoneId(99)), Some(RigRefused::Bone { bone: BoneId(99) }));
    assert_eq!(refused(&|hinge| hinge.bone = HIPS), Some(RigRefused::Shared { bone: HIPS }));
    assert_eq!(refused(&|hinge| hinge.bone = LEGS[0][1]), Some(RigRefused::Shared { bone: LEGS[0][1] }));
    assert_eq!(refused(&|hinge| hinge.bone = HEAD), Some(RigRefused::Shared { bone: HEAD }), "the look turns it");
    assert_eq!(refused(&|hinge| hinge.turn = Vec3::X * (PI + 0.01)), Some(RigRefused::Number { bone: EYES }));
    assert_eq!(refused(&|hinge| hinge.turn.y = f32::NAN), Some(RigRefused::Number { bone: EYES }));
    assert_eq!(refused(&|hinge| hinge.expression = missing), Some(RigRefused::Expression { expression: missing }));
}

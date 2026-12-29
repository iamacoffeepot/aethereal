//! What a character is refused for.

use super::figure::{CAMERA, HAIR, HEAD, HIPS, LEGS, form, spec};
use crate::{Habit, Rig, RigRefused, RigSpec};
use aethereal_ichor_sdf::{BoneId, ExpressionId, FormRefused, RigidPose};
use aethereal_math::{Quat, Vec3};

fn refused(spoil: impl FnOnce(&mut RigSpec)) -> Option<RigRefused> {
    let mut spec = spec();
    spoil(&mut spec);
    Rig::new(&form(), &spec, RigidPose::IDENTITY).err()
}

#[test]
fn a_fault_is_refused_at_its_bone() {
    // Catches a fault that no check reads, which would come out as a panic or as a `NaN` in a pose.
    let missing = BoneId(99);
    let unlinked = |bone: BoneId| Some(RigRefused::Unlinked { bone });
    let number = |bone: BoneId| Some(RigRefused::Number { bone });
    let [hip, knee, ..] = LEGS[0];

    assert_eq!(refused(|_| {}), None);
    assert_eq!(refused(|spec| spec.center = missing), Some(RigRefused::Bone { bone: missing }));
    assert_eq!(refused(|spec| spec.chains[0].bones[3] = missing), Some(RigRefused::Bone { bone: missing }));
    assert_eq!(refused(|spec| spec.gaze[1].bone = missing), Some(RigRefused::Bone { bone: missing }));
    assert_eq!(refused(|spec| spec.legs[0].knee = LEGS[1][1]), unlinked(LEGS[1][1]));
    assert_eq!(refused(|spec| spec.chains[0].bones[1] = CAMERA[1]), unlinked(CAMERA[1]));
    assert_eq!(refused(|spec| spec.legs[1] = spec.legs[0]), Some(RigRefused::Shared { bone: hip }));
    assert_eq!(refused(|spec| spec.center = HAIR[0]), Some(RigRefused::Shared { bone: HAIR[0] }));
    assert_eq!(refused(|spec| spec.gaze[0].bone = knee), Some(RigRefused::Shared { bone: knee }));
    assert_eq!(refused(|spec| spec.mass_kilograms = 0.0), Some(RigRefused::Mass));
    assert_eq!(refused(|spec| spec.legs[0].toe.z = -0.06), number(hip));
    assert_eq!(refused(|spec| spec.legs[0].toe.z = 0.1), number(hip));
    assert_eq!(refused(|spec| spec.legs[0].heel.y = f32::NAN), number(hip));
    assert_eq!(refused(|spec| spec.gaze[1].share = 1.5), number(HEAD));
    assert_eq!(refused(|spec| spec.chains[0].stiffness = f32::NAN), number(HAIR[0]));
    assert_eq!(refused(|spec| spec.chains[1].damping = -0.1), number(CAMERA[0]));
}

#[test]
fn a_habit_out_of_range_is_refused() {
    // Catches a time of nothing, which a phase would be divided by, and an expression read past the end of the list.
    let habit = |habit: Habit| refused(|spec| spec.habits[0] = habit);
    let expression = ExpressionId(1);
    let missing = ExpressionId(3);

    assert_eq!(
        habit(Habit::Breath { expression: missing, cycle_nanos: 4_000_000_000, depth: 1.0 }),
        Some(RigRefused::Expression { expression: missing })
    );
    assert_eq!(
        habit(Habit::Breath { expression, cycle_nanos: 0, depth: 1.0 }),
        Some(RigRefused::Expression { expression })
    );
    assert_eq!(
        habit(Habit::Blink { expression, mean_nanos: 300_000_000, shut_nanos: 200_000_000, seed: 0 }),
        Some(RigRefused::Expression { expression })
    );
}

#[test]
fn a_bad_place_and_a_bad_form_are_refused() {
    // Catches a character stood at no place, and a form's own fault left for the baker to find.
    let turned = |rotation: Quat| Rig::new(&form(), &spec(), RigidPose { rotation, translation: Vec3::ZERO }).err();
    let mut twice = form();
    twice.skeleton.bones[1].name = twice.skeleton.bones[0].name.clone();
    let bad = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(0.0, f32::INFINITY, 0.0) };

    assert_eq!(turned(Quat::new(0.0, 0.0, 0.0, 0.0)), Some(RigRefused::At));
    assert_eq!(Rig::new(&form(), &spec(), bad).err(), Some(RigRefused::At));
    let named = FormRefused::Named { bone: BoneId(HIPS.0 + 1) };
    assert_eq!(Rig::new(&twice, &spec(), RigidPose::IDENTITY).err(), Some(RigRefused::Form(named)));
}

//! A bone that goes with a leg's stride: an arm.

use super::figure::{CHEST, EYES, HAIR, HEAD, HIPS, LEGS, form, going, joint, posed, spec};
use crate::ground::Plane;
use crate::{Intent, Posed, Rig, RigRefused, RigSpec, Sway};
use aethereal_ichor_sdf::{BoneId, RigidPose};
use aethereal_math::Vec3;
use core::f32::consts::PI;
use std::vec;

/// The tests' figure has no arm, so its eyes go with its right leg.
const ARM: Sway = Sway {
    bone: EYES,
    leg: 1,
    ahead: Vec3::new(-0.5, 0.0, 0.0),
    behind: Vec3::new(0.3, 0.0, 0.0),
    running: Vec3::new(0.0, 0.0, 0.2),
};

fn armed() -> RigSpec {
    let mut spec = spec();
    spec.gaze.retain(|joint| joint.bone != EYES);
    spec.sways = vec![ARM];
    spec
}

fn made(spec: &RigSpec) -> Result<Rig, RigRefused> {
    Rig::new(&form(), spec, RigidPose::IDENTITY)
}

/// How far the arm is turned on its head, about `X` and about `Z`: a turn small enough to be read from where it takes
/// the axes.
fn turned(posed: &Posed) -> [f32; 2] {
    let [arm, head] = [EYES, HEAD].map(|bone| posed.palette[usize::from(bone.0)]);
    let along = |axis: Vec3, on: Vec3| {
        let of = |bone: &crate::DualQuat, at: Vec3| bone.point(joint(EYES) + at) - bone.point(joint(EYES));
        of(&arm, axis).dot(of(&head, on))
    };
    [
        libm::atan2f(along(Vec3::Y, Vec3::Z), along(Vec3::Y, Vec3::Y)),
        libm::atan2f(-along(Vec3::Y, Vec3::X), along(Vec3::Y, Vec3::Y)),
    ]
}

/// How far the foot of leg `leg` is ahead of its hip, in the way `toward` that the body goes.
fn foot_ahead(posed: &Posed, leg: usize, toward: Vec3) -> f32 {
    let [hip, _, ankle, _] = LEGS[leg].map(|bone| posed.palette[usize::from(bone.0)].point(joint(bone)));
    (ankle - hip).dot(toward)
}

#[test]
fn an_arm_goes_with_the_leg_it_names() -> Result<(), RigRefused> {
    // Catches an arm that goes with the other leg, or against its own, and one that hangs still in an even walk, which has
    // no change of speed for a chain to feel. A stride read with no heading, or with the heading's sign turned, is right
    // along `Z` and wrong toward the sides.
    for heading in [0.0_f32, 0.8, 1.6, 2.4, PI, -1.6, -0.8] {
        let toward = Vec3::new(heading.sin(), 0.0, heading.cos());
        let mut rig = made(&armed())?;
        let (mut with, mut against, mut most, mut least) = (0.0, 0.0, 0.0_f32, 0.0_f32);
        for step in 0..960 {
            rig.step(&going(toward * 1.4), &Plane::level(0.0));
            // By then it has turned to face where it goes.
            if step >= 480 {
                let posed = posed(&rig, 1.0);
                let ahead = -turned(&posed)[0];
                with += ahead * foot_ahead(&posed, 1, toward);
                against += ahead * foot_ahead(&posed, 0, toward);
                (most, least) = (most.max(ahead), least.min(ahead));
            }
        }
        assert!(with > 0.0 && against < 0.0, "toward {heading}: with its leg {with}, and with the other {against}");
        let in_bounds = (0.3..=0.5).contains(&most) && (-0.3..=-0.18).contains(&least);
        assert!(in_bounds, "toward {heading}: from {least} to {most} radians");
    }
    Ok(())
}

#[test]
fn an_arm_hangs_at_rest_and_is_carried_at_a_run() -> Result<(), RigRefused> {
    // Catches an arm that is held as at a run while its body stands, or that does not come back once it has stopped.
    let mut rig = made(&armed())?;
    let run = |rig: &mut Rig, intent: &Intent| {
        let mut mean = 0.0;
        for step in 0..600 {
            rig.step(intent, &Plane::level(0.0));
            if step >= 480 {
                mean += turned(&posed(rig, 1.0))[1] / 120.0;
            }
        }
        mean
    };
    let at_run = run(&mut rig, &going(Vec3::Z * 6.0));
    // Four fifths of 0.2 at twice the speed at which it is half.
    assert!((0.13..0.18).contains(&at_run), "{at_run} radians at a run");
    let stopped = run(&mut rig, &Intent::REST);
    assert!(stopped.abs() < 1e-3, "{stopped} radians once it has stopped");
    Ok(())
}

#[test]
fn an_arm_goes_on_through_a_new_form() -> Result<(), RigRefused> {
    // Catches a refit that sets the arm back at rest, or takes its stride for a turn left over and gives it twice.
    let spec = armed();
    let mut rig = made(&spec)?;
    for _ in 0..300 {
        rig.step(&going(Vec3::Z * 3.0), &Plane::level(0.0));
    }
    let mut refitted = rig.refitted(&form(), &form(), &spec)?;
    for step in 0..60 {
        let (was, is) = (turned(&posed(&rig, 1.0)), turned(&posed(&refitted, 1.0)));
        for (was, is) in was.into_iter().zip(is) {
            assert!((was - is).abs() < 1e-3, "step {step}: {is} radians, where it was {was}");
        }
        for rig in [&mut rig, &mut refitted] {
            rig.step(&going(Vec3::Z * 3.0), &Plane::level(0.0));
        }
    }
    Ok(())
}

#[test]
fn a_sway_that_nothing_could_follow_is_refused() {
    // Catches a bone that a sway and something else would each turn, the one overwriting the other, a leg read past the end
    // of the list, and a turn past half round, whose short way is the other.
    let refused = |spoil: &dyn Fn(&mut RigSpec)| {
        let mut spec = armed();
        spoil(&mut spec);
        made(&spec).err()
    };
    let shared = |bone: BoneId| Some(RigRefused::Shared { bone });
    let number = Some(RigRefused::Number { bone: EYES });

    assert_eq!(refused(&|_| {}), None);
    assert_eq!(refused(&|spec| spec.sways[0].bone = BoneId(99)), Some(RigRefused::Bone { bone: BoneId(99) }));
    for bone in [HIPS, CHEST, HAIR[1], LEGS[1][0]] {
        assert_eq!(refused(&|spec| spec.sways[0].bone = bone), shared(bone));
    }
    assert_eq!(refused(&|spec| spec.sways.push(ARM)), shared(EYES), "another sway turns it");
    assert_eq!(refused(&|spec| spec.sways[0].leg = 2), number);
    assert_eq!(refused(&|spec| spec.sways[0].behind = Vec3::X * (PI + 0.01)), number);
    assert_eq!(refused(&|spec| spec.sways[0].running.y = f32::NAN), number);
}

//! Hair and props: their roots, their swing, and what no push does to them.

use super::figure::{CAMERA, HAIR, HEAD, form, going, joint, joints, looking, posed, rig_at, spec};
use crate::ground::Plane;
use crate::{Intent, Posed, Rig, RigSpec};
use aethereal_ichor_sdf::{BoneId, RigidPose};
use aethereal_math::{Quat, Vec3};
use std::vec;
use std::vec::Vec;

/// What Ichor allows a hair's root to move against the skull.
const ROOT_METERS: f32 = 0.000_001;

/// A shove that a person feels, in newton seconds: 1.5 metres a second for one of 60 kg.
const SHOVE: f32 = 90.0;

fn point_of(posed: &Posed, bone: BoneId, at: Vec3) -> Vec3 {
    posed.palette[usize::from(bone.0)].point(at)
}

#[test]
fn a_push_ten_times_a_shove_breaks_nothing() {
    // Ichor's impulse: ten shoves in one step, again and again, every way. Catches a chain that explodes, a bone that
    // stretches, a root that leaves the skull, a number that is none, and one that never comes to rest.
    let ground = Plane::level(0.0);
    let ways = [Vec3::X, -Vec3::Z, Vec3::new(-1.0, 0.5, 1.0), Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::X];
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    let rest = joints(&posed(&rig, 1.0));
    for step in 0..1200_usize {
        let shoved = step < 840;
        let on_time = step.is_multiple_of(20);
        if shoved && on_time {
            rig.push(ways[step / 20 % ways.len()] * (10.0 * SHOVE));
        }
        rig.step(&Intent::REST, &ground);
        for between in [0.0, 0.5, 1.0] {
            let posed = posed(&rig, between);
            let numbers = posed.palette.iter().flat_map(|bone| [bone.real.to_array(), bone.dual.to_array()]);
            assert!(numbers.flatten().all(f32::is_finite), "step {step}");
            let root = joint(HAIR[1]);
            let slipped = (point_of(&posed, HAIR[0], root) - point_of(&posed, HEAD, root)).length();
            assert!(slipped <= ROOT_METERS, "step {step}: the root slipped {slipped}");
            for pair in [HAIR[1], HAIR[2], HAIR[3], CAMERA[0], CAMERA[1]].windows(2) {
                let linked = pair[1] != CAMERA[0];
                let at = joint(pair[1]);
                let parted = (point_of(&posed, pair[0], at) - point_of(&posed, pair[1], at)).length();
                assert!(!linked || parted < 5e-5, "step {step}: {pair:?} parted by {parted}");
            }
        }
    }

    let settled = joints(&posed(&rig, 1.0));
    let hips = settled[0] - rest[0];
    for bone in HAIR.into_iter().chain(CAMERA) {
        let off = settled[usize::from(bone.0)] - rest[usize::from(bone.0)] - hips;
        assert!(off.length() < 0.0002, "{bone:?} came to rest {off:?} away");
    }
}

#[test]
fn hair_trails_and_its_tip_the_most() {
    // Catches hair that is rigid, that leads the head, or that lags as much at its root as at its tip.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    let mut most = [0.0_f32; 3];
    for _ in 0..40 {
        rig.step(&going(Vec3::Z * 4.0), &ground);
        let posed = posed(&rig, 1.0);
        let head = posed.palette[usize::from(HEAD.0)];
        let ends = [joint(HAIR[2]), joint(HAIR[3]), joint(HAIR[3]) * 2.0 - joint(HAIR[2])];
        for ((most, bone), end) in most.iter_mut().zip([HAIR[1], HAIR[2], HAIR[3]]).zip(ends) {
            *most = most.max(head.point(end).z - point_of(&posed, bone, end).z);
        }
    }

    assert!(most[0] > 0.002 && most[1] > 1.5 * most[0] && most[2] > 1.3 * most[1], "{most:?}");
}

#[test]
fn a_chain_hangs_down_when_its_parent_tilts() {
    // Catches gravity left out, and one that pulls on what is at rest: hair hangs just as it was authored until the head
    // tips back, and then nearer to straight down than the head carries it.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    let before: Vec<Vec3> = joints(&posed(&rig, 1.0));
    for _ in 0..120 {
        rig.step(&Intent::REST, &ground);
    }
    let after = joints(&posed(&rig, 1.0));
    let sagged = before.iter().zip(&after).map(|(before, after)| (*before - *after).length()).fold(0.0, f32::max);
    assert!(sagged < 2e-4, "it sagged by {sagged}");

    for _ in 0..360 {
        rig.step(&looking(Vec3::new(0.0, 9.0, 4.0)), &ground);
    }
    let posed = posed(&rig, 1.0);
    let hang = |bone: BoneId| {
        let ends = [joint(HAIR[2]), joint(HAIR[3])].map(|at| posed.palette[usize::from(bone.0)].point(at));
        (ends[0] - ends[1]).normalize().y
    };
    assert!(hang(HAIR[2]) > hang(HEAD) + 0.02, "hair at {} on a head at {}", hang(HAIR[2]), hang(HEAD));
}

#[test]
fn a_chain_is_kept_off_the_ground() {
    // Catches a hanging prop drawn through the ground, or held higher over it than it need be: a camera let down to where its
    // strap would put it 50 mm under, as it is shoved about and as it comes to rest.
    let ground = Plane::level(0.0);
    let floating = RigSpec { legs: vec![], habits: vec![], ..spec() };
    let at = RigidPose { rotation: Quat::IDENTITY, translation: -Vec3::Y };
    let mut rig = Rig::new(&form(), &floating, at).unwrap_or_else(|refused| panic!("a sound lantern: {refused:?}"));
    let [top, joint] = CAMERA.map(joint);
    let end = joint * 2.0 - top;
    for step in 0..480_u16 {
        let shoved = step < 180;
        let on_time = step.is_multiple_of(60);
        if shoved && on_time {
            rig.push(Vec3::new(libm::sinf(f32::from(step)), 0.0, libm::cosf(f32::from(step))) * SHOVE);
        }
        rig.step(&Intent::REST, &ground);
        let posed = posed(&rig, 1.0);
        let hangs = point_of(&posed, CAMERA[1], end).y;
        let settled = step >= 420;
        assert!(hangs > 0.0399, "step {step}: it hangs at {hangs}");
        assert!(hangs < 0.041 || !settled, "it comes to rest at {hangs}");
    }
}

//! Dual quaternions, and what they keep of a bent limb.

use crate::DualQuat;
use crate::turn::holding;
use aethereal_data::text;
use aethereal_ichor_sdf::{
    Bone, BoneId, Field, Form, FormField, FormScratch, NodeId, Parent, RigidPose, SdfNode, Skeleton, Solid,
};
use aethereal_math::{Quat, Vec3};
use core::f32::consts::TAU;
use std::vec;
use std::vec::Vec;

use super::figure::cone;

/// How many points a ring about the limb has.
const RING: u16 = 48;

/// An elbow or a knee: two round limbs of 45 mm joined at the origin, along `X`, each turned down from it by `drooped`
/// radians at rest.
fn limb(drooped: f32) -> FormField {
    let along = |side: f32| Vec3::new(side * libm::cosf(drooped), -libm::sinf(drooped), 0.0) * 0.3;
    let bone = |name: &'static str, parent: Parent| Bone { name: text!("{name}"), parent, rest: RigidPose::IDENTITY };
    let form = Form {
        skeleton: Skeleton { bones: vec![bone("upper", Parent::Root), bone("lower", Parent::Bone(BoneId(0)))] },
        materials: 1,
        nodes: vec![
            cone(along(-1.0), Vec3::ZERO, 0.045, BoneId(0)),
            cone(Vec3::ZERO, along(1.0), 0.045, BoneId(1)),
            SdfNode::Join { left: NodeId(0), right: NodeId(1), blend_meters: 0.08 },
        ],
        solids: vec![Solid::new(NodeId(2))],
        ribbons: vec![],
        expressions: vec![],
        glows: vec![],
    };
    FormField::new(&form, NodeId(2)).unwrap_or_else(|refused| panic!("a sound limb: {refused:?}"))
}

/// The points of the limb's surface about `middle`, across `X`, each with how much the lower bone pulls it.
fn ring(field: &FormField, middle: Vec3) -> Vec<(Vec3, f32)> {
    let mut scratch = FormScratch::default();
    let point = |step: u16| {
        let (sine, cosine) = libm::sincosf(TAU * f32::from(step) / f32::from(RING));
        let mut out = 0.05;
        for _ in 0..40 {
            out -= field.distance(middle + Vec3::new(0.0, cosine, sine) * out, &mut scratch);
        }
        let at = middle + Vec3::new(0.0, cosine, sine) * out;
        let sample = field.sample(at, &mut scratch);
        let pull = sample.influences.bones().iter().find(|(bone, _)| *bone == BoneId(1));
        (at, pull.map_or(0.0, |(_, pull)| *pull))
    };
    (0..RING).map(point).collect()
}

/// The area a closed ring spans: the length of the sum of its triangles'.
fn area(ring: &[Vec3]) -> f32 {
    let middle = ring.iter().fold(Vec3::ZERO, |sum, at| sum + *at) / f32::from(RING);
    let pairs = ring.iter().zip(ring.iter().cycle().skip(1));
    pairs.fold(Vec3::ZERO, |sum, (from, to)| sum + (*from - middle).cross(*to - middle)).length() * 0.5
}

#[test]
fn a_bent_limb_keeps_its_volume() {
    // Ichor's volume: under 5% lost from any cross-section, bent 110 degrees and twisted as far. Catches moves
    // blended as matrices are, whose loss the same rings show to be a third and more.
    let field = limb(0.0);
    let angle = 110.0_f32.to_radians();
    for axis in [Vec3::Z, Vec3::X, Vec3::new(1.0, 1.0, 1.0)] {
        let poses = [RigidPose::IDENTITY, holding(Quat::from_axis_angle(axis, angle), Vec3::ZERO, Vec3::ZERO)];
        let moves = [0, 1, 0, 0].map(|bone: usize| DualQuat::from_pose(poses[bone]));
        let (mut least, mut least_straight) = (f32::MAX, f32::MAX);
        for step in -20_i16..=20 {
            let ring = ring(&field, Vec3::X * (f32::from(step) * 0.005));
            let rest: Vec<Vec3> = ring.iter().map(|(at, _)| *at).collect();
            let skinned = |(at, pull): &(Vec3, f32)| DualQuat::blend(&moves, [1.0 - pull, *pull, 0.0, 0.0]).point(*at);
            let straight = |(at, pull): &(Vec3, f32)| poses[0].apply(*at).lerp(poses[1].apply(*at), *pull);
            least = least.min(area(&ring.iter().map(skinned).collect::<Vec<_>>()) / area(&rest));
            least_straight = least_straight.min(area(&ring.iter().map(straight).collect::<Vec<_>>()) / area(&rest));
        }

        assert!(least > 0.95, "a ring bent about {axis:?} keeps {least} of its area");
        assert!(least_straight < 0.7, "the rings show no loss to matrices either: {least_straight}");
    }
}

/// The volume that `rings` hold between the first and the last.
fn volume(rings: &[Vec<Vec3>]) -> f32 {
    let signed = |from: Vec3, to: Vec3, over: Vec3| from.dot(to.cross(over)) / 6.0;
    let mut held = 0.0;
    for pair in rings.windows(2) {
        for (place, next) in (0..pair[0].len()).map(|place| (place, (place + 1) % pair[0].len())) {
            held += signed(pair[0][place], pair[0][next], pair[1][next]);
            held += signed(pair[0][place], pair[1][next], pair[1][place]);
        }
    }
    for (ring, faces) in [(&rings[0], -1.0), (&rings[rings.len() - 1], 1.0)] {
        let middle = ring.iter().fold(Vec3::ZERO, |sum, at| sum + *at) / f32::from(RING);
        for (from, to) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            held += signed(middle, *from, *to) * faces;
        }
    }
    held.abs()
}

#[test]
fn a_limb_bent_at_rest_keeps_its_volume() {
    // Ichor's volume where a limb is drawn already bent, as an elbow is, and bends 110 degrees more: the rings across
    // it then do not move as one piece, as those of a straight one do. Catches a blend that pinches or swells the inside
    // or the outside of the bend.
    let angle = 110.0_f32.to_radians();
    for degrees in [10.0_f32, 25.0, 45.0] {
        let drooped = degrees.to_radians() * 0.5;
        let field = limb(drooped);
        let rings: Vec<Vec<(Vec3, f32)>> = (-20_i16..=20)
            .map(|step| f32::from(step) * 0.004)
            .map(|along| ring(&field, Vec3::new(along, -along.abs() * libm::tanf(drooped), 0.0)))
            .collect();
        let poses = [RigidPose::IDENTITY, holding(Quat::from_axis_angle(Vec3::Z, -angle), Vec3::ZERO, Vec3::ZERO)];
        let moves = [0, 1, 0, 0].map(|bone: usize| DualQuat::from_pose(poses[bone]));
        let skinned = |(at, pull): &(Vec3, f32)| DualQuat::blend(&moves, [1.0 - pull, *pull, 0.0, 0.0]).point(*at);
        let rest: Vec<Vec<Vec3>> = rings.iter().map(|ring| ring.iter().map(|(at, _)| *at).collect()).collect();
        let bent: Vec<Vec<Vec3>> = rings.iter().map(|ring| ring.iter().map(skinned).collect()).collect();
        let kept = volume(&bent) / volume(&rest);
        assert!((0.95..1.1).contains(&kept), "a limb bent {degrees} degrees at rest keeps {kept} of its volume");
    }
}

#[test]
fn a_blend_takes_the_short_way() {
    // Catches two quaternions of one turn that cancel, and a dual part that is not carried with its real one.
    let pose = RigidPose { rotation: Quat::from_euler(2.0, 0.4, -0.3), translation: Vec3::new(3.0, -1.0, 0.5) };
    let Quat { x, y, z, w } = pose.rotation;
    let other = RigidPose { rotation: Quat::new(-x, -y, -z, -w), ..pose };
    let moves = [pose, other, pose, other].map(DualQuat::from_pose);
    let at = Vec3::new(0.2, 1.5, -0.4);

    assert!((DualQuat::blend(&moves, [0.3, 0.4, 0.2, 0.1]).point(at) - pose.apply(at)).length() < 1e-5);
}

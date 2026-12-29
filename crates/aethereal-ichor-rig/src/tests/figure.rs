//! The character the tests move, and what they read of it.

use crate::ground::Plane;
use crate::{Chain, Gaze, GazeJoint, Habit, Intent, Leg, Posed, Rig, RigSpec, Wanted};
use aethereal_data::text;
use aethereal_ichor_sdf::{
    Bone, BoneId, Expression, ExpressionId, Form, MaterialId, NodeChange, NodeId, Paint, Parent, RigidPose, SdfNode,
    Shape, Skeleton, Solid,
};
use aethereal_math::{Quat, Vec3};
use std::vec;
use std::vec::Vec;

pub const HIPS: BoneId = BoneId(0);
pub const CHEST: BoneId = BoneId(1);
pub const HEAD: BoneId = BoneId(2);
pub const EYES: BoneId = BoneId(3);
pub const HAIR: [BoneId; 4] = [BoneId(4), BoneId(5), BoneId(6), BoneId(7)];
pub const CAMERA: [BoneId; 2] = [BoneId(8), BoneId(9)];
pub const LEGS: [[BoneId; 4]; 2] =
    [[BoneId(10), BoneId(11), BoneId(12), BoneId(13)], [BoneId(14), BoneId(15), BoneId(16), BoneId(17)]];

pub const BLINK: ExpressionId = ExpressionId(0);
pub const BREATH: ExpressionId = ExpressionId(1);
pub const SMILE: ExpressionId = ExpressionId(2);

pub const BLINK_MEAN_NANOS: u64 = 3_000_000_000;
pub const BREATH_NANOS: u64 = 4_000_000_000;

const PAINT: Paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 };

/// Its bones, each with the place of its parent and of its joint.
const BONES: [(&str, Option<u16>, [f32; 3]); 18] = [
    ("hips", None, [0.0, 0.95, 0.0]),
    ("chest", Some(0), [0.0, 1.2, 0.0]),
    ("head", Some(1), [0.0, 1.5, 0.0]),
    ("eyes", Some(2), [0.0, 1.6, 0.08]),
    ("hair root", Some(2), [0.0, 1.7, -0.05]),
    ("hair one", Some(4), [0.0, 1.66, -0.12]),
    ("hair two", Some(5), [0.0, 1.54, -0.14]),
    ("hair tip", Some(6), [0.0, 1.42, -0.15]),
    ("strap", Some(1), [0.05, 1.25, 0.12]),
    ("camera", Some(8), [0.05, 1.1, 0.14]),
    ("left hip", Some(0), [0.09, 0.9, 0.0]),
    ("left knee", Some(10), [0.09, 0.49, 0.015]),
    ("left ankle", Some(11), [0.09, 0.08, 0.0]),
    ("left ball", Some(12), [0.09, 0.025, 0.12]),
    ("right hip", Some(0), [-0.09, 0.9, 0.0]),
    ("right knee", Some(14), [-0.09, 0.49, 0.015]),
    ("right ankle", Some(15), [-0.09, 0.08, 0.0]),
    ("right ball", Some(16), [-0.09, 0.025, 0.12]),
];

/// Where a bone's joint is at rest.
pub fn joint(bone: BoneId) -> Vec3 {
    Vec3::from_array(BONES[usize::from(bone.0)].2)
}

pub fn cone(from: Vec3, to: Vec3, radius: f32, bone: BoneId) -> SdfNode {
    let shape = Shape::RoundCone { from, to, from_radius_meters: radius, to_radius_meters: radius };
    SdfNode::Shape { shape, paint: PAINT, bone }
}

pub fn form() -> Form {
    let bones = BONES.iter().map(|(name, parent, at)| Bone {
        name: text!("{name}"),
        parent: parent.map_or(Parent::Root, |parent| Parent::Bone(BoneId(parent))),
        // A rest rotation says which way a bone's own axes point, and the rig reads none of it.
        rest: RigidPose { rotation: Quat::from_euler(0.3, 0.2, 0.1), translation: Vec3::from_array(*at) },
    });
    let mut nodes = vec![cone(joint(HIPS), joint(CHEST), 0.12, HIPS)];
    let mut body = NodeId(0);
    let limbs = [(CHEST, HEAD), (HEAD, EYES)]
        .into_iter()
        .chain(LEGS.into_iter().flat_map(|[hip, knee, ankle, ball]| [(hip, knee), (knee, ankle), (ankle, ball)]));
    for (bone, next) in limbs {
        let place = u32::try_from(nodes.len()).unwrap_or(u32::MAX);
        nodes.push(cone(joint(bone), joint(next), 0.05, bone));
        nodes.push(SdfNode::Join { left: body, right: NodeId(place), blend_meters: 0.05 });
        body = NodeId(place + 1);
    }
    let expression = |name: &'static str| Expression {
        name: text!("{name}"),
        changes: vec![NodeChange { node: NodeId(0), to: cone(joint(HIPS), joint(CHEST), 0.13, HIPS) }],
    };
    Form {
        skeleton: Skeleton { bones: bones.collect() },
        materials: 1,
        nodes,
        solids: vec![Solid::new(body)],
        ribbons: vec![],
        expressions: ["blink", "breath", "smile"].map(expression).to_vec(),
        glows: vec![],
    }
}

pub fn spec() -> RigSpec {
    let leg = |[hip, knee, ankle, ball]: [BoneId; 4]| {
        let aside = joint(hip).x;
        Leg { hip, knee, ankle, ball, heel: Vec3::new(aside, 0.0, -0.06), toe: Vec3::new(aside, 0.0, 0.19) }
    };
    RigSpec {
        center: HIPS,
        mass_kilograms: 60.0,
        legs: LEGS.map(leg).to_vec(),
        gaze: vec![
            GazeJoint { bone: EYES, share: 0.3, lag_nanos: 30_000_000 },
            GazeJoint { bone: HEAD, share: 0.5, lag_nanos: 150_000_000 },
            GazeJoint { bone: CHEST, share: 0.2, lag_nanos: 400_000_000 },
        ],
        chains: vec![
            Chain { bones: HAIR.to_vec(), stiffness: 2.5, damping: 0.4, radius_meters: 0.01 },
            Chain { bones: CAMERA.to_vec(), stiffness: 1.2, damping: 0.1, radius_meters: 0.04 },
        ],
        hinges: vec![],
        sways: vec![],
        habits: vec![
            Habit::Breath { expression: BREATH, cycle_nanos: BREATH_NANOS, depth: 0.8 },
            Habit::Blink { expression: BLINK, mean_nanos: BLINK_MEAN_NANOS, shut_nanos: 150_000_000, seed: 7 },
        ],
    }
}

pub fn rig_at(at: Vec3, yaw: f32) -> Rig {
    let at = RigidPose { rotation: Quat::from_axis_angle(Vec3::Y, yaw), translation: at };
    Rig::new(&form(), &spec(), at).unwrap_or_else(|refused| panic!("a sound character: {refused:?}"))
}

pub fn posed(rig: &Rig, between: f32) -> Posed {
    let mut posed = Posed::EMPTY;
    rig.pose(between, &mut posed);
    posed
}

/// Going at `velocity`, facing the way it goes.
pub fn going(velocity: Vec3) -> Intent {
    Intent { velocity, facing: velocity, ..Intent::REST }
}

pub fn looking(at: Vec3) -> Intent {
    Intent { gaze: Gaze::At(at), ..Intent::REST }
}

pub fn smiling(weight: f32) -> Intent {
    Intent { expressions: vec![Wanted { expression: text!("smile"), weight }], ..Intent::REST }
}

/// Ground through the origin that rises `degrees` toward the direction `toward` radians round from `+Z`.
pub fn slope(degrees: f32, toward: f32) -> Plane {
    let (sine, cosine) = libm::sincosf(degrees.to_radians());
    Plane { point: Vec3::ZERO, normal: Vec3::new(-sine * libm::sinf(toward), cosine, -sine * libm::cosf(toward)) }
}

/// Where a pose takes each bone's joint.
pub fn joints(posed: &Posed) -> Vec<Vec3> {
    posed.palette.iter().zip(&BONES).map(|(bone, (_, _, at))| bone.point(Vec3::from_array(*at))).collect()
}

/// A creature of four legs, each as one of the biped's, 0.35 m before and behind its middle.
pub fn four_legged() -> (Form, RigSpec) {
    let (mut form, mut spec) = (form(), spec());
    let trunk = form.skeleton.bones[0].clone();
    form.skeleton.bones = vec![trunk];
    spec.legs.clear();
    form.nodes.truncate(1);
    form.solids = vec![Solid::new(NodeId(0))];
    form.expressions.clear();
    for (place, ahead) in (0_u16..).zip([0.35, 0.35, -0.35, -0.35]) {
        let like = LEGS[usize::from(place % 2)];
        let first = 1 + place * 4;
        for (part, bone) in (0_u16..).zip(like) {
            let parent = if part == 0 {
                HIPS
            } else {
                BoneId(first + part - 1)
            };
            let translation = joint(bone) + Vec3::Z * ahead;
            form.skeleton.bones.push(Bone {
                name: text!("leg {place} part {part}"),
                parent: Parent::Bone(parent),
                rest: RigidPose { rotation: Quat::IDENTITY, translation },
            });
        }
        let ends = [-0.06, 0.19].map(|end| Vec3::new(joint(like[0]).x, 0.0, end + ahead));
        spec.legs.push(Leg {
            hip: BoneId(first),
            knee: BoneId(first + 1),
            ankle: BoneId(first + 2),
            ball: BoneId(first + 3),
            heel: ends[0],
            toe: ends[1],
        });
    }
    (form, RigSpec { gaze: vec![], chains: vec![], hinges: vec![], sways: vec![], habits: vec![], ..spec })
}

//! Forms made at random for the tests, the same on every run and host.

use crate::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid, Stroke,
};
use aethereal_data::text;
use aethereal_math::{Quat, Vec3};
use std::vec;

/// How many bones and materials a random form has: more bones than a sample holds.
const BONES: u16 = 12;
const MATERIALS: u16 = 5;

/// A run of random values, by the xorshift generator.
pub struct Samples {
    state: u32,
}

impl Samples {
    pub fn new(seed: u32) -> Self {
        Self { state: seed.wrapping_mul(0x9e37_79b9) | 1 }
    }

    /// A number from 0 up to and without `bound`.
    pub fn below(&mut self, bound: u16) -> u16 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 17;
        self.state ^= self.state << 5;
        u16::try_from((self.state >> 16) % u32::from(bound)).unwrap_or(0)
    }

    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * f32::from(self.below(u16::MAX)) / f32::from(u16::MAX)
    }

    /// A place no farther than `reach` from the origin along any axis.
    pub fn place(&mut self, reach: f32) -> Vec3 {
        Vec3::new(self.between(-reach, reach), self.between(-reach, reach), self.between(-reach, reach))
    }

    fn sizes(&mut self) -> Vec3 {
        Vec3::new(self.between(0.02, 0.3), self.between(0.02, 0.3), self.between(0.02, 0.3))
    }

    fn pose(&mut self) -> RigidPose {
        let rotation = Quat::from_euler(self.between(-3.0, 3.0), self.between(-1.5, 1.5), self.between(-3.0, 3.0));
        RigidPose { rotation, translation: self.place(0.3) }
    }

    /// Any shape but a half space.
    pub fn bounded_shape(&mut self) -> Shape {
        match self.below(3) {
            0 => Shape::RoundCone {
                from: self.place(0.3),
                to: self.place(0.3),
                from_radius_meters: self.between(0.02, 0.2),
                to_radius_meters: self.between(0.0, 0.2),
            },
            1 => Shape::Ellipsoid { at: self.pose(), radii_meters: self.sizes() },
            _ => Shape::RoundBox {
                at: self.pose(),
                half_extents_meters: self.sizes(),
                round_meters: self.between(0.0, 0.02),
            },
        }
    }

    fn stroke(&mut self) -> Stroke {
        let (from, to) = (self.place(0.4), self.place(0.4));
        match self.below(3) {
            0 => Stroke::Strip {
                from,
                to,
                width_meters: self.between(0.02, 0.1),
                height_meters: self.between(0.0, 0.03),
                sharpness: self.between(0.0, 6.0),
            },
            1 => Stroke::Crease {
                from,
                to,
                width_meters: self.between(0.02, 0.1),
                depth_meters: self.between(0.0, 0.03),
            },
            _ => Stroke::Hollow { center: from, radii_meters: self.sizes(), depth_meters: self.between(0.0, 0.03) },
        }
    }

    fn painted(&mut self, shape: Shape) -> SdfNode {
        let paint = Paint {
            material: MaterialId(self.below(MATERIALS)),
            pigment: [40, 90, 160, 255],
            ink: self.between(0.0, 1.0),
        };
        SdfNode::Shape { shape, paint, bone: BoneId(self.below(BONES)) }
    }

    /// A blend, which is a hard edge one time in four.
    fn blend(&mut self) -> f32 {
        self.between(-0.1, 0.3).max(0.0)
    }

    /// A form of one solid that sixteen shapes are joined into, cut, and worked, one after another.
    pub fn form(&mut self) -> Form {
        let shape = self.bounded_shape();
        let mut nodes = vec![self.painted(shape)];
        for _ in 0..15 {
            let solid = last(&nodes);
            let shape = self.bounded_shape();
            nodes.push(self.painted(shape));
            nodes.push(SdfNode::Join { left: solid, right: last(&nodes), blend_meters: self.blend() });
            let solid = last(&nodes);
            match self.below(4) {
                0 => nodes.push(SdfNode::Clay { base: solid, stroke: self.stroke() }),
                1 => {
                    let cutter = Shape::HalfSpace { point: self.place(1.0) + Vec3::Y, normal: -Vec3::Y };
                    nodes.push(self.painted(cutter));
                    nodes.push(SdfNode::Carve { from: solid, cutter: last(&nodes), blend_meters: self.blend() });
                }
                _ => {}
            }
        }
        let solid = last(&nodes);
        Form { nodes, solids: vec![Solid::new(solid)], ..bare() }
    }
}

/// The last of `nodes`.
pub fn last(nodes: &[SdfNode]) -> NodeId {
    NodeId(u32::try_from(nodes.len() - 1).unwrap_or(u32::MAX))
}

/// A form of bones and materials with nothing on them.
pub fn bare() -> Form {
    let bones = (0..BONES)
        .map(|bone| Bone {
            name: text!("bone {bone}"),
            parent: bone.checked_sub(1).map_or(Parent::Root, |parent| Parent::Bone(BoneId(parent))),
            rest: RigidPose::IDENTITY,
        })
        .collect();
    Form {
        skeleton: Skeleton { bones },
        materials: MATERIALS,
        nodes: vec![],
        solids: vec![],
        ribbons: vec![],
        expressions: vec![],
        glows: vec![],
    }
}

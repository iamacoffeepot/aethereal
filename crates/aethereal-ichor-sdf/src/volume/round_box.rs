use super::grown;
use crate::RigidPose;
use aethereal_math::{Aabb, Vec3};

/// A box whose edges are rounded inward, so its faces stay where its extents put them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundBox {
    pose: RigidPose,
    /// The half extents of the box that is left when the rounding is taken off every side.
    core: Vec3,
    round: f32,
}

impl RoundBox {
    pub fn new(at: RigidPose, half_extents: Vec3, round: f32) -> Self {
        Self { pose: at.normalize(), core: half_extents - Vec3::splat(round), round }
    }

    pub fn distance(&self, at: Vec3) -> f32 {
        let local = self.pose.undo(at);
        let past = Vec3::new(local.x.abs(), local.y.abs(), local.z.abs()) - self.core;
        let outside = past.max(Vec3::ZERO).length();
        let inside = past.x.max(past.y).max(past.z).min(0.0);
        outside + inside - self.round
    }

    pub fn bounds(&self) -> Aabb {
        let side = |axis: Vec3| {
            let turned = self.pose.rotation * axis;
            Vec3::new(turned.x.abs(), turned.y.abs(), turned.z.abs())
        };
        let half = side(Vec3::X) * self.core.x + side(Vec3::Y) * self.core.y + side(Vec3::Z) * self.core.z;
        grown(Aabb::from_half_extents(half).translate(self.pose.translation), self.round)
    }
}

use aethereal_data::Plain;
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::{Quat, Vec3, Vec4};

/// A rigid move as a unit dual quaternion: 32 bytes, as the shader reads it, each part with its scalar last.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct DualQuat {
    /// The turn.
    pub real: Vec4,
    /// Half of the move, times the turn.
    pub dual: Vec4,
}

impl DualQuat {
    /// The move `pose` makes, whose rotation is at length one.
    #[must_use]
    pub fn from_pose(pose: RigidPose) -> Self {
        let Vec3 { x, y, z } = pose.translation * 0.5;
        let dual = Quat::new(x, y, z, 0.0) * pose.rotation;
        Self { real: vector(pose.rotation), dual: vector(dual) }
    }

    /// The reference the shader's skinning is held to: each move turned to the first's side, summed by weight, and made
    /// unit. The weights are those of one vertex, which sum to one.
    #[must_use]
    pub fn blend(moves: &[Self; 4], weights: [f32; 4]) -> Self {
        let mut real = Vec4::ZERO;
        let mut dual = Vec4::ZERO;
        for (each, weight) in moves.iter().zip(weights) {
            // A turn has two quaternions, and two moves that turn alike may hold one each: their sum would be nothing.
            let sided = if each.real.dot(moves[0].real) < 0.0 {
                -weight
            } else {
                weight
            };
            real += each.real * sided;
            dual += each.dual * sided;
        }

        let length = real.length();
        let (real, dual) = (real / length, dual / length);
        Self { real, dual: dual - real * real.dot(dual) }
    }

    /// Where this move takes `at`.
    pub fn point(self, at: Vec3) -> Vec3 {
        let turn = quaternion(self.real);
        let Quat { x, y, z, .. } = quaternion(self.dual) * turn.conjugate();
        turn * at + Vec3::new(x, y, z) * 2.0
    }

    /// What this move takes to `at`.
    pub fn undo(self, at: Vec3) -> Vec3 {
        quaternion(self.real).conjugate() * (at - self.point(Vec3::ZERO))
    }
}

fn vector(of: Quat) -> Vec4 {
    Vec4::new(of.x, of.y, of.z, of.w)
}

fn quaternion(of: Vec4) -> Quat {
    Quat::new(of.x, of.y, of.z, of.w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_undoes_what_it_does() {
        // Catches the turn and the move undone in the order they were done.
        let pose = RigidPose {
            rotation: Quat::from_axis_angle(Vec3::new(0.6, 0.0, 0.8), 1.1),
            translation: Vec3::new(0.3, -1.2, 2.0),
        };
        let (moved, at) = (DualQuat::from_pose(pose), Vec3::new(0.7, 0.1, -0.4));
        assert!((moved.undo(moved.point(at)) - at).length() < 1e-6);
    }
}

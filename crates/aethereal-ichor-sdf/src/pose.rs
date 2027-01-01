use aethereal_data::{Migrate, Plain};
use aethereal_math::{Quat, Vec3};

/// A rigid move: turned, then moved.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct RigidPose {
    /// The turn, which is read at length one.
    pub rotation: Quat,
    /// The move, in metres.
    pub translation: Vec3,
}

impl RigidPose {
    /// The pose that moves nothing.
    pub const IDENTITY: Self = Self { rotation: Quat::IDENTITY, translation: Vec3::ZERO };

    /// This pose with its rotation at length one, as [`Self::apply`] and [`Self::undo`] need it.
    #[must_use]
    pub fn normalize(self) -> Self {
        Self { rotation: self.rotation.normalize(), translation: self.translation }
    }

    /// Where this pose takes `point`.
    pub fn apply(self, point: Vec3) -> Vec3 {
        self.rotation * point + self.translation
    }

    /// The point this pose takes to `point`.
    pub fn undo(self, point: Vec3) -> Vec3 {
        self.rotation.conjugate() * (point - self.translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pose_undoes_what_it_applies() {
        // Catches the turn and the move undone in the order they were done.
        let pose = RigidPose { rotation: Quat::from_euler(0.4, -0.9, 0.2), translation: Vec3::new(0.3, 1.2, -0.7) };
        let point = Vec3::new(-0.5, 0.25, 0.8);

        assert!((pose.undo(pose.apply(point)) - point).length() < 1e-6);
    }
}

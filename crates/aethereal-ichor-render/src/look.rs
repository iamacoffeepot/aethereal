use aethereal_data::Plain;
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::{Quat, Vec3};
use core::f32::consts::PI;

/// Told to [`Stage`](crate::Stage): where the scene is seen from. The eye looks along its own `-Z`, with `+Y` up.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ichor.render.look")]
pub struct Look {
    /// Where the eye is, and how it is turned.
    pub eye: RigidPose,
    /// How far it sees from top to bottom.
    pub vertical_radians: f32,
    /// How near a thing may come and be drawn.
    pub near_meters: f32,
    /// How far away one may be.
    pub far_meters: f32,
}

impl Default for Look {
    /// A figure at the origin seen whole, from before it.
    fn default() -> Self {
        Self {
            eye: RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(0.0, 1.0, 4.65) },
            vertical_radians: 0.5,
            near_meters: 0.05,
            far_meters: 200.0,
        }
    }
}

impl Look {
    /// Whether every number is finite, the eye is turned some way, and there is something between near and far.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        let Quat { x, y, z, w } = self.eye.rotation;
        let size = self.eye.rotation.length_squared();
        let is_placed = self.eye.translation.to_array().into_iter().chain([x, y, z, w]).all(f32::is_finite);
        let is_turned = size.is_finite() && size > 0.0;
        let has_depth = self.near_meters > 0.0 && self.near_meters < self.far_meters && self.far_meters.is_finite();
        let is_open = self.vertical_radians > 0.0 && self.vertical_radians < PI;
        is_placed && is_turned && has_depth && is_open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_with_a_bad_number_is_told_from_a_sound_one() {
        // Catches a comparison that a number that is none slips past, and a look that would project everything away.
        let sound = Look::default();
        assert!(sound.is_sound());
        let none = Quat::new(0.0, 0.0, 0.0, 0.0);
        let bad = [
            Look { near_meters: 0.0, ..sound },
            Look { near_meters: f32::NAN, ..sound },
            Look { far_meters: sound.near_meters, ..sound },
            Look { far_meters: f32::INFINITY, ..sound },
            Look { vertical_radians: PI, ..sound },
            Look { vertical_radians: f32::NAN, ..sound },
            Look { eye: RigidPose { rotation: none, ..sound.eye }, ..sound },
            Look { eye: RigidPose { translation: Vec3::new(0.0, f32::NAN, 0.0), ..sound.eye }, ..sound },
        ];
        for look in bad {
            assert!(!look.is_sound(), "{look:?}");
        }
    }
}

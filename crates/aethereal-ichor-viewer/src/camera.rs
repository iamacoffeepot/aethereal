//! A camera that goes round what it looks at.

use aethereal_data::Plain;
use aethereal_ichor_render::Look;
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::{Aabb, Quat, Vec3};
use core::f32::consts::{FRAC_PI_2, PI, TAU};
use core::time::Duration;

/// The farthest up or down it goes: just short of straight, where a yaw would still turn the picture but no longer say
/// from which side it is seen.
pub const MOST_PITCH_RADIANS: f32 = FRAC_PI_2 - 0.01;

/// The narrowest and the widest it sees, from the bottom of the picture to its top.
const LEAST_VERTICAL_RADIANS: f32 = 0.05;
const MOST_VERTICAL_RADIANS: f32 = 2.5;

/// The farthest from the origin that it looks, along any axis: well past the most that a form or a ground spans.
const MOST_TARGET_METERS: f32 = 16_384.0;

/// The largest radius it frames. More is no character's or ground's.
const MOST_FRAMED_METERS: f32 = 8_192.0;

/// The smallest radius it frames, so that a point is seen from somewhere.
const LEAST_FRAMED_METERS: f32 = 0.01;

/// How much farther off it stands than where what it frames just fits.
const FRAMING_MARGIN: f32 = 1.1;

/// How fast the turntable goes round: once in twelve seconds.
const TURNTABLE_RADIANS_PER_SECOND: f32 = TAU / 12.0;

/// Where a character is seen from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "ichor.viewer.camera_preset")]
pub enum CameraPreset {
    /// From before it, to its left and a little above.
    #[default]
    FrontThreeQuarter,
    /// From its left.
    Side,
    /// From behind it.
    Behind,
    /// From before it.
    Front,
    /// From above, its front down the picture.
    Top,
}

impl CameraPreset {
    /// Each, in the order they are offered.
    pub const ALL: [Self; 5] = [Self::FrontThreeQuarter, Self::Side, Self::Behind, Self::Front, Self::Top];

    /// Its name on a button.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FrontThreeQuarter => "3/4",
            Self::Side => "Side",
            Self::Behind => "Back",
            Self::Front => "Front",
            Self::Top => "Top",
        }
    }

    /// Its yaw and its pitch, as [`OrbitCamera`] has them.
    const fn angles_radians(self) -> (f32, f32) {
        match self {
            Self::FrontThreeQuarter => (0.65, 0.16),
            Self::Side => (FRAC_PI_2, 0.05),
            Self::Behind => (PI, 0.12),
            Self::Front => (0.0, 0.05),
            Self::Top => (0.0, MOST_PITCH_RADIANS),
        }
    }
}

/// A camera a distance from what it looks at, turned about it.
///
/// `Y` is up, and the camera looks along its own `-Z` (ADR-0005). At no yaw and no pitch it stands at `+Z` of its target,
/// which is before a character, as one faces `+Z` at rest. A yaw goes counter-clockwise seen from above, and a pitch above
/// 0 looks down from above. A number that is not finite changes nothing, so it can always be looked through.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.viewer.orbit_camera")]
pub struct OrbitCamera {
    target: Vec3,
    yaw_radians: f32,
    pitch_radians: f32,
    distance_meters: f32,
    vertical_radians: f32,
    near_meters: f32,
    far_meters: f32,
    min_distance_meters: f32,
    max_distance_meters: f32,
}

impl Default for OrbitCamera {
    /// A figure of a metre and three quarters, from [`CameraPreset::FrontThreeQuarter`].
    fn default() -> Self {
        let look = Look::default();
        let mut camera = Self {
            target: Vec3::Y,
            yaw_radians: 0.0,
            pitch_radians: 0.0,
            distance_meters: look.eye.translation.z,
            vertical_radians: look.vertical_radians,
            near_meters: look.near_meters,
            far_meters: look.far_meters,
            min_distance_meters: 0.25,
            max_distance_meters: 60.0,
        };
        camera.turn_to(CameraPreset::default());

        camera
    }
}

impl OrbitCamera {
    /// What it looks at.
    pub const fn target(&self) -> Vec3 {
        self.target
    }

    /// How far round its target it is, within half a turn of none.
    #[must_use]
    pub const fn yaw_radians(&self) -> f32 {
        self.yaw_radians
    }

    /// How far above its target it is, within [`MOST_PITCH_RADIANS`] of none.
    #[must_use]
    pub const fn pitch_radians(&self) -> f32 {
        self.pitch_radians
    }

    /// How far from its target it is.
    #[must_use]
    pub const fn distance_meters(&self) -> f32 {
        self.distance_meters
    }

    /// How much it sees, from the bottom of the picture to its top.
    #[must_use]
    pub const fn vertical_radians(&self) -> f32 {
        self.vertical_radians
    }

    /// The nearest and the farthest it may be.
    #[must_use]
    pub const fn distance_bounds_meters(&self) -> (f32, f32) {
        (self.min_distance_meters, self.max_distance_meters)
    }

    /// Turns it to `preset`, about the same target and as far from it.
    pub const fn turn_to(&mut self, preset: CameraPreset) {
        (self.yaw_radians, self.pitch_radians) = preset.angles_radians();
    }

    /// Goes round its target, and over it, no farther than the poles.
    pub fn orbit(&mut self, delta_yaw_radians: f32, delta_pitch_radians: f32) {
        let yaw = self.yaw_radians + delta_yaw_radians;
        let pitch = self.pitch_radians + delta_pitch_radians;
        let is_finite = yaw.is_finite() && pitch.is_finite();
        if !is_finite {
            return;
        }

        self.yaw_radians = wrapped(yaw);
        self.pitch_radians = pitch.clamp(-MOST_PITCH_RADIANS, MOST_PITCH_RADIANS);
    }

    /// Moves it and its target along the picture's own right and up.
    ///
    /// Each is how far something a metre from the eye would be seen to move, and is made as much more as the target is
    /// farther off, so a drag moves the target with the pointer however far away it is.
    pub fn pan(&mut self, delta_right_meters: f32, delta_up_meters: f32) {
        let rotation = self.rotation();
        let moved = rotation * Vec3::X * delta_right_meters + rotation * Vec3::Y * delta_up_meters;
        self.follow(moved * self.distance_meters);
    }

    /// Moves it and its target by `moved`, in the world.
    pub fn follow(&mut self, moved: Vec3) {
        let target = self.target + moved;
        if !is_finite(target) {
            return;
        }

        let most = Vec3::splat(MOST_TARGET_METERS);
        self.target = target.max(-most).min(most);
    }

    /// Goes `factor` times as near its target: nearer above 1, and farther off below it.
    pub fn zoom(&mut self, factor: f32) {
        let distance = self.distance_meters / factor;
        let is_sound = distance.is_finite() && factor > 0.0;
        if is_sound {
            self.distance_meters = distance.clamp(self.min_distance_meters, self.max_distance_meters);
        }
    }

    /// Looks at the middle of `aabb` from where all of it is seen, whichever way the camera is turned, seeing
    /// `vertical_radians` from the bottom of the picture to its top. The nearest and farthest it may go are set by the
    /// box's size.
    ///
    /// A picture narrower than it is high cuts the box's sides. An empty box, or one that is not finite, changes nothing.
    pub fn frame_aabb(&mut self, aabb: Aabb, vertical_radians: f32) {
        let radius = aabb.size().length() * 0.5;
        let center = aabb.center();
        let is_measured = radius.is_finite() && is_finite(center) && vertical_radians.is_finite();
        let is_framed = is_measured && !aabb.is_empty();
        if !is_framed {
            return;
        }

        let radius = radius.clamp(LEAST_FRAMED_METERS, MOST_FRAMED_METERS);
        self.vertical_radians = vertical_radians.clamp(LEAST_VERTICAL_RADIANS, MOST_VERTICAL_RADIANS);
        self.distance_meters = radius / libm::sinf(self.vertical_radians * 0.5) * FRAMING_MARGIN;
        self.min_distance_meters = radius * 0.25;
        self.max_distance_meters = self.distance_meters * 12.0;

        let look = Look::default();
        self.near_meters = look.near_meters.min(self.min_distance_meters * 0.1);
        self.far_meters = look.far_meters.max(self.max_distance_meters + radius * 2.0);

        self.target = Vec3::ZERO;
        self.follow(center);
    }

    /// Goes round its target as a turntable does in `delta_nanos`.
    pub fn advance_turntable(&mut self, delta_nanos: u64) {
        let seconds = Duration::from_nanos(delta_nanos).as_secs_f32();
        self.orbit(TURNTABLE_RADIANS_PER_SECOND * seconds, 0.0);
    }

    /// Where the stage is seen from: always one that it takes ([`Look::is_sound`]).
    #[must_use]
    pub fn to_look(&self) -> Look {
        let rotation = self.rotation();
        let translation = self.target + rotation * Vec3::Z * self.distance_meters;
        let look = Look {
            eye: RigidPose { rotation, translation },
            vertical_radians: self.vertical_radians,
            near_meters: self.near_meters,
            far_meters: self.far_meters,
        };

        // One read from bytes that no camera wrote may hold anything.
        if look.is_sound() {
            look
        } else {
            Look::default()
        }
    }

    fn rotation(&self) -> Quat {
        Quat::from_axis_angle(Vec3::Y, self.yaw_radians) * Quat::from_axis_angle(Vec3::X, -self.pitch_radians)
    }
}

fn is_finite(at: Vec3) -> bool {
    at.to_array().into_iter().all(f32::is_finite)
}

/// `radians`, within half a turn of none.
fn wrapped(radians: f32) -> f32 {
    radians - TAU * libm::roundf(radians / TAU)
}

#[cfg(test)]
mod tests {
    use super::{CameraPreset, MOST_PITCH_RADIANS, OrbitCamera};
    use aethereal_math::{Aabb, Vec3};
    use core::f32::consts::PI;

    /// What bounds a standing figure.
    const FIGURE: Aabb = Aabb { min: Vec3::new(-0.4, 0.0, -0.3), max: Vec3::new(0.4, 1.75, 0.3) };

    /// Where `at` is seen, its `-Z` before the eye.
    fn seen(camera: &OrbitCamera, at: Vec3) -> Vec3 {
        let eye = camera.to_look().eye;
        eye.rotation.conjugate() * (at - eye.translation)
    }

    #[test]
    fn each_preset_stands_on_its_own_side_and_looks_at_the_target() {
        // Catches a side taken for the other, a camera that looks away along +Z, and a pitch that goes under the ground.
        let sides = [
            (CameraPreset::FrontThreeQuarter, Vec3::new(0.6, 0.15, 0.78)),
            (CameraPreset::Side, Vec3::X),
            (CameraPreset::Behind, -Vec3::Z),
            (CameraPreset::Front, Vec3::Z),
            (CameraPreset::Top, Vec3::Y),
        ];
        assert_eq!(sides.map(|(preset, _)| preset), CameraPreset::ALL);

        for (preset, side) in sides {
            let mut camera = OrbitCamera::default();
            camera.turn_to(preset);
            let look = camera.to_look();
            let toward = (look.eye.translation - camera.target()).normalize();
            assert!(toward.dot(side) > 0.98, "{preset:?} stands at {toward:?}");

            let target = seen(&camera, camera.target());
            let ahead = Vec3::new(0.0, 0.0, -camera.distance_meters());
            assert!((target - ahead).length() < 1.0e-3, "{preset:?} sees its target at {target:?}");
            assert!(look.is_sound());
        }
    }

    #[test]
    fn an_orbit_stops_at_the_poles_and_keeps_its_yaw_near_none() {
        // Catches a pitch that goes over the top, where up in the picture flips, and a yaw that grows until an f32 no
        // longer tells one frame's turn from the last.
        let mut camera = OrbitCamera::default();
        for _ in 0..100 {
            camera.orbit(1.0, 0.5);
            assert!((seen(&camera, camera.target() + Vec3::Y) - seen(&camera, camera.target())).y > 0.0);
        }
        assert_eq!(camera.pitch_radians(), MOST_PITCH_RADIANS);
        assert!(camera.yaw_radians().abs() <= PI + 1.0e-5);

        camera.orbit(0.0, -100.0);
        assert_eq!(camera.pitch_radians(), -MOST_PITCH_RADIANS);
        assert!((seen(&camera, camera.target() + Vec3::Y) - seen(&camera, camera.target())).y > 0.0);
    }

    #[test]
    fn a_pan_moves_the_target_across_the_picture_as_far_as_it_is_away() {
        // Catches a pan along the world's axes, which goes sideways or inward once the camera has turned, and one that
        // crawls from afar.
        for preset in CameraPreset::ALL {
            let mut camera = OrbitCamera::default();
            camera.turn_to(preset);
            let before = camera;
            camera.pan(0.1, 0.05);
            let moved = seen(&before, camera.target()) - seen(&before, before.target());
            let away = before.distance_meters();
            let expected = Vec3::new(0.1 * away, 0.05 * away, 0.0);
            assert!((moved - expected).length() < 1.0e-3, "{preset:?}: {moved:?}");
        }
    }

    #[test]
    fn a_zoom_stays_within_its_bounds() {
        // Catches a zoom through the target and out behind it, one that goes off for good, and one that goes the wrong way.
        let mut camera = OrbitCamera::default();
        let (nearest, farthest) = camera.distance_bounds_meters();
        let before = camera.distance_meters();
        camera.zoom(1.25);
        assert!(camera.distance_meters() < before);

        for _ in 0..100 {
            camera.zoom(1.5);
        }
        assert_eq!(camera.distance_meters(), nearest);
        for _ in 0..100 {
            camera.zoom(0.5);
        }
        assert_eq!(camera.distance_meters(), farthest);
    }

    #[test]
    fn a_framed_box_is_all_in_the_picture_from_every_side() {
        // Catches a distance worked out from the box's height alone, which cuts a wide one, and near or far planes that a
        // tiny or a vast one lies past.
        for scale in [0.02, 1.0, 400.0] {
            let scaled = FIGURE.scale(Vec3::splat(scale)).translate(Vec3::new(3.0, -2.0, 7.0));
            for vertical_radians in [0.3_f32, 0.5, 1.2] {
                let mut camera = OrbitCamera::default();
                camera.frame_aabb(scaled, vertical_radians);
                for preset in CameraPreset::ALL {
                    camera.turn_to(preset);
                    let look = camera.to_look();
                    assert_eq!(look.vertical_radians, vertical_radians);
                    for corner in scaled.corners() {
                        let at = seen(&camera, corner);
                        let half = libm::tanf(vertical_radians * 0.5) * -at.z;
                        let is_within = at.x.abs() < half && at.y.abs() < half;
                        let is_drawn = (look.near_meters..look.far_meters).contains(&-at.z);
                        assert!(is_within && is_drawn, "{preset:?} at {scale}: {at:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_turntable_goes_round_by_the_time_that_passed() {
        // Catches a turn by frames in place of by time, which goes faster on a faster screen.
        let mut once = OrbitCamera::default();
        let mut often = once;
        once.advance_turntable(1_000_000_000);
        for _ in 0..100 {
            often.advance_turntable(10_000_000);
        }
        assert!((once.yaw_radians() - often.yaw_radians()).abs() < 1.0e-3);
        assert!(once.yaw_radians() > OrbitCamera::default().yaw_radians());
        assert_eq!(once.pitch_radians(), OrbitCamera::default().pitch_radians());
    }

    #[test]
    fn no_input_makes_a_look_that_a_stage_refuses() {
        // Catches a number that is not finite kept in the camera, which the stage then refuses every look of, so the
        // picture stands still for good.
        let extremes = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN, f32::MIN_POSITIVE, 0.0, -1.0];
        for one in extremes {
            for other in extremes {
                let mut camera = OrbitCamera::default();
                camera.orbit(one, other);
                camera.pan(one, other);
                camera.zoom(one);
                camera.follow(Vec3::new(one, other, one));
                camera.frame_aabb(Aabb { min: Vec3::splat(one), max: Vec3::splat(other) }, one);
                camera.frame_aabb(FIGURE, other);
                camera.advance_turntable(u64::MAX);
                camera.zoom(other);
                assert!(camera.to_look().is_sound(), "{one} and {other}: {camera:?}");
                assert_ne!(camera.to_look(), super::Look::default(), "{one} and {other}: {camera:?}");
            }
        }
    }
}

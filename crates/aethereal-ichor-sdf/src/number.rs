//! What a number in a document may be. A number outside its range is refused where it stands and never mended, so
//! what is evaluated afterwards can neither overflow nor divide by nothing.

use crate::RigidPose;
use aethereal_math::{Quat, Vec2, Vec3};

/// The farthest a coordinate may be from the origin along an axis, and the longest a length may be, in metres.
pub const MOST_METERS: f32 = 4096.0;

/// The shortest a length that must be above zero may be, in metres: about a micron.
pub const LEAST_METERS: f32 = 1.0 / 1_048_576.0;

/// The sharpest a strip of clay may be.
pub const MOST_SHARPNESS: f32 = 64.0;

/// The brightest a channel of a glow's colour may be.
pub const MOST_GLOW: f32 = 64.0;

/// A length that must be above zero: a radius, an extent, a width, or a reach.
pub fn is_size(meters: f32) -> bool {
    (LEAST_METERS..=MOST_METERS).contains(&meters)
}

/// Three lengths that must each be above zero.
pub fn are_sizes(meters: Vec3) -> bool {
    meters.to_array().into_iter().all(is_size)
}

/// A length that may be zero: a blend, a rounding, a height, or a depth.
pub fn is_length(meters: f32) -> bool {
    (0.0..=MOST_METERS).contains(&meters)
}

/// One coordinate of a place.
pub fn is_coordinate(meters: f32) -> bool {
    meters.abs() <= MOST_METERS
}

/// A place in space.
pub fn is_place(at: Vec3) -> bool {
    at.to_array().into_iter().all(is_coordinate)
}

/// A place in a plane.
pub fn is_plane_place(at: Vec2) -> bool {
    at.to_array().into_iter().all(is_coordinate)
}

/// A direction, of any length but none.
pub fn is_direction(direction: Vec3) -> bool {
    let components = direction.to_array();
    components.into_iter().all(f32::is_finite) && components.into_iter().any(|component| component != 0.0)
}

/// A pose at a place, with a rotation of any length but none.
pub fn is_pose(pose: RigidPose) -> bool {
    let Quat { x, y, z, w } = pose.rotation;
    let turns = [x, y, z, w];
    let finite = turns.into_iter().all(f32::is_finite);
    let nonzero = turns.into_iter().any(|component| component != 0.0);
    finite && nonzero && is_place(pose.translation)
}

/// A part of a whole, from none of it to all.
pub fn is_fraction(part: f32) -> bool {
    (0.0..=1.0).contains(&part)
}

/// How many of something a document holds, or `u32::MAX` when it holds more.
pub fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

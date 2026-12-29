//! Rotations: made from directions, mixed, and read as an axis with its angle for a length.

use aethereal_ichor_sdf::RigidPose;
use aethereal_math::{Quat, Vec3};

/// The rotation about `vector` by its length in radians.
pub fn turn_of(vector: Vec3) -> Quat {
    Quat::from_axis_angle(vector, vector.length())
}

/// The vector [`turn_of`] makes `turn` from, at most half a turn long.
pub fn vector_of(turn: Quat) -> Vec3 {
    let sided = if turn.w < 0.0 {
        -1.0
    } else {
        1.0
    };
    let axis = Vec3::new(turn.x, turn.y, turn.z) * sided;
    let sine = axis.length();
    // Near no turn at all the angle is twice the sine, and the division would lose it.
    if sine < 1e-6 {
        axis * 2.0
    } else {
        axis * (2.0 * libm::atan2f(sine, turn.w * sided) / sine)
    }
}

/// `amount` of the way from one rotation to the other, the short way.
pub fn mix(from: Quat, to: Quat, amount: f32) -> Quat {
    let near = from.x * to.x + from.y * to.y + from.z * to.z + from.w * to.w;
    let sided = if near < 0.0 {
        -amount
    } else {
        amount
    };
    let kept = 1.0 - amount;
    Quat::new(
        from.x * kept + to.x * sided,
        from.y * kept + to.y * sided,
        from.z * kept + to.z * sided,
        from.w * kept + to.w * sided,
    )
    .normalize()
}

/// The shortest rotation that takes one unit direction to another, which are not opposite.
pub fn arc(from: Vec3, to: Vec3) -> Quat {
    let axis = from.cross(to);
    Quat::new(axis.x, axis.y, axis.z, 1.0 + from.dot(to)).normalize()
}

/// The rotation that takes unit `from` to unit `to`, and then `side`, square to `from`, as near to `to_side` as it can.
pub fn aligning(from: Vec3, side: Vec3, to: Vec3, to_side: Vec3) -> Quat {
    let first = arc(from, to);
    let carried = first * side;
    let angle = libm::atan2f(carried.cross(to_side).dot(to), carried.dot(to_side));
    Quat::from_axis_angle(to, angle) * first
}

/// The pose that turns by `rotation` and takes `point` to `to`.
pub fn holding(rotation: Quat, point: Vec3, to: Vec3) -> RigidPose {
    RigidPose { rotation, translation: to - rotation * point }
}

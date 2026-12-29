//! Motion that starts where it is, as fast as it goes, and comes to rest at a goal.

use crate::turn::{turn_of, vector_of};
use aethereal_data::Plain;
use aethereal_math::{Quat, Vec3};

/// How far something is from its goal, and how fast that changes, after some time: each in terms of both before.
#[derive(Debug, Clone, Copy)]
pub struct Easing {
    offset_from_offset: f32,
    offset_from_rate: f32,
    rate_from_offset: f32,
    rate_from_rate: f32,
}

impl Easing {
    /// A critically damped spring, `pull` in radians a second, after `seconds`: worked out and not stepped, so it is
    /// stable however stiff it is.
    pub fn spring(pull: f32, seconds: f32) -> Self {
        let turned = pull * seconds;
        let left = libm::expf(-turned);
        Self {
            offset_from_offset: (1.0 + turned) * left,
            offset_from_rate: seconds * left,
            rate_from_offset: -pull * turned * left,
            rate_from_rate: (1.0 - turned) * left,
        }
    }

    /// The least accelerated way to stand still at the goal in `left` seconds, after `seconds` of them.
    pub fn arrival(left: f32, seconds: f32) -> Self {
        if seconds >= left {
            return Self { offset_from_offset: 0.0, offset_from_rate: 0.0, rate_from_offset: 0.0, rate_from_rate: 0.0 };
        }

        let part = seconds / left;
        let square = part * part;
        Self {
            offset_from_offset: (2.0 * part - 3.0) * square + 1.0,
            offset_from_rate: seconds * (square - 2.0 * part + 1.0),
            rate_from_offset: 6.0 * (square - part) / left,
            rate_from_rate: 3.0 * square - 4.0 * part + 1.0,
        }
    }
}

/// A number that eases toward another.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Eased {
    pub value: f32,
    pub rate: f32,
}

impl Eased {
    pub const REST: Self = Self::still(0.0);

    pub const fn still(value: f32) -> Self {
        Self { value, rate: 0.0 }
    }

    pub fn toward(self, goal: f32, by: Easing) -> Self {
        let offset = self.value - goal;
        Self {
            value: goal + offset * by.offset_from_offset + self.rate * by.offset_from_rate,
            rate: offset * by.rate_from_offset + self.rate * by.rate_from_rate,
        }
    }
}

/// A place or a direction that eases toward another.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Drifting {
    pub at: Vec3,
    pub rate: Vec3,
}

impl Drifting {
    pub const REST: Self = Self::still(Vec3::ZERO);

    pub const fn still(at: Vec3) -> Self {
        Self { at, rate: Vec3::ZERO }
    }

    pub fn toward(self, goal: Vec3, by: Easing) -> Self {
        let offset = self.at - goal;
        Self {
            at: goal + offset * by.offset_from_offset + self.rate * by.offset_from_rate,
            rate: offset * by.rate_from_offset + self.rate * by.rate_from_rate,
        }
    }
}

/// A rotation that eases toward another, its rate a turn in radians a second about an axis of the world.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Turning {
    pub turn: Quat,
    pub rate: Vec3,
}

impl Turning {
    pub fn toward(self, goal: Quat, by: Easing) -> Self {
        let offset = Drifting { at: vector_of(self.turn * goal.conjugate()), rate: self.rate };
        let left = offset.toward(Vec3::ZERO, by);
        Self { turn: (turn_of(left.at) * goal).normalize(), rate: left.rate }
    }
}

/// Where a body is on its way to a wanted velocity.
///
/// The velocity is the critically damped spring, so the acceleration changes without a step, and so does all that is
/// worked out from it. Where the body will be is worked out too, for as long as nothing else is wanted of it: a foot is
/// put down where the body will need it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Travel {
    pub place: Vec3,
    pub velocity: Vec3,
    pub acceleration: Vec3,
}

impl Travel {
    pub const fn still(place: Vec3) -> Self {
        Self { place, velocity: Vec3::ZERO, acceleration: Vec3::ZERO }
    }

    /// Where it is after `seconds` of wanting `velocity`, by a spring of `pull` radians a second.
    pub fn after(self, wanted: Vec3, pull: f32, seconds: f32) -> Self {
        let by = Easing::spring(pull, seconds);
        let going = Drifting { at: self.velocity, rate: self.acceleration }.toward(wanted, by);

        // What the spring's offset and its rate each come to when summed over the time.
        let left = libm::expf(-pull * seconds);
        let from_rate = (1.0 - by.offset_from_offset) / (pull * pull);
        let from_offset = (1.0 - left) / pull + from_rate * pull;
        let moved = wanted * seconds + (self.velocity - wanted) * from_offset + self.acceleration * from_rate;
        Self { place: self.place + moved, velocity: going.at, acceleration: going.rate }
    }
}

/// From 0 to 1 as `part` is, with no rate at either end.
pub fn smooth(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// The greater of the two, or up to a sixth of `band` more where they are within `band` of each other, so that its slope
/// has no step where one passes the other.
pub fn soft_max(left: f32, right: f32, band: f32) -> f32 {
    let near = (band - (left - right).abs()).max(0.0) / band;
    left.max(right) + near * near * near * band / 6.0
}

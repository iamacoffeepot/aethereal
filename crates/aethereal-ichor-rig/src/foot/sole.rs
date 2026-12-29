use crate::easing::{Drifting, Eased, Easing, Turning};
use crate::turn::{aligning, holding, mix};
use aethereal_data::Plain;
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::{Quat, Vec3};

/// A foot at rest, in rest space.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct SoleShape {
    /// The joint it hinges at.
    pub hinge: Vec3,
    pub heel: Vec3,
    /// Where the line from heel to toe passes beneath the hinge.
    pub ball: Vec3,
    pub toe: Vec3,
    /// Which way it points, level.
    pub ahead: Vec3,
    /// Square to the line from heel to toe, upward.
    pub up: Vec3,
    /// The axis it pitches about: a positive pitch sends the toe down and the heel up.
    pub side: Vec3,
}

impl SoleShape {
    /// The rotation that lays the sole on ground that faces `normal`, pointing along level `heading` seen from above.
    pub fn laid(&self, normal: Vec3, heading: Vec3) -> Quat {
        let climb = -(normal.x * heading.x + normal.z * heading.z) / normal.y;
        let along = Vec3::new(heading.x, climb, heading.z);
        aligning(self.up, self.side, normal, normal.cross(along).normalize())
    }
}

/// Where a foot is: its hinge, how it is laid, and the pitch of each half from that.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Sole {
    pub hinge: Vec3,
    pub laid: Quat,
    pub rear_pitch: f32,
    pub fore_pitch: f32,
}

impl Sole {
    /// The move of the half behind the ball.
    pub fn rear(&self, shape: &SoleShape) -> RigidPose {
        self.half(shape, self.rear_pitch)
    }

    /// The move of the half before the ball.
    pub fn fore(&self, shape: &SoleShape) -> RigidPose {
        self.half(shape, self.fore_pitch)
    }

    fn half(&self, shape: &SoleShape, pitch: f32) -> RigidPose {
        holding(self.laid * Quat::from_axis_angle(shape.side, pitch), shape.hinge, self.hinge)
    }

    /// This sole with its hinge moved by `offset`.
    pub fn moved(self, offset: Vec3) -> Self {
        Self { hinge: self.hinge + offset, ..self }
    }

    pub fn mixed(&self, to: &Self, amount: f32) -> Self {
        Self {
            hinge: self.hinge.lerp(to.hinge, amount),
            laid: mix(self.laid, to.laid, amount),
            rear_pitch: self.rear_pitch + (to.rear_pitch - self.rear_pitch) * amount,
            fore_pitch: self.fore_pitch + (to.fore_pitch - self.fore_pitch) * amount,
        }
    }
}

/// How fast a sole in the air changes.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct SoleRates {
    hinge: Vec3,
    laid: Vec3,
    rear_pitch: f32,
    fore_pitch: f32,
}

impl SoleRates {
    pub const STILL: Self = Self { hinge: Vec3::ZERO, laid: Vec3::ZERO, rear_pitch: 0.0, fore_pitch: 0.0 };

    /// These, going faster by `change` metres a second.
    pub fn pushed(self, change: Vec3) -> Self {
        Self { hinge: self.hinge + change, ..self }
    }

    /// `sole` and its rates, eased toward `goal`.
    pub fn toward(self, sole: Sole, goal: &Sole, by: Easing) -> (Sole, Self) {
        let hinge = Drifting { at: sole.hinge, rate: self.hinge }.toward(goal.hinge, by);
        let laid = Turning { turn: sole.laid, rate: self.laid }.toward(goal.laid, by);
        let rear = Eased { value: sole.rear_pitch, rate: self.rear_pitch }.toward(goal.rear_pitch, by);
        let fore = Eased { value: sole.fore_pitch, rate: self.fore_pitch }.toward(goal.fore_pitch, by);
        let sole = Sole { hinge: hinge.at, laid: laid.turn, rear_pitch: rear.value, fore_pitch: fore.value };
        (sole, Self { hinge: hinge.rate, laid: laid.rate, rear_pitch: rear.rate, fore_pitch: fore.rate })
    }
}
